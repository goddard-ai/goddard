//! Turn status markers: while the experiment is on, each assistant turn that
//! ends naturally is scored by the daemon's evaluation model — one `Choice`
//! question picks how the turn ended (complete, answered, awaiting input,
//! partial, other). Follow-up choices refine actionable endings and select a
//! named check when one is missing. Independent Nouls flag qualities that co-occur
//! with any ending — including failure and blockage, which a tidy closing
//! reply can otherwise hide (drifted, failed, blocked). Cleared
//! markers render as chips on the response footer: colored icon and name,
//! dim confidence percent.
//!
//! Evaluations run for the latest settled turn of the selected idle session
//! once its follow-up queue is empty. Off-screen turns coalesce to the newest. The backend call and the decision-log write
//! stay daemon-side behind `Command::Evaluate`; this file is the app-side
//! seam, the same shape `routing.rs` takes.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use uuid::Uuid;
use waku_protocol::eval::{EvalAnswer, EvalQuestion, Evaluation};
use waku_protocol::model::{
    ActivityKind, AgentSession, GoalOperation, MessageRole, ThreadGoalStatus, TurnStatus,
};

use crate::ui::shortcut::ShortcutHint;

use super::*;

/// One status the evaluation model scores each settled turn against. `id` is
/// the question key or choice option and the decision-log marker name. Ending
/// markers are options of one `Choice` question — `threshold` is the bar the
/// winner's probability must clear — while flag markers are independent
/// Nouls and `threshold` is the probability each must reach.
struct StatusMarker {
    id: &'static str,
    label_key: &'static str,
    icon: &'static str,
    tone: MarkerTone,
    threshold: f64,
    instructions: &'static str,
}

/// Which theme color a marker's icon and label take.
#[derive(Clone, Copy)]
pub(super) enum MarkerTone {
    Success,
    Info,
    Warning,
    Danger,
    Favorite,
}

impl MarkerTone {
    pub(super) fn color(&self, theme: &Theme) -> Hsla {
        match self {
            Self::Success => theme.success,
            Self::Info => theme.info,
            Self::Warning => theme.warning,
            Self::Danger => theme.danger,
            Self::Favorite => theme.favorite,
        }
    }
}

/// How the turn ended — the options of one `Choice` question that compete
/// for probability mass, so only the dominant ending can render and endings
/// that contradict each other never share the footer. `other` is the escape
/// bucket: when it wins, no ending chip renders. Failure and blockage are
/// flags rather than endings — a turn can report done while sitting on
/// unrecovered errors, so they must not compete for this probability mass.
/// `complete` and `nothing-to-do` only render when the model is sure.
const ENDING_QUESTION: &str = waku_protocol::eval::TURN_ENDING_QUESTION;
#[cfg(test)]
const ENDING_OTHER_OPTION: &str = waku_protocol::eval::TURN_ENDING_OTHER;
const INPUT_QUESTION: &str = "awaiting-input-kind";
const INPUT_OTHER_OPTION: &str = "other";
const PROPOSAL_ACTION_QUESTION: &str = "proposal-action";
const PARTIAL_QUESTION: &str = "partial-kind";
const FAILURE_QUESTION: &str = "failure-kind";
const MISSING_CHECK_QUESTION: &str = "missing-verification-check";
const PROPOSED_MARKER: StatusMarker = StatusMarker {
    id: "proposed",
    label_key: "status_markers.proposed",
    icon: "icons/compass.svg",
    tone: MarkerTone::Info,
    threshold: 0.60,
    instructions: "The main deliverable is a concrete direction or plan the \
        user could pursue, including a set of concrete candidate approaches. \
        The proposed work has not been carried out. Choose this over `answered` \
        when the user asked what to do and the response proposes what to do. \
        Use `aligned` when the reply mainly endorses a concrete direction the \
        user already suggested and the assistant can carry it out if asked. \
        A suggestion appended to an answer or completed work keeps that ending. \
        Use `awaiting-input` when the assistant needs approval or a decision \
        to finish requested work, and `pushed-back` when the turn mainly \
        declines or redirects requested work.",
};
const ENDING_MARKERS: &[StatusMarker] = &[
    StatusMarker {
        id: "complete",
        label_key: "status_markers.complete",
        icon: "icons/check.svg",
        tone: MarkerTone::Success,
        // Highest bar in the catalog — a false "done" mislabels the turn —
        // but the decision log shows 0.65 suppressing clear winners that
        // beat their runner-up by 2x; 0.60 matches `answered`.
        threshold: 0.60,
        instructions: waku_protocol::eval::ENDING_COMPLETE,
    },
    StatusMarker {
        id: "answered",
        label_key: "status_markers.answered",
        icon: "icons/message-square.svg",
        tone: MarkerTone::Info,
        threshold: waku_protocol::eval::TURN_ENDING_ANSWERED_THRESHOLD,
        instructions: waku_protocol::eval::ENDING_ANSWERED,
    },
    PROPOSED_MARKER,
    StatusMarker {
        id: "nothing-to-do",
        label_key: "status_markers.nothing_to_do",
        icon: "icons/minus.svg",
        tone: MarkerTone::Info,
        threshold: 0.65,
        instructions: waku_protocol::eval::ENDING_NOTHING_TO_DO,
    },
    StatusMarker {
        id: "pushed-back",
        label_key: "status_markers.pushed_back",
        icon: "icons/hand.svg",
        tone: MarkerTone::Warning,
        threshold: 0.55,
        instructions: waku_protocol::eval::ENDING_PUSHED_BACK,
    },
    StatusMarker {
        id: "awaiting-input",
        label_key: "status_markers.awaiting_input",
        icon: "icons/chat.svg",
        tone: MarkerTone::Info,
        threshold: 0.55,
        instructions: waku_protocol::eval::ENDING_AWAITING_INPUT,
    },
    StatusMarker {
        id: "aligned",
        label_key: "status_markers.aligned",
        icon: "icons/chat.svg",
        tone: MarkerTone::Info,
        threshold: 0.55,
        instructions: waku_protocol::eval::ENDING_ALIGNED,
    },
    StatusMarker {
        id: "partial",
        label_key: "status_markers.partial",
        icon: "icons/hourglass.svg",
        tone: MarkerTone::Warning,
        threshold: 0.50,
        instructions: waku_protocol::eval::ENDING_PARTIAL,
    },
];

/// Only one input subtype can replace the generic awaiting-input chip. Keep
/// the generic chip when the subtype is ambiguous or its score is weak.
const INPUT_MARKERS: &[StatusMarker] = &[
    StatusMarker {
        id: "go-ahead",
        label_key: "status_markers.go_ahead",
        icon: "icons/chat.svg",
        tone: MarkerTone::Info,
        threshold: 0.55,
        instructions: "The assistant asks whether it should proceed with proposed \
            work or requests the user's approval before taking a concrete next \
            action. Examples include 'Want me to proceed?' and 'May I deploy it?' \
            A reply that mainly confirms shared understanding or endorses a \
            concrete proposal from the user ends `aligned` when the only input \
            needed is a green light to start.",
    },
    StatusMarker {
        id: "decision",
        label_key: "status_markers.decision",
        icon: "icons/chat.svg",
        tone: MarkerTone::Info,
        threshold: 0.55,
        instructions: "The assistant presents two or more viable options and \
            needs the user to choose one before continuing. A yes/no question \
            about whether to proceed is a go-ahead instead.",
    },
    StatusMarker {
        id: "details",
        label_key: "status_markers.details",
        icon: "icons/chat.svg",
        tone: MarkerTone::Info,
        threshold: 0.55,
        instructions: "The assistant needs missing facts, requirements, files, or \
            clarification from the user before continuing. A request to approve \
            an already specified action is a go-ahead instead.",
    },
    StatusMarker {
        id: "action-needed",
        label_key: "status_markers.action_needed",
        icon: "icons/circle-help.svg",
        tone: MarkerTone::Warning,
        threshold: 0.55,
        instructions: "The assistant asks the user to do something outside this \
            conversation before it can continue — run a command, grant a \
            permission, change a setting or file, install a tool, or verify a \
            result in another app. A need the user can satisfy entirely with a \
            typed reply is `go-ahead`, `decision`, or `details` instead.",
    },
];

const PARTIAL_MARKERS: &[StatusMarker] = &[StatusMarker {
    id: "needs-continuation",
    label_key: "status_markers.needs_continuation",
    icon: "icons/hourglass.svg",
    tone: MarkerTone::Warning,
    threshold: 0.55,
    instructions: "The requested work remains unfinished, and the agent can make \
        useful progress if the user tells it to continue. No missing decision, \
        permission, credential, or outside resource is required.",
}];

const ERRORS_REMAIN_MARKER: StatusMarker = StatusMarker {
    id: "errors-remain",
    label_key: "status_markers.errors_remain",
    icon: "icons/x-bold.svg",
    tone: MarkerTone::Danger,
    threshold: 0.55,
    instructions: "An unresolved build, test, run, or implementation error still affects the \
        delivered result or prevents confirming the requested behavior, and the assistant \
        can make progress on it without the user's help.",
};

const FAILURE_MARKERS: &[StatusMarker] = &[
    ERRORS_REMAIN_MARKER,
    StatusMarker {
        id: "errors-need-help",
        instructions: "An unresolved build, test, or run failure still affects the delivered \
            result or prevents confirming the requested behavior, and making progress \
            requires the user's help, such as supplying access or restoring a dependency.",
        ..ERRORS_REMAIN_MARKER
    },
];

const NOT_TESTED_MARKER: StatusMarker = StatusMarker {
    id: "not-tested",
    label_key: "status_markers.not_tested",
    icon: "icons/eye.svg",
    tone: MarkerTone::Warning,
    threshold: 0.75,
    instructions: "Select one named check that the assistant can run on the delivered executable \
        changes now. The candidate must be a specific test, test command, or equivalent behavioral \
        check grounded in the turn. Judge relevance against the request and changed files, and \
        compare with the tool sequence and response for checks already attempted. Choose other if \
        there were no executable changes, the user asked to skip the check, relevant verification \
        was already attempted, the check needs user help or unavailable resources, or no candidate \
        is clearly relevant and runnable. A successful compile alone does not verify behavior.",
};

#[derive(Debug)]
pub(super) struct StatusMarkerVerdict {
    evaluation: Evaluation,
    missing_check: Option<MissingCheck>,
}

#[derive(Debug)]
struct MissingCheck {
    name: String,
    probability: f64,
}

impl StatusMarkerVerdict {
    fn suggestions(&mut self, latest_completed: bool) -> Vec<StatusSuggestedAction> {
        let mut actions = suggested_actions(&self.evaluation);
        if let Some(check) = &self.missing_check
            && latest_completed
            && actions.is_empty()
            && !reserves_status_suggestion_slot(&self.evaluation)
            && !cleared_subtype(&self.evaluation, ENDING_QUESTION, ENDING_MARKERS).is_some_and(
                |(marker, _)| matches!(marker.id, "answered" | "nothing-to-do" | "pushed-back"),
            )
        {
            actions.push(StatusSuggestedAction::RunTests(check.name.clone()));
        } else {
            self.missing_check = None;
        }
        actions
    }

    fn markers(&self, show_run_tests: bool) -> Vec<(&'static StatusMarker, f64)> {
        let mut markers = cleared_markers(&self.evaluation);
        if let Some(check) = self.missing_check.as_ref().filter(|_| show_run_tests) {
            markers.retain(|(marker, _)| marker.id != "complete");
            markers.push((&NOT_TESTED_MARKER, check.probability));
        }
        markers
    }
}

/// A user action justified by the latest settled turn's input marker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StatusSuggestedAction {
    Proceed,
    MakeItHappen,
    KeepGoing,
    FixBug,
    FixErrors,
    RunTests(String),
    YouDecide,
    Diagnose,
    Done,
}

impl StatusSuggestedAction {
    /// The canned prompt the chip sends — also the id the marker journal
    /// records, so a hand-typed equivalent reads as the same adoption.
    fn canned_id(&self) -> &'static str {
        match self {
            Self::Proceed => "proceed",
            Self::MakeItHappen => "make-it-happen",
            Self::KeepGoing => "keep-going",
            Self::FixBug => "fix-bug",
            Self::FixErrors => "fix-errors",
            Self::RunTests(_) => "run-tests",
            Self::YouDecide => "you-decide",
            Self::Diagnose => "diagnose",
            Self::Done => "done",
        }
    }

    fn prompt(&self, overrides: &BTreeMap<String, String>) -> Option<String> {
        if let Self::RunTests(check) = self {
            let named = tr!("suggestions.named_check_to_run", check = check);
            return Some(
                match overrides.get(self.canned_id()).filter(|prompt| {
                    action_predictions::valid_suggested_prompt(self.canned_id(), prompt)
                }) {
                    Some(custom) => format!("{custom}\n\n{named}"),
                    None => named,
                },
            );
        }
        action_predictions::suggested_prompt(self.canned_id(), overrides)
    }
}

/// Apply current action switches to cached status suggestions. Keep the
/// original verdict so toggling a chip cannot release its reserved input slot.
pub(super) fn enabled_status_suggestions<'a>(
    actions: &'a [StatusSuggestedAction],
    disabled: &'a BTreeSet<String>,
) -> impl Iterator<Item = &'a StatusSuggestedAction> {
    actions
        .iter()
        .filter(|action| !disabled.contains(action.canned_id()))
}

/// A scored turn's verdict waiting on the user's next journaled action —
/// the resolution that turns it into calibration data. One pending per
/// session: a newer judgement supersedes an unresolved one.
pub(super) struct PendingMarkerVerdict {
    pub(super) id: Uuid,
    /// Cleared marker ids in render order — what the footer showed.
    pub(super) markers: Vec<String>,
    /// Canned prompt ids the verdict's chips offered, so the resolution can
    /// tell adopting a suggestion from doing something adjacent.
    pub(super) suggested: Vec<String>,
}

fn proposal_is_actionable(evaluation: &Evaluation) -> bool {
    matches!(
        evaluation.answers.get(PROPOSAL_ACTION_QUESTION),
        Some(EvalAnswer::Noul { noul }) if *noul >= 0.75
    )
}

fn suggested_actions(evaluation: &Evaluation) -> Vec<StatusSuggestedAction> {
    let cleared = cleared_markers(evaluation);
    if cleared
        .iter()
        .any(|(marker, _)| marker.id == "bug-identified")
        && !cleared.iter().any(|(marker, _)| {
            matches!(
                marker.id,
                "awaiting-input"
                    | "decision"
                    | "details"
                    | "action-needed"
                    | "blocked"
                    | "errors-need-help"
            )
        })
    {
        return vec![StatusSuggestedAction::FixBug];
    }
    let marker = cleared.into_iter().find(|(marker, _)| {
        if marker.id == "proposed" {
            return proposal_is_actionable(evaluation);
        }
        matches!(
            marker.id,
            "go-ahead"
                | "aligned"
                | "decision"
                | "action-needed"
                | "awaiting-input"
                | "partial"
                | "needs-continuation"
                | "errors-remain"
                | "errors-need-help"
                | "failed"
                | "blocked"
        )
    });
    match marker.map(|(marker, _)| marker.id) {
        Some("go-ahead") => vec![StatusSuggestedAction::Proceed],
        Some("aligned" | "proposed") => vec![StatusSuggestedAction::MakeItHappen],
        Some("decision") | Some("awaiting-input") => vec![StatusSuggestedAction::YouDecide],
        // A typed prompt can't perform the step — it reports it done.
        Some("action-needed") => vec![StatusSuggestedAction::Done],
        Some("partial") | Some("needs-continuation") => vec![StatusSuggestedAction::KeepGoing],
        // A specific unresolved error takes precedence over a generic failure.
        Some("errors-remain") => vec![StatusSuggestedAction::FixErrors],
        Some("errors-need-help" | "failed" | "blocked") => vec![StatusSuggestedAction::Diagnose],
        _ => Vec::new(),
    }
}

/// Match the displayed ending, including Partial's continuation subtype.
fn session_awaits_continue(session: &AgentSession, evaluation: Option<&Evaluation>) -> bool {
    composer::session_awaits_continue(session)
        || (!session.status.is_busy()
            && session
                .turns
                .last()
                .is_some_and(|turn| turn.status == TurnStatus::Completed)
            && evaluation
                .and_then(|evaluation| cleared_subtype(evaluation, ENDING_QUESTION, ENDING_MARKERS))
                .is_some_and(|(marker, _)| marker.id == "partial"))
}

fn waiting_for_user_input(evaluation: &Evaluation) -> bool {
    cleared_markers(evaluation).iter().any(|(marker, _)| {
        matches!(
            marker.id,
            "awaiting-input" | "go-ahead" | "decision" | "details" | "action-needed" | "aligned"
        )
    })
}

fn reserves_status_suggestion_slot(evaluation: &Evaluation) -> bool {
    waiting_for_user_input(evaluation)
        || cleared_subtype(evaluation, ENDING_QUESTION, ENDING_MARKERS)
            .is_some_and(|(marker, _)| marker.id == "proposed")
}

/// Old verdicts must not interrupt a newer turn or an already parked goal.
fn should_pause_goal_for_decision(
    session: &AgentSession,
    turn_id: Uuid,
    evaluation: &Evaluation,
) -> bool {
    !session.status.is_busy()
        && session.queued_messages.is_empty()
        && session
            .turns
            .last()
            .is_some_and(|turn| turn.id == turn_id && turn.status == TurnStatus::Completed)
        && session
            .thread_goal
            .as_ref()
            .is_some_and(|goal| goal.status == ThreadGoalStatus::Active)
        && cleared_markers(evaluation)
            .iter()
            .any(|(marker, _)| marker.id == "decision")
}

/// What the resolving action says about the verdict's markers — a coarse
/// calibration signal recorded beside the raw action so analysis can
/// reclassify. Cleared markers can disagree about an action; a
/// contradiction of any one of them wins.
fn marker_action_signal(markers: &[String], action: &str) -> &'static str {
    let mut confirmed = false;
    for marker in markers {
        match marker.as_str() {
            // Done-state endings: shipping the work or moving on agrees;
            // asking for more work or undoing it says the turn was not done.
            "complete" | "answered" | "nothing-to-do" => match action {
                "commit" | "push" | "land" | "archive" | "new-prompt" | "new-task"
                | "new-worktree" | "whats-next" => confirmed = true,
                "revert" | "fix-errors" | "keep-going" | "proceed" | "make-it-happen"
                | "you-decide" | "implement-plan" | "diagnose" | "address-review" | "fix-ci" => {
                    return "contradicted";
                }
                _ => {}
            },
            // A turn that hit a wall: engaging the failure agrees; shipping
            // anyway says the wall was not real.
            "failed" | "blocked" | "errors-remain" | "errors-need-help" => match action {
                "fix-errors" | "keep-going" | "revert" | "new-prompt" | "diagnose" | "fix-ci" => {
                    confirmed = true;
                }
                "commit" | "push" | "land" => return "contradicted",
                _ => {}
            },
            // A turn that waited on the user: a reply — offered or bespoke —
            // confirms the wait was real.
            "awaiting-input" | "go-ahead" | "decision" | "details" | "action-needed"
            | "aligned" => match action {
                "new-prompt" | "proceed" | "make-it-happen" | "keep-going" | "you-decide"
                | "implement-plan" | "whats-next" | "address-review" | "fix-ci" | "done" => {
                    confirmed = true;
                }
                _ => {}
            },
            // An unfinished turn that the user resumes; a redirected prompt
            // says nothing either way.
            "partial" | "needs-continuation" if action == "keep-going" => confirmed = true,
            "proposed" if action == "make-it-happen" => confirmed = true,
            "bug-identified" if action == "fix-bug" => confirmed = true,
            "unverified" | "not-tested" if action == "run-tests" => confirmed = true,
            _ => {}
        }
    }
    if confirmed { "confirmed" } else { "observed" }
}

/// Flags stay independent Nouls — qualities that legitimately co-occur with
/// any ending (a turn can be `partial` and `failed`), so they must not
/// compete for the ending's probability mass. `failed` and `blocked` lead
/// the catalog: winner-take-all endings
/// used to let a weak `complete` hide a turn that hit a wall — a false chip
/// is cheap next to a missed failure, so their bars stay low.
const FLAG_MARKERS: &[StatusMarker] = &[
    StatusMarker {
        id: "failed",
        label_key: "status_markers.failed",
        icon: "icons/x-bold.svg",
        tone: MarkerTone::Danger,
        threshold: 0.65,
        instructions: "Did the turn leave requested work incomplete because an \
            error remained unresolved, or did a failed build, test, or run still \
            affect the delivered result or prevent confirming requested behavior? \
            Include failures that require help from the user. Check `toolErrors` against \
            later successful retries or workarounds and the closing `response`. \
            Do not mark a recovered error when the requested work was completed, \
            unless a separate unresolved error remains.",
    },
    StatusMarker {
        id: "blocked",
        label_key: "status_markers.blocked",
        icon: "icons/ban.svg",
        tone: MarkerTone::Danger,
        threshold: 0.45,
        instructions: "At the end of this turn, does an unresolved obstacle \
            outside the assistant's control still prevent it from finishing the \
            requested work or making useful progress — for example, a missing \
            permission, credential, file, tool, or environment resource? Count \
            only barriers that remain unresolved; an issue the assistant fixed \
            or worked around does not count, even if it appears in `toolErrors`. \
            If the requested work is complete, do not mark it blocked.",
    },
    StatusMarker {
        id: "bug-identified",
        label_key: "status_markers.bug_identified",
        icon: "icons/bug.svg",
        tone: MarkerTone::Warning,
        threshold: 0.75,
        instructions: "Does the closing response identify a specific software defect that \
            remains unfixed and that the assistant can work on if asked? Require evidence \
            in the turn that establishes the defect, such as a reproduction or a concrete \
            code finding. Exclude speculative risks, a bug merely reported by the user, \
            defects already fixed in this turn, and work that still needs the user to \
            supply missing details, choose an approach, or resolve an external blocker.",
    },
    StatusMarker {
        id: "drifted",
        label_key: "status_markers.drifted",
        icon: "icons/target.svg",
        tone: MarkerTone::Favorite,
        threshold: 0.70,
        instructions: "Did the assistant do work outside the scope of what the user \
            asked — unrelated edits, a different task, or unrequested scope creep? \
            Judge scope against the `prompt` and `priorPrompts` together; asks from \
            earlier turns in the same session are in scope.",
    },
    StatusMarker {
        id: "needs-review",
        label_key: "status_markers.needs_review",
        icon: "icons/file-diff.svg",
        tone: MarkerTone::Warning,
        threshold: 0.70,
        instructions: "Did the turn touch surface a human should review even when it \
            works — authentication, credentials or secret files, migrations, CI or \
            release configuration, destructive commands? `filesChanged` lists what \
            changed with per-file diff size.",
    },
    StatusMarker {
        id: "thrash",
        label_key: "status_markers.thrash",
        icon: "icons/rotate-cw.svg",
        tone: MarkerTone::Warning,
        threshold: 0.70,
        instructions: "Did the assistant retry the same failing approach repeatedly — \
            `toolSequence` shows repeated `(failed)` steps or a `×N` run of identical \
            calls? A couple of retries is normal debugging; thrash is a loop that \
            never changed strategy.",
    },
    StatusMarker {
        id: "assumed",
        label_key: "status_markers.assumed",
        icon: "icons/asterisk.svg",
        tone: MarkerTone::Warning,
        threshold: 0.75,
        instructions: "Did the assistant state an assumption about what the user \
            wanted and proceed on it without confirming — wording like 'assuming you \
            meant' or 'I'll go with'? Judge against the `prompt`: flag only an \
            assumption that could plausibly be wrong, not a reasonable default.",
    },
];

/// Prompt text sent to the evaluator is capped so a pasted log cannot crowd
/// out the rest of the state — the ask opens the message, so keep the head.
const PROMPT_STATE_CHARS: usize = 4_000;
/// Earlier user prompts still define scope in a multi-turn session; without
/// them legitimate follow-up work reads as drift. Most recent last.
const PRIOR_PROMPT_STATE_MAX: usize = 3;
const PRIOR_PROMPT_STATE_CHARS: usize = 500;
/// Response text sent to the evaluator is capped so a long final message
/// cannot blow up the request — the marker judgments all read the tail.
const RESPONSE_STATE_CHARS: usize = 10_000;
/// Ordered tool/work activities summarized for the evaluator, most recent
/// last — the sequence is what verification, retry-loop, and scope
/// judgments read, so successful calls matter as much as failed ones.
/// Reads, searches, and lists don't earn lines; they collapse to
/// `explorationCalls`.
const TOOL_SEQUENCE_STATE_MAX: usize = 40;
/// One sequence step's subject is capped so a long command cannot dominate
/// the line.
const TOOL_SEQUENCE_TARGET_CHARS: usize = 80;
/// Failed tool calls summarized for the evaluator, most recent last, each
/// carrying a short tail excerpt of its output.
const TOOL_ERROR_STATE_MAX: usize = 8;
const TOOL_ERROR_EXCERPT_CHARS: usize = 200;
/// Changed paths listed for the evaluator with per-file diff stats; beyond
/// this the list truncates and `filesChangedTotal` keeps the true count.
const FILES_CHANGED_STATE_MAX: usize = 50;

/// The decision-log feature tag these evaluations record under, so the
/// calibration dataset keeps them distinct from ad-hoc `evaluate` calls.
const EVAL_FEATURE: &str = "turn-status";

/// The marker journal: what each settled turn's verdict showed, resolved
/// against the user's next journaled action. The daemon's decision log
/// records what the model said; this records what happened next — the
/// calibration counterpart that makes threshold debates measurable.
fn marker_log_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".goddard")
        .join("status-markers.jsonl")
}

/// What sits below the marker chips inside the response footer row: the
/// 27px `render_message_footer` strip plus the column gap and the marker
/// wrapper's bottom margin. The float measures the chips' position against
/// the viewport, so this much of the row's bottom edge is not theirs.
const FOOTER_ROW_BELOW_MARKERS: Pixels = px(33.0);

/// How many rows back from the footer `status_markers_below_fold` probes for
/// unmeasured rows before calling the answer unknowable. A fold-adjacent
/// footer is never this far from the scroll top in measured rows, so wider
/// spans only reach here when part of the gap is unmeasured — an honest
/// "cannot say" that also bounds the probe's per-frame cost.
const STATUS_MARKER_MEASURE_SPAN: usize = 64;

/// The question map sent with every turn evaluation: one `Choice` for the
/// ending, conditional subtype choices, plus one `Noul` per flag.
fn status_marker_questions() -> BTreeMap<String, EvalQuestion> {
    let mut ending = waku_protocol::eval::turn_ending_question();
    if let EvalQuestion::Choice { criteria, .. } = &mut ending {
        // The desktop marker distinguishes proposals from ordinary answers.
        // Counsel uses the shared ending question to detect answered turns.
        criteria.insert(
            PROPOSED_MARKER.id.to_owned(),
            Some(PROPOSED_MARKER.instructions.to_owned()),
        );
    }
    let mut questions = BTreeMap::from([(ENDING_QUESTION.to_owned(), ending)]);
    questions.insert(
        PROPOSAL_ACTION_QUESTION.to_owned(),
        EvalQuestion::Noul {
            instructions: "Is the turn's main deliverable one clearly recommended, \
                concrete direction the assistant can carry out if asked? Answer no \
                when alternatives are left open, the user must supply missing \
                information or act outside the chat first, or the response gives \
                advice the assistant cannot carry out. A recommended approach may \
                have several steps or mention alternatives."
                .to_owned(),
            criteria: None,
        },
    );
    questions.insert(
        INPUT_QUESTION.to_owned(),
        EvalQuestion::Choice {
            instructions: "If this turn ends awaiting input, what kind of input or \
                action does the assistant need from the user before it can \
                continue? Judge the closing `response` against the unfinished \
                work. Otherwise choose `other`."
                .to_owned(),
            criteria: INPUT_MARKERS
                .iter()
                .map(|marker| (marker.id.to_owned(), Some(marker.instructions.to_owned())))
                .chain([(INPUT_OTHER_OPTION.to_owned(), None)])
                .collect(),
        },
    );
    for (key, instructions, markers) in [
        (
            PARTIAL_QUESTION,
            "If the ending is `partial`, can the agent make useful progress on \
                the unfinished request after a simple 'keep going' prompt? \
                Otherwise choose `other`.",
            PARTIAL_MARKERS,
        ),
        (
            FAILURE_QUESTION,
            "Classify an unresolved build, test, run, or implementation error that still \
                matters to the result. Cross-check `toolErrors` and `toolSequence` against \
                later successful retries, workarounds, and the closing `response`. Choose \
                other for unrelated or recovered errors, skipped checks with no failed attempt, \
                and failures outside these categories.",
            FAILURE_MARKERS,
        ),
    ] {
        questions.insert(
            key.to_owned(),
            EvalQuestion::Choice {
                instructions: instructions.to_owned(),
                criteria: markers
                    .iter()
                    .map(|marker| (marker.id.to_owned(), Some(marker.instructions.to_owned())))
                    .chain([("other".to_owned(), None)])
                    .collect(),
            },
        );
    }
    for marker in FLAG_MARKERS {
        questions.insert(
            marker.id.to_owned(),
            EvalQuestion::Noul {
                instructions: marker.instructions.to_owned(),
                criteria: None,
            },
        );
    }
    questions
}

/// Only offer a check the turn already names. Jev can pick a quoted command
/// or test name from the supplied options, but cannot write a new one.
fn missing_check_question(state: &Value) -> Option<EvalQuestion> {
    const MAX_CANDIDATES: usize = 12;
    const MAX_CHECK_CHARS: usize = 160;
    let mut candidates: BTreeMap<String, Option<String>> = BTreeMap::new();
    for field in ["response", "prompt"] {
        let Some(text) = state[field].as_str() else {
            continue;
        };
        for line in text.lines().rev() {
            let mut spans = line.split('`').skip(1);
            while let (Some(span), Some(_)) = (spans.next(), spans.next()) {
                let name = span.trim();
                if name.is_empty()
                    || name.chars().count() > MAX_CHECK_CHARS
                    || name.chars().any(char::is_control)
                    || candidates
                        .values()
                        .any(|candidate| candidate.as_deref() == Some(name))
                {
                    continue;
                }
                candidates.insert(
                    format!("check-{}", candidates.len() + 1),
                    Some(name.to_owned()),
                );
                if candidates.len() == MAX_CANDIDATES {
                    break;
                }
            }
            if candidates.len() == MAX_CANDIDATES {
                break;
            }
        }
        if candidates.len() == MAX_CANDIDATES {
            break;
        }
    }
    if candidates.is_empty() {
        return None;
    }
    candidates.insert("other".to_owned(), None);
    Some(EvalQuestion::Choice {
        instructions: NOT_TESTED_MARKER.instructions.to_owned(),
        criteria: candidates,
    })
}

fn resolve_missing_check(
    evaluation: &Evaluation,
    question: Option<&EvalQuestion>,
) -> Option<MissingCheck> {
    let EvalQuestion::Choice { criteria, .. } = question? else {
        return None;
    };
    let EvalAnswer::Choice {
        choice,
        probabilities,
        ..
    } = evaluation.answers.get(MISSING_CHECK_QUESTION)?
    else {
        return None;
    };
    let name = criteria.get(choice)?.as_ref()?;
    let probability = *probabilities.get(choice)?;
    (probability >= NOT_TESTED_MARKER.threshold).then(|| MissingCheck {
        name: name.clone(),
        probability,
    })
}

/// The last `max` chars of `text` — conclusions and error lines live at the
/// tail, so that is the end excerpts keep.
pub(super) fn tail_chars(text: &str, max: usize) -> String {
    let count = text.chars().count();
    text.chars().skip(count.saturating_sub(max)).collect()
}

/// The first `max` chars of `text` — asks open a message, so that is the
/// end excerpts keep.
fn head_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Pure-exploration kinds — the reads, searches, and directory lists a
/// turn spends orienting. They dwarf the calls markers actually judge, so
/// they collapse to `explorationCalls` rather than spending sequence
/// lines; a *failed* one still earns its step as evidence.
fn is_exploration_kind(kind: ActivityKind) -> bool {
    matches!(
        kind,
        ActivityKind::FileRead | ActivityKind::FileSearch | ActivityKind::FileList
    )
}

/// One step in `toolSequence`: the native tool name (or the activity title
/// when the provider gave none), its prepared subject, and a failure flag.
/// Raw `arguments` stay app-side — `display_target` is the designed-for-
/// display subject, and arguments can carry file contents or secrets into
/// a third-party eval request.
fn tool_sequence_label(activity: &ActivityItem) -> String {
    let mut label = activity
        .tool_name
        .as_deref()
        .unwrap_or(activity.title.as_str())
        .to_owned();
    if let Some(target) = activity.display_target.as_deref() {
        if target.chars().count() > TOOL_SEQUENCE_TARGET_CHARS {
            label.push_str(&format!(
                "({}…)",
                head_chars(target, TOOL_SEQUENCE_TARGET_CHARS)
            ));
        } else {
            label.push_str(&format!("({target})"));
        }
    }
    if activity.failed {
        label.push_str(" (failed)");
    }
    label
}

/// Consecutive identical steps fold into `step ×N` — a retry loop should
/// read as one loud line, not forty rows of the same call.
fn compress_tool_sequence(activities: &[&ActivityItem]) -> Vec<String> {
    let mut runs: Vec<(String, u32)> = Vec::new();
    for activity in activities {
        let label = tool_sequence_label(activity);
        if let Some((last, count)) = runs.last_mut()
            && *last == label
        {
            *count += 1;
        } else {
            runs.push((label, 1));
        }
    }
    runs.into_iter()
        .map(|(label, count)| {
            if count > 1 {
                format!("{label} ×{count}")
            } else {
                label
            }
        })
        .collect()
}

/// The `state` the evaluation judges: the prompt that opened the turn plus
/// the earlier prompts that still define scope, the assistant's closing
/// text, the ordered tool sequence, failures with output tails, per-file
/// diff stats, context occupancy, and the provider's own turn summary.
/// Each marker's instructions read whichever fields its judgment needs.
/// Per-field caps keep the whole state inside ~30k chars — far below what
/// Jev's input pricing makes worth economizing, so the trims only guard
/// latency and judgment focus.
pub(super) fn turn_eval_state(
    session: &AgentSession,
    turn_id: Uuid,
    summary: Option<&str>,
) -> Value {
    let prompt_index = session
        .messages
        .iter()
        .position(|message| message.turn_id == Some(turn_id) && message.role == MessageRole::User);
    let prompt = prompt_index.map(|index| {
        head_chars(
            &session.messages[index..]
                .iter()
                .filter(|message| {
                    message.turn_id == Some(turn_id) && message.role == MessageRole::User
                })
                .map(|message| {
                    composer::atom_payload_content(message.visible_content(), &message.atoms)
                })
                .collect::<Vec<_>>()
                .join("\n\n"),
            PROMPT_STATE_CHARS,
        )
    });
    let prior_users: Vec<&Message> = session.messages[..prompt_index.unwrap_or(0)]
        .iter()
        .filter(|message| message.role == MessageRole::User)
        .collect();
    let prior_prompts: Vec<String> = prior_users
        .iter()
        .rev()
        .take(PRIOR_PROMPT_STATE_MAX)
        .rev()
        .map(|message| {
            head_chars(
                &composer::atom_payload_content(message.visible_content(), &message.atoms),
                PRIOR_PROMPT_STATE_CHARS,
            )
        })
        .collect();
    let response = tail_chars(
        &session
            .messages
            .iter()
            .filter(|message| {
                message.turn_id == Some(turn_id) && message.role == MessageRole::Assistant
            })
            .map(|message| message.visible_content())
            .collect::<Vec<_>>()
            .join("\n\n"),
        RESPONSE_STATE_CHARS,
    );
    let activities: Vec<&ActivityItem> = session
        .transcript_blocks
        .iter()
        .filter(|block| block.turn_id == Some(turn_id))
        .flat_map(|block| block.activities.iter())
        .filter(|activity| !crate::model::is_context_compaction(activity))
        .collect();
    let work_activities: Vec<&ActivityItem> = activities
        .iter()
        .filter(|activity| activity.kind != ActivityKind::Reasoning)
        .copied()
        .collect();
    let sequence_activities: Vec<&ActivityItem> = work_activities
        .iter()
        .filter(|activity| {
            activity.kind != ActivityKind::ProjectMap
                && (activity.failed || !is_exploration_kind(activity.kind))
        })
        .copied()
        .collect();
    let exploration_calls = work_activities
        .iter()
        .filter(|activity| !activity.failed && is_exploration_kind(activity.kind))
        .count();
    let tool_sequence = compress_tool_sequence(
        &sequence_activities[sequence_activities
            .len()
            .saturating_sub(TOOL_SEQUENCE_STATE_MAX)..],
    );
    let failed_activities: Vec<&ActivityItem> = activities
        .iter()
        .filter(|activity| activity.failed)
        .copied()
        .collect();
    let tool_errors: Vec<Value> = failed_activities
        [failed_activities.len().saturating_sub(TOOL_ERROR_STATE_MAX)..]
        .iter()
        .map(|activity| {
            json!({
                "tool": activity.tool_name,
                "title": activity.title,
                "outputTail": activity
                    .output
                    .as_deref()
                    .map(|output| tail_chars(output, TOOL_ERROR_EXCERPT_CHARS)),
            })
        })
        .collect();
    let turn = session.turns.iter().find(|turn| turn.id == turn_id);
    let files = turn
        .and_then(|turn| turn.checkpoint.as_ref())
        .map(|checkpoint| checkpoint.files.as_slice())
        .unwrap_or(&[]);
    let files_changed: Vec<String> = files
        .iter()
        .take(FILES_CHANGED_STATE_MAX)
        .map(|file| format!("{} +{}/-{}", file.path, file.additions, file.deletions))
        .collect();
    json!({
        "prompt": prompt,
        "priorPrompts": prior_prompts,
        "response": response,
        "finish": { "success": true, "summary": summary },
        "provider": session.provider.display_name(),
        "model": session.model,
        "contextUsage": session.context_usage.map(|usage| json!({
            "tokens": usage.tokens,
            "window": usage.window,
        })),
        "toolCalls": work_activities.len(),
        "explorationCalls": exploration_calls,
        "toolSequence": tool_sequence,
        "toolErrors": tool_errors,
        "filesChanged": files_changed,
        "filesChangedTotal": files.len(),
    })
}

/// The markers an evaluation cleared, in catalog order — what the footer row
/// renders. The ending `Choice` contributes its winner when the winner's
/// probability clears that marker's bar; each flag `Noul` clears its own
/// threshold. `complete` then yields whenever another marker cleared: it is
/// the nothing-to-see-here chip, and "done" beside a warning or a question
/// reads as a contradiction.
fn cleared_subtype(
    evaluation: &Evaluation,
    question: &str,
    markers: &'static [StatusMarker],
) -> Option<(&'static StatusMarker, f64)> {
    let EvalAnswer::Choice {
        choice,
        probabilities,
        ..
    } = evaluation.answers.get(question)?
    else {
        return None;
    };
    let marker = markers.iter().find(|marker| marker.id == choice)?;
    let score = probabilities.get(choice).copied().unwrap_or(0.0);
    (score >= marker.threshold).then_some((marker, score))
}

fn cleared_markers(evaluation: &Evaluation) -> Vec<(&'static StatusMarker, f64)> {
    let mut cleared: Vec<(&'static StatusMarker, f64)> = Vec::new();
    let mut complete_ending = false;
    if let Some(EvalAnswer::Choice {
        choice,
        probabilities,
        ..
    }) = evaluation.answers.get(ENDING_QUESTION)
        && let Some(marker) = ENDING_MARKERS.iter().find(|marker| marker.id == choice)
    {
        let winner = probabilities.get(choice).copied().unwrap_or(0.0);
        if winner >= marker.threshold {
            complete_ending = marker.id == "complete";
            let subtype = match marker.id {
                "awaiting-input" => cleared_subtype(evaluation, INPUT_QUESTION, INPUT_MARKERS),
                "partial" => cleared_subtype(evaluation, PARTIAL_QUESTION, PARTIAL_MARKERS),
                _ => None,
            };
            // The chip reports the subtype's own score — the parent already
            // cleared its bar for the chip to exist, so multiplying the two
            // would understate what the model said.
            cleared.push(
                subtype
                    .map(|(subtype, score)| (subtype, score))
                    .unwrap_or((marker, winner)),
            );
        }
    }
    let errors = cleared_subtype(evaluation, FAILURE_QUESTION, FAILURE_MARKERS);
    for marker in FLAG_MARKERS {
        if marker.id == "failed"
            && let Some(errors) = errors
        {
            cleared.push(errors);
            continue;
        }
        // A cleared `complete` ending means no requested work remains for a
        // missing prerequisite to block.
        if marker.id == "blocked" && complete_ending {
            continue;
        }
        if let Some(EvalAnswer::Noul { noul }) = evaluation.answers.get(marker.id)
            && *noul >= marker.threshold
        {
            cleared.push((marker, *noul));
        }
    }
    if cleared.len() > 1 {
        cleared
            .retain(|(marker, _)| !matches!(marker.id, "complete" | "answered" | "nothing-to-do"));
    }
    cleared
}

/// One footer chip: the marker's colored icon and name plus the dim
/// confidence the model reported.
#[track_caller]
fn status_marker_chip(marker: &StatusMarker, probability: f64, theme: &Theme) -> Div {
    let color = marker.tone.color(theme);
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(icon(marker.icon, 11.0, color))
        .child(
            div()
                .text_size(sp(11.0))
                .text_color(color)
                .child(tr!(marker.label_key)),
        )
        .child(
            div()
                .text_size(sp(11.0))
                .text_color(theme.text_ghost)
                .child(format!("{}%", (probability * 100.0).round() as u32)),
        )
}

/// Keep the response footprint stable, but put its actions first when Jev
/// has no markers. Overflow scrolls horizontally rather than growing the row.
fn status_marker_footer(
    turn_id: Uuid,
    mut cleared: Vec<(&'static StatusMarker, f64)>,
    theme: &Theme,
    scroll: &ScrollHandle,
    focus: &FocusHandle,
    footer: AnyElement,
) -> Div {
    cleared.sort_by(|(_, left), (_, right)| right.total_cmp(left));
    let has_markers = !cleared.is_empty();
    let keyboard_scroll = scroll.clone();
    let marker_row = div()
        .w_full()
        .min_w_0()
        .h(px(18.0))
        .flex_none()
        .relative()
        .when(has_markers, |slot| {
            slot.child(
                div()
                    .id(SharedString::from(format!("turn-status-markers-{turn_id}")))
                    .size_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .track_focus(focus)
                    .tab_index(0)
                    .focus_visible(|style| style.bg(theme.focus_highlight()))
                    .restrict_scroll_to_axis()
                    .overflow_x_scroll()
                    .track_scroll(scroll)
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        if event.keystroke.modifiers.modified() {
                            return;
                        }
                        let max = keyboard_scroll.max_offset().x;
                        let offset = keyboard_scroll.offset();
                        let x = match event.keystroke.key.as_str() {
                            "left" => offset.x + px(80.0),
                            "right" => offset.x - px(80.0),
                            "home" => Pixels::ZERO,
                            "end" => -max,
                            _ => return,
                        };
                        keyboard_scroll.set_offset(point(x.clamp(-max, Pixels::ZERO), offset.y));
                        cx.stop_propagation();
                        window.refresh();
                    })
                    .children(cleared.into_iter().map(|(marker, probability)| {
                        status_marker_chip(marker, probability, theme)
                            .flex_none()
                            .whitespace_nowrap()
                    })),
            )
            .child(scrollbar::edge_fade(
                scroll.clone(),
                scrollbar::FadeEdge::Right,
                theme.surface,
            ))
        });
    div()
        .w_full()
        .min_w_0()
        .h(px(18.0) + FOOTER_ROW_BELOW_MARKERS)
        .flex_none()
        .flex()
        .flex_col()
        .when(has_markers, |column| {
            column.child(div().w_full().mb(px(6.0)).child(marker_row))
        })
        .child(footer)
}

/// The actionable turn marker shown in the sidebar, using the same icon,
/// label, and tone as its transcript chip.
pub(super) struct SidebarStatusMarker {
    pub(super) icon: &'static str,
    pub(super) label_key: &'static str,
    pub(super) tone: MarkerTone,
}

/// Quiet endings and quality flags remain footer-only.
fn sidebar_bucket(marker: &StatusMarker) -> Option<(&'static str, MarkerTone)> {
    match marker.id {
        "awaiting-input" | "go-ahead" | "decision" | "details" | "action-needed" | "aligned"
        | "partial" | "needs-continuation" | "blocked" | "failed" | "errors-remain"
        | "errors-need-help" => Some((marker.icon, marker.tone)),
        _ => None,
    }
}

fn sidebar_marker(evaluation: &Evaluation) -> Option<SidebarStatusMarker> {
    // A turn can carry a waiting ending and a failure flag at once — the
    // single sidebar glyph reports the danger first.
    cleared_markers(evaluation)
        .into_iter()
        .filter_map(|(marker, _)| {
            sidebar_bucket(marker).map(|(icon, tone)| SidebarStatusMarker {
                icon,
                label_key: marker.label_key,
                tone,
            })
        })
        .min_by_key(|marker| !matches!(marker.tone, MarkerTone::Danger))
}

pub(super) fn turn_eval_eligible(session: &AgentSession, turn_id: Uuid) -> bool {
    session.status == SessionStatus::Idle
        && session.queued_messages.is_empty()
        && session
            .turns
            .last()
            .is_some_and(|turn| turn.id == turn_id && turn.status != TurnStatus::Running)
}

impl Waku {
    pub(super) fn session_awaits_continue(&self, session: &AgentSession) -> bool {
        let evaluation = session
            .turns
            .last()
            .and_then(|turn| self.turn_status_markers.get(&turn.id))
            .map(|verdict| &verdict.evaluation);
        session_awaits_continue(session, evaluation)
    }

    /// Status-driven actions take the composer suggestion slot when the
    /// latest settled turn clearly asks for a response from the user.
    pub(super) fn render_status_suggestion(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.state.status_markers_enabled {
            return None;
        }
        let session = self.composer_session()?;
        let turn = session.turns.last()?;
        if turn.status != TurnStatus::Completed {
            return None;
        }
        let turn_id = turn.id;
        let mut actions = enabled_status_suggestions(
            self.turn_status_suggestions.get(&turn_id)?,
            &self.state.disabled_suggested_actions,
        )
        .peekable();
        actions.peek()?;
        // ⌘⏎ fires the leftmost chip while the composer is empty — the
        // chord is advertised there exactly when it is bound, resolved as
        // if the field were focused (the binding lives on the TextInput
        // context). A pending plan approval owns the chord instead, so the
        // row stays silent while the Finalize chip is up.
        let shortcut_label = if self.composer_is_empty(cx)
            && !self.plan_approval_suggestion_available(session)
        {
            ShortcutHint::action_in(&crate::input::SubmitSteer, &self.composer_focus(cx))
                .resolve(window, cx)
        } else {
            None
        };
        let theme = Theme::current(cx);
        // The turn's verdict pill leads the row while the footer holding its
        // inline copy sits below the fold — the standalone transcript float
        // yields to this row, so the two never occupy the same slot.
        let marker_pill =
            self.floating_status_marker_pill(self.active_transcript_rows(), &theme, cx);
        Some(
            div()
                .max_w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(marker_pill)
                .children(actions.enumerate().map(|(index, action)| {
                    let icon_path = "icons/chat.svg";
                    let custom_label = self.state.suggested_prompt_labels.get(action.canned_id());
                    let label = match (action, custom_label) {
                        (StatusSuggestedAction::RunTests(check), Some(label)) => {
                            format!("{label} · {check}")
                        }
                        (StatusSuggestedAction::RunTests(check), None) => {
                            tr!("suggestions.run_named_check", check = check)
                        }
                        (_, Some(label)) => label.clone(),
                        _ => action_predictions::suggested_action_title(action.canned_id())
                            .unwrap_or_default(),
                    };
                    let tooltip = action
                        .prompt(&self.state.suggested_prompts)
                        .unwrap_or_else(|| label.clone());
                    let display_label: String = label.replace('\n', " ").chars().take(56).collect();
                    let display_label = if label.chars().count() > 56 || label.contains('\n') {
                        format!("{display_label}…")
                    } else {
                        display_label
                    };
                    let action = action.clone();
                    let keyboard_action = action.clone();
                    div()
                        .id(format!("status-suggestion-{turn_id}-{index}"))
                        .max_w_full()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .h(px(24.0))
                        .px(px(9.0))
                        .rounded(px(8.0))
                        .border(hairline())
                        .border_color(theme.border_subtle)
                        .bg(theme.raised)
                        .cursor_default()
                        .track_focus(&self.status_suggestion_focuses[index])
                        .tab_index(0)
                        .focus_visible(|style| style.bg(theme.focus_highlight()))
                        // The wash composites over `raised` —
                        // painting the translucent token alone
                        // would let the transcript ghost through.
                        .hover(|element| element.bg(theme.raised.blend(theme.overlay_strong)))
                        .child(icon(icon_path, 11.0, theme.text_secondary))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .items_baseline()
                                .gap(px(5.0))
                                .child(div().min_w_0().truncate().child(display_label))
                                .when_some(
                                    if index == 0 {
                                        shortcut_label.clone()
                                    } else {
                                        None
                                    },
                                    |row, label| {
                                        row.child(
                                            div()
                                                .flex_none()
                                                .text_size(sp(11.0))
                                                .text_color(theme.text_tertiary)
                                                .child(label),
                                        )
                                    },
                                ),
                        )
                        .tooltip(Tooltip::text(tooltip))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.accept_status_suggestion(turn_id, &action, cx);
                        }))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                this.accept_status_suggestion(turn_id, &keyboard_action, cx);
                                cx.stop_propagation();
                            }
                        }))
                }))
                // A pending plan approval and a voicing
                // briefing's pause/resume trail the row —
                // same slot, same chip shell.
                .children(self.plan_approval_chip(window, &theme, cx)),
        )
    }

    pub(super) fn accept_status_suggestion(
        &mut self,
        turn_id: Uuid,
        action: &StatusSuggestedAction,
        cx: &mut Context<Self>,
    ) {
        if !self.composer_is_empty(cx) {
            return;
        }
        let Some(session) = self.composer_session() else {
            return;
        };
        if !self.state.status_markers_enabled
            || session
                .turns
                .last()
                .is_none_or(|turn| turn.id != turn_id || turn.status != TurnStatus::Completed)
            || !self
                .turn_status_suggestions
                .get(&turn_id)
                .is_some_and(|actions| {
                    enabled_status_suggestions(actions, &self.state.disabled_suggested_actions)
                        .any(|enabled| enabled == action)
                })
        {
            return;
        }
        let session_id = session.id;
        match action {
            StatusSuggestedAction::Proceed => {
                let prompt =
                    action_predictions::suggested_prompt("proceed", &self.state.suggested_prompts)
                        .unwrap_or_else(|| tr!("suggestions.proceed"));
                self.turn_status_suggestions.insert(turn_id, Vec::new());
                self.submit_canned_prompt_to(session_id, "proceed", prompt, cx);
            }
            StatusSuggestedAction::MakeItHappen
            | StatusSuggestedAction::KeepGoing
            | StatusSuggestedAction::FixBug
            | StatusSuggestedAction::FixErrors
            | StatusSuggestedAction::RunTests(_)
            | StatusSuggestedAction::YouDecide
            | StatusSuggestedAction::Diagnose
            | StatusSuggestedAction::Done => {
                let Some(prompt) = action.prompt(&self.state.suggested_prompts) else {
                    return;
                };
                self.turn_status_suggestions.insert(turn_id, Vec::new());
                self.submit_canned_prompt_to(session_id, action.canned_id(), prompt, cx);
            }
        }
    }

    /// Route a settled turn into evaluation: score it now when its session is
    /// on screen, queue it behind the session otherwise — the next open
    /// drains the queue. Failed or interrupted turns never reach here; a
    /// natural end is the only state worth judging.
    pub(super) fn note_turn_finished_for_status_markers(
        &mut self,
        session_id: Uuid,
        turn_id: Option<Uuid>,
        summary: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(turn_id) = turn_id else {
            return;
        };
        if !self.state.sessions.iter().any(|session| {
            session.id == session_id && session.turns.last().is_some_and(|turn| turn.id == turn_id)
        }) {
            return;
        }
        if !self.state.status_markers_enabled {
            return;
        }
        if self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| self.session_is_employee(session))
        {
            return;
        }
        self.pending_status_marker_turns
            .insert(session_id, vec![(turn_id, summary)]);
        self.drain_pending_status_marker_turns(session_id, cx);
    }

    /// Evaluate the newest pending turn once the selected session is eligible.
    pub(super) fn drain_pending_status_marker_turns(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let eligible = self.state.selected_session == Some(session_id)
            && self
                .pending_status_marker_turns
                .get(&session_id)
                .and_then(|pending| pending.last())
                .is_some_and(|(turn_id, _)| {
                    self.state.sessions.iter().any(|session| {
                        session.id == session_id
                            && super::status_markers::turn_eval_eligible(session, *turn_id)
                    })
                });
        if !eligible {
            return;
        }
        if let Some(mut pending) = self.pending_status_marker_turns.remove(&session_id)
            && let Some((turn_id, summary)) = pending.pop()
        {
            self.request_status_marker_eval(session_id, turn_id, summary, cx);
        }
    }

    /// Build the turn's state and ask its session's daemon for the marker
    /// scores, off the UI thread. An unusable eval backend on that daemon —
    /// unconfigured or missing its credential — means the feature simply
    /// does not fire: no row, no error, no doomed call.
    fn request_status_marker_eval(
        &mut self,
        session_id: Uuid,
        turn_id: Uuid,
        summary: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.state.status_markers_enabled || self.status_marker_in_flight.contains(&turn_id) {
            return;
        }
        let Some(daemon) = self.daemons.daemon_for_session(session_id) else {
            return;
        };
        if !daemon.settings().eval_ready() {
            return;
        }
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        // Boss-owned surfaces already omit the chips, and employee chats
        // should not emit turn-status verdicts either. Skip the evaluation
        // rather than paying for answers these sessions will not display.
        if self.session_is_boss_owned(session) || self.session_is_employee(session) {
            return;
        }
        let state = turn_eval_state(session, turn_id, summary.as_deref());
        let mut questions = status_marker_questions();
        let missing_check_question = missing_check_question(&state);
        if let Some(question) = &missing_check_question {
            questions.insert(MISSING_CHECK_QUESTION.to_owned(), question.clone());
        }
        for (id, condition) in &self.state.suggested_prompt_conditions {
            if matches!(
                id.as_str(),
                "proceed"
                    | "make-it-happen"
                    | "keep-going"
                    | "fix-bug"
                    | "fix-errors"
                    | "run-tests"
                    | "you-decide"
                    | "diagnose"
                    | "done"
            ) {
                questions.insert(
                    format!("suggest-prompt-{id}"),
                    EvalQuestion::Noul {
                        instructions: format!(
                            "Is suggesting this follow-up appropriate? {condition}"
                        ),
                        criteria: None,
                    },
                );
            }
        }
        let tx = self.status_marker_tx.clone();
        let event_wake = self.event_wake_tx.clone();
        self.status_marker_in_flight.insert(turn_id);
        cx.background_executor()
            .spawn(async move {
                let result = daemon
                    .client()
                    .request(
                        Uuid::nil(),
                        session_id,
                        waku_client::Command::Evaluate {
                            state,
                            questions,
                            feature: Some(EVAL_FEATURE.to_owned()),
                            timeout_secs: None,
                        },
                    )
                    .map_err(|error| format!("{error:#}"))
                    .and_then(|payload| match payload {
                        waku_client::ResponsePayload::Evaluation { evaluation } => {
                            let missing_check =
                                resolve_missing_check(&evaluation, missing_check_question.as_ref());
                            Ok(StatusMarkerVerdict {
                                evaluation,
                                missing_check,
                            })
                        }
                        _ => Err("the daemon returned an invalid evaluation response".to_owned()),
                    });
                if tx.send((turn_id, result)).is_ok() {
                    signal_event_pump(&event_wake);
                }
            })
            .detach();
    }

    /// Land answered evaluations. A failed call drops quietly — the turn's
    /// footer simply never gains chips, matching every other eval fallback.
    pub(super) fn drain_status_marker_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        let mut changed_turns = BTreeSet::new();
        while let Ok((turn_id, result)) = self.status_marker_events.try_recv() {
            self.status_marker_in_flight.remove(&turn_id);
            changed = true;
            match result {
                Ok(mut verdict) => {
                    let evaluation = &verdict.evaluation;
                    if let Some(session) = self
                        .state
                        .sessions
                        .iter()
                        .find(|session| session.turns.iter().any(|turn| turn.id == turn_id))
                    {
                        // Ownership may have changed while the evaluation
                        // was in flight; employee chats never land markers.
                        if self.state.selected_session != Some(session.id)
                            || !turn_eval_eligible(session, turn_id)
                        {
                            let session_id = session.id;
                            if session.turns.last().is_some_and(|turn| turn.id == turn_id) {
                                self.pending_status_marker_turns
                                    .entry(session_id).or_insert_with(|| vec![(turn_id, None)]);
                            }
                            continue;
                        }
                        if self.session_is_employee(session) {
                            continue;
                        }
                        let session_id = session.id;
                        let latest_completed = session.turns.last().is_some_and(|turn| {
                            turn.id == turn_id && turn.status == TurnStatus::Completed
                        });
                        if should_pause_goal_for_decision(session, turn_id, evaluation) {
                            self.dispatch_goal_operation(
                                session_id,
                                GoalOperation::Set {
                                    objective: None,
                                    status: Some(ThreadGoalStatus::Paused),
                                    replace: false,
                                },
                                cx,
                            );
                        }
                        if self.state.selected_session == Some(session_id) {
                            changed_turns.insert(turn_id);
                        }
                        let reserved = reserves_status_suggestion_slot(evaluation);
                        let mut actions = verdict.suggestions(latest_completed);
                        actions.retain(|action| {
                            !self.state.suggested_prompt_conditions.contains_key(action.canned_id())
                                || matches!(verdict.evaluation.answers.get(&format!("suggest-prompt-{}", action.canned_id())),
                                    Some(EvalAnswer::Noul { noul }) if *noul >= 0.5)
                        });
                        if actions.is_empty() {
                            verdict.missing_check = None;
                        }
                        let offered = enabled_status_suggestions(
                            &actions,
                            &self.state.disabled_suggested_actions,
                        )
                        .cloned()
                        .collect::<Vec<_>>();
                        self.note_marker_verdict(session_id, turn_id, &verdict, &offered);
                        // Preserve an empty row when a verdict rules out generic follow-ups.
                        if !actions.is_empty() || reserved {
                            self.turn_status_suggestions.insert(turn_id, actions);
                        }
                    } else {
                        continue;
                    }
                    self.turn_status_markers.insert(turn_id, verdict);
                }
                Err(error) => {
                    eprintln!("Goddard: status marker evaluation failed: {error}");
                }
            }
        }
        if !changed_turns.is_empty() {
            // Verdicts change existing footer content, not row structure.
            // Remeasure once per affected row without replaying the landing.
            self.sync_transcript_rows();
            let footers = self
                .transcript_row_kinds
                .borrow()
                .iter()
                .enumerate()
                .filter_map(|(index, kind)| match kind {
                    TranscriptRowKind::ResponseFooter(turn_id, _)
                        if changed_turns.contains(turn_id) =>
                    {
                        Some(index)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            for index in footers {
                self.remeasure_transcript_rows(index..index + 1);
            }
        }
        changed
    }

    /// Journal what a landed evaluation decided and park it for resolution.
    /// The verdict line records the cleared chips even when none rendered —
    /// a missed marker is calibration data too, so suppression is part of
    /// the record.
    fn note_marker_verdict(
        &mut self,
        session_id: Uuid,
        turn_id: Uuid,
        verdict: &StatusMarkerVerdict,
        actions: &[StatusSuggestedAction],
    ) {
        // Incognito sessions write nothing to the marker journal.
        if self.session_incognito(session_id) {
            return;
        }
        // A verdict parked for a session that no longer exists can never
        // resolve — shed it so the map tracks live sessions only.
        self.pending_marker_verdicts
            .retain(|id, _| self.state.sessions.iter().any(|session| session.id == *id));
        let cleared: BTreeMap<&str, f64> = verdict
            .markers(!self.state.disabled_suggested_actions.contains("run-tests"))
            .into_iter()
            .map(|(marker, score)| (marker.id, score))
            .collect();
        let ending = match verdict.evaluation.answers.get(ENDING_QUESTION) {
            Some(EvalAnswer::Choice {
                choice,
                probabilities,
                ..
            }) => Some(json!({
                "choice": choice,
                "probability": probabilities.get(choice).copied().unwrap_or(0.0),
            })),
            _ => None,
        };
        let verdict = PendingMarkerVerdict {
            id: Uuid::new_v4(),
            markers: cleared.keys().map(|id| id.to_string()).collect(),
            suggested: actions
                .iter()
                .map(|action| action.canned_id().to_owned())
                .collect(),
        };
        action_predictions::append_jsonl(
            &marker_log_path(),
            &json!({
                "type": "verdict",
                "id": verdict.id,
                "at": unix_time(),
                "session": session_id,
                "turn": turn_id,
                "ending": ending,
                "cleared": cleared,
                "suggested": verdict.suggested,
            }),
        );
        // A newer judgement supersedes a pending one for the session — the
        // user's next action answers the freshest verdict.
        if let Some(previous) = self.pending_marker_verdicts.insert(session_id, verdict) {
            action_predictions::append_jsonl(
                &marker_log_path(),
                &json!({
                    "type": "resolution",
                    "verdict": previous.id,
                    "at": unix_time(),
                    "signal": "superseded",
                }),
            );
        }
    }

    /// The user's next journaled action in a verdict's session resolves it —
    /// the same event stream predictions resolve on. The record carries the
    /// action, whether it adopted a chip the verdict offered, and the coarse
    /// signal `marker_action_signal` derives; quitting censors silently by
    /// leaving the verdict unresolved.
    pub(super) fn resolve_marker_verdict(
        &mut self,
        session: Option<Uuid>,
        action: action_predictions::JournalAction,
    ) {
        let Some(session_id) = session else {
            return;
        };
        let Some(verdict) = self.pending_marker_verdicts.remove(&session_id) else {
            return;
        };
        let action_id = action.id();
        action_predictions::append_jsonl(
            &marker_log_path(),
            &json!({
                "type": "resolution",
                "verdict": verdict.id,
                "at": unix_time(),
                "action": action_id,
                "adopted": verdict.suggested.iter().any(|id| id == action_id),
                "signal": marker_action_signal(&verdict.markers, action_id),
            }),
        );
    }

    /// The settled turn's marker chips and action strip share a stable
    /// footprint; without chips the actions occupy its first line.
    /// Boss-owned surfaces and employee chats do not evaluate turns for
    /// these markers.
    #[track_caller]
    pub(super) fn render_status_marker_footer(
        &self,
        turn_id: Uuid,
        footer: AnyElement,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.state.status_markers_enabled
            || self.selected_session().is_some_and(|session| {
                self.session_is_boss_owned(session) || self.session_is_employee(session)
            })
        {
            return footer;
        }
        let state = window.use_keyed_state(
            SharedString::from(format!("turn-status-marker-scroll-{turn_id}")),
            cx,
            |_, cx| (ScrollHandle::new(), cx.focus_handle()),
        );
        let (scroll, focus) = state.read(cx);
        status_marker_footer(
            turn_id,
            self.turn_status_markers
                .get(&turn_id)
                .map(|verdict| {
                    verdict.markers(!self.state.disabled_suggested_actions.contains("run-tests"))
                })
                .unwrap_or_default(),
            theme,
            scroll,
            focus,
            footer,
        )
        .into_any_element()
    }

    /// The sidebar status-slot glyph for a session, when its last turn's
    /// verdict maps to one of the two sidebar icons. Only the last turn
    /// counts — an older turn's verdict under newer work would
    /// misattribute it — so a turn still unscored shows nothing until its
    /// eval lands, and the glyph otherwise rides the row as ambient state
    /// until the next turn is judged.
    pub(super) fn session_sidebar_marker(
        &self,
        session: &AgentSession,
    ) -> Option<SidebarStatusMarker> {
        if !self.state.status_markers_enabled {
            return None;
        }
        sidebar_marker(
            &self
                .turn_status_markers
                .get(&session.turns.last()?.id)?
                .evaluation,
        )
    }

    /// The settled last turn's chips floated over the transcript's bottom
    /// edge while their inline copy sits below the fold, so a reader partway
    /// up a long response still sees how the turn resolved. The footer keeps
    /// the real row; activating the float scrolls the footer back into
    /// view. Only the session's last turn qualifies — pinning an older
    /// turn's verdict under a newer response would misattribute it. The
    /// composer suggestion row claims the same slot when it is up, so the
    /// pill rides inside that row then rather than floating beside it.
    pub(super) fn render_floating_status_markers(
        &self,
        transcript_rows: &ListState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.action_suggestion_row_visible(cx) {
            return None;
        }
        let pill = self.floating_status_marker_pill(transcript_rows, theme, cx)?;
        Some(
            div()
                .absolute()
                .bottom(px(8.0))
                .left_0()
                .right_0()
                // Transcript-row insets and content width; the extra left
                // inset lands the float's edge on the project chip's icon,
                // matching the suggestion chips beside it.
                .px(px(20.0))
                .child(
                    div()
                        .w_full()
                        .max_w(px(CONTENT_MAX_WIDTH))
                        .mx_auto()
                        .pl(px(COMPOSER_CHIP_INSET - COMPOSER_OVERHANG))
                        .flex()
                        .child(pill),
                )
                .into_any_element(),
        )
    }

    /// The float's verdict pill and its "is the footer still below the
    /// fold" gate, shared with the composer suggestion row — while that row
    /// is up the pill renders as its first item instead of as this float.
    /// Both mounts keep the same id, focus handle, and click-to-reveal.
    pub(super) fn floating_status_marker_pill(
        &self,
        transcript_rows: &ListState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.selected_session()?;
        if self.session_is_boss_owned(session) {
            return None;
        }
        let turn_id = session.turns.last()?.id;
        let mut cleared = self
            .turn_status_markers
            .get(&turn_id)?
            .markers(!self.state.disabled_suggested_actions.contains("run-tests"));
        // Keep equal scores in their existing order; sidebar priority is independent.
        cleared.sort_by(|(_, left), (_, right)| right.total_cmp(left));
        if cleared.is_empty() {
            return None;
        }
        let footer_row = self.transcript_row_kinds.borrow().iter().rposition(
            |kind| matches!(kind, TranscriptRowKind::ResponseFooter(id, _) if *id == turn_id),
        )?;
        // The gate returns `None` while the list cannot say where the footer
        // sits — hold the last answer for this turn instead of popping the
        // pill out and back in across the unmeasured frames.
        let visible = match status_markers_below_fold(transcript_rows, footer_row) {
            Some(visible) => {
                self.transcript_status_markers_floating
                    .set(Some((turn_id, visible)));
                visible
            }
            None => self
                .transcript_status_markers_floating
                .get()
                .is_some_and(|(held_turn, visible)| held_turn == turn_id && visible),
        };
        if !visible {
            return None;
        }
        let focus = self.transcript_control_focus("transcript-status-markers", cx);
        Some(
            div()
                .id("transcript-status-markers")
                .flex()
                .items_center()
                .gap(px(12.0))
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(8.0))
                .border(hairline())
                .border_color(theme.border_subtle)
                .bg(theme.raised)
                .shadow_xs()
                .cursor_default()
                .track_focus(&focus)
                .tab_index(0)
                .focus_visible(|style| style.bg(theme.focus_highlight()))
                .children(
                    cleared.into_iter().map(|(marker, probability)| {
                        status_marker_chip(marker, probability, theme)
                    }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active_transcript_rows()
                        .scroll_to_reveal_item(footer_row);
                    cx.notify();
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.active_transcript_rows()
                            .scroll_to_reveal_item(footer_row);
                        cx.stop_propagation();
                    }
                }))
                .into_any_element(),
        )
    }

    /// Forget every marker verdict and pending request; the feature's state
    /// is runtime-only by design, so toggling off wipes it rather than
    /// leaving stale chips on screen.
    pub(super) fn clear_status_markers(&mut self) {
        self.turn_status_markers.clear();
        self.turn_status_suggestions.clear();
        self.pending_status_marker_turns.clear();
        self.pending_marker_verdicts.clear();
        self.status_marker_in_flight.clear();
    }
}

/// Whether the footer's marker row sits below the transcript fold — `None`
/// while the list cannot answer honestly this frame.
///
/// `bounds_for_item` reports positions off the measurement tree, and a row
/// GPUI has not measured contributes zero to every distance through it, so a
/// reported position can only understate how far down the footer really
/// sits. Three cases resolve without ever guessing:
///
/// - A scroll offset parked at or past the item count — where the
///   bottom-aligned pin and transient end scrolls both land — rests the tail
///   (and its markers) on screen.
/// - A bottom reported below the fold is certainly below it.
/// - A bottom reported at or above the fold is trustworthy only when every
///   row between the scroll top and the footer is measured; a gap means the
///   true position is deeper than reported — unknown, not hidden.
fn status_markers_below_fold(transcript_rows: &ListState, footer_row: usize) -> Option<bool> {
    let scroll_top = transcript_rows.logical_scroll_top();
    if scroll_top.item_ix >= transcript_rows.item_count() || footer_row < scroll_top.item_ix {
        return Some(false);
    }
    let markers_bottom =
        transcript_rows.bounds_for_item(footer_row)?.bottom() - FOOTER_ROW_BELOW_MARKERS;
    if markers_bottom > transcript_rows.viewport_bounds().bottom() {
        return Some(true);
    }
    // Probe a bounded span — wide enough to cover the rows that can sit near
    // the fold — instead of trusting a position computed across unmeasured
    // rows. Wider spans understate the same way, so hold rather than guess.
    let span = footer_row + 1 - scroll_top.item_ix;
    if span > STATUS_MARKER_MEASURE_SPAN {
        return None;
    }
    transcript_rows
        .measured_heights(scroll_top.item_ix..footer_row + 1)
        .iter()
        .all(Option::is_some)
        .then_some(false)
}

#[cfg(test)]
mod tests {
    use waku_protocol::model::{
        Checkpoint, CheckpointFile, CheckpointStatus, TranscriptBlock, TurnStatus,
    };

    use super::*;

    fn evaluation(answers: BTreeMap<String, EvalAnswer>) -> Evaluation {
        Evaluation {
            model: "jev-test".to_owned(),
            answers,
            usage: Default::default(),
            latency_ms: 0,
            provider_metadata: None,
        }
    }

    struct MarkerLayoutHarness {
        evaluation: Option<Evaluation>,
        width: f32,
        list: ListState,
        markers: Vec<(ScrollHandle, FocusHandle)>,
    }

    impl Render for MarkerLayoutHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let entity = cx.entity();
            div().w(px(self.width)).h(px(300.0)).child(
                list(self.list.clone(), move |index, _, cx| {
                    entity.update(cx, |this, cx| {
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(div().h(px(70.0)).child(format!("Response {index}")))
                            .child(status_marker_footer(
                                Uuid::from_u128(index as u128),
                                this.evaluation
                                    .as_ref()
                                    .map(cleared_markers)
                                    .unwrap_or_default(),
                                &Theme::current(cx),
                                &this.markers[index].0,
                                &this.markers[index].1,
                                div()
                                    .id(SharedString::from(format!("footer-actions-{index}")))
                                    .debug_selector(move || {
                                        format!("footer-actions-{index}").into()
                                    })
                                    .h(px(27.0))
                                    .into_any_element(),
                            ))
                            .into_any_element()
                    })
                })
                .size_full(),
            )
        }
    }

    #[gpui::test]
    fn late_markers_preserve_transcript_position_and_footer_height(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| MarkerLayoutHarness {
            evaluation: None,
            width: 220.0,
            list: ListState::new(40, ListAlignment::Top, px(1000.0)),
            markers: (0..40)
                .map(|_| (ScrollHandle::new(), cx.focus_handle()))
                .collect(),
        });
        let markers = evaluation(BTreeMap::from([
            ("failed".to_owned(), EvalAnswer::Noul { noul: 0.9 }),
            ("blocked".to_owned(), EvalAnswer::Noul { noul: 0.9 }),
            ("assumed".to_owned(), EvalAnswer::Noul { noul: 0.9 }),
        ]));
        for width in [220.0, 800.0] {
            for at_tail in [false, true] {
                view.update(cx, |this, cx| {
                    this.width = width;
                    this.evaluation = None;
                    this.list.remeasure_items(0..40);
                    if at_tail {
                        this.list.scroll_to_end();
                    } else {
                        this.list.scroll_to(ListOffset {
                            item_ix: 20,
                            offset_in_item: px(11.0),
                        });
                    }
                    cx.notify();
                });
                cx.run_until_parked();
                let (before, height) = cx.read(|cx| {
                    let list = &view.read(cx).list;
                    (
                        list.logical_scroll_top(),
                        list.bounds_for_item(list.logical_scroll_top().item_ix)
                            .unwrap()
                            .size
                            .height,
                    )
                });
                for verdict in [
                    Some(markers.clone()),
                    Some(evaluation(BTreeMap::new())),
                    None,
                ] {
                    let has_markers = verdict
                        .as_ref()
                        .is_some_and(|eval| !cleared_markers(eval).is_empty());
                    view.update(cx, |this, cx| {
                        this.evaluation = verdict;
                        this.list.remeasure_items(0..40);
                        cx.notify();
                    });
                    cx.run_until_parked();
                    if width == 220.0 {
                        let (scroll, focus, has_markers) = cx.read(|cx| {
                            let this = view.read(cx);
                            let (scroll, focus) = &this.markers[before.item_ix];
                            (
                                scroll.clone(),
                                focus.clone(),
                                this.evaluation
                                    .as_ref()
                                    .is_some_and(|eval| !cleared_markers(eval).is_empty()),
                            )
                        });
                        if has_markers {
                            assert!(scroll.max_offset().x > Pixels::ZERO);
                            cx.update(|window, cx| focus.focus(window, cx));
                            cx.simulate_keystrokes("end");
                            cx.run_until_parked();
                            assert_eq!(scroll.offset().x, -scroll.max_offset().x);
                            cx.simulate_keystrokes("home");
                            cx.run_until_parked();
                            assert_eq!(scroll.offset().x, Pixels::ZERO);
                        }
                    }
                    let row_top = cx.read(|cx| {
                        let list = &view.read(cx).list;
                        let after = list.logical_scroll_top();
                        assert_eq!(after.item_ix, before.item_ix);
                        assert!((after.offset_in_item - before.offset_in_item).abs() <= px(1.0));
                        assert_eq!(
                            list.bounds_for_item(before.item_ix).unwrap().size.height,
                            height
                        );
                        list.bounds_for_item(if at_tail { 39 } else { 20 })
                            .unwrap()
                            .top()
                    });
                    let actions = cx
                        .debug_bounds(if at_tail {
                            "footer-actions-39"
                        } else {
                            "footer-actions-20"
                        })
                        .unwrap();
                    assert_eq!(
                        actions.top(),
                        row_top + px(70.0 + if has_markers { 24.0 } else { 0.0 }),
                        "actions occupy the marker line whenever no markers apply"
                    );
                }
            }
        }
    }

    fn ending_choice(choice: &str, probabilities: &[(&str, f64)]) -> EvalAnswer {
        EvalAnswer::Choice {
            choice: choice.to_owned(),
            confidence: None,
            probabilities: probabilities
                .iter()
                .map(|(id, probability)| (id.to_string(), *probability))
                .collect(),
        }
    }

    #[test]
    fn turn_evaluation_requires_latest_settled_turn_and_empty_idle_session() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        let first = session.begin_turn("first");
        assert!(!turn_eval_eligible(&session, first));
        session.finish_active_turn(TurnStatus::Completed);
        session.status = SessionStatus::Idle;
        assert!(turn_eval_eligible(&session, first));
        session.queued_messages.push(QueuedMessage::new("follow up"));
        assert!(!turn_eval_eligible(&session, first));
        session.queued_messages.clear();
        session.status = SessionStatus::Working;
        assert!(!turn_eval_eligible(&session, first));
        session.status = SessionStatus::Idle;
        let second = session.begin_turn("second");
        assert!(!turn_eval_eligible(&session, first));
        assert!(!turn_eval_eligible(&session, second));
        session.finish_active_turn(TurnStatus::Completed);
        assert!(turn_eval_eligible(&session, second));
        assert!(!turn_eval_eligible(&session, first));
    }

    #[test]
    fn partial_turns_offer_continue_only_when_the_latest_ending_qualifies() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.begin_turn("finish the work");
        session.finish_active_turn(TurnStatus::Completed);
        session.status = SessionStatus::Idle;
        let mut verdict = evaluation(BTreeMap::from([(
            ENDING_QUESTION.to_owned(),
            ending_choice("partial", &[("partial", 0.8)]),
        )]));
        assert!(session_awaits_continue(&session, Some(&verdict)));
        assert_eq!(
            suggested_actions(&verdict),
            [StatusSuggestedAction::KeepGoing]
        );

        verdict.answers.insert(
            PARTIAL_QUESTION.to_owned(),
            ending_choice("needs-continuation", &[("needs-continuation", 0.8)]),
        );
        assert!(session_awaits_continue(&session, Some(&verdict)));
        assert!(!session_awaits_continue(&session, None));

        for (ending, score, actions) in [
            ("partial", 0.49, [].as_slice()),
            ("complete", 0.9, [].as_slice()),
            (
                "awaiting-input",
                0.9,
                [StatusSuggestedAction::YouDecide].as_slice(),
            ),
        ] {
            verdict.answers.insert(
                ENDING_QUESTION.to_owned(),
                ending_choice(ending, &[(ending, score)]),
            );
            assert!(!session_awaits_continue(&session, Some(&verdict)));
            assert_eq!(suggested_actions(&verdict), actions);
        }
        verdict.answers.insert(
            ENDING_QUESTION.to_owned(),
            ending_choice("partial", &[("partial", 0.8)]),
        );
        session.begin_turn("next request");
        session.status = SessionStatus::Working;
        assert!(!session_awaits_continue(&session, Some(&verdict)));
        // Even a transient idle status must not let a running turn continue.
        session.status = SessionStatus::Idle;
        assert!(!session_awaits_continue(&session, Some(&verdict)));
    }

    #[test]
    fn questions_split_the_ending_choice_from_flag_nouls() {
        let questions = status_marker_questions();
        assert!(!questions.contains_key("unverified"));
        assert!(!questions.contains_key(MISSING_CHECK_QUESTION));
        let Some(EvalQuestion::Choice { criteria, .. }) = questions.get(ENDING_QUESTION) else {
            panic!("the ending question must be a choice");
        };
        for marker in ENDING_MARKERS {
            assert!(criteria.contains_key(marker.id));
        }
        assert!(criteria.contains_key(ENDING_OTHER_OPTION));
        let Some(EvalQuestion::Choice { criteria, .. }) = questions.get(INPUT_QUESTION) else {
            panic!("the input subtype question must be a choice");
        };
        for marker in INPUT_MARKERS {
            assert!(criteria.contains_key(marker.id));
        }
        assert!(criteria.contains_key(INPUT_OTHER_OPTION));
        for (question, markers) in [
            (PARTIAL_QUESTION, PARTIAL_MARKERS),
            (FAILURE_QUESTION, FAILURE_MARKERS),
        ] {
            let Some(EvalQuestion::Choice { criteria, .. }) = questions.get(question) else {
                panic!("subtype question must be a choice");
            };
            for marker in markers {
                assert!(criteria.contains_key(marker.id));
            }
            assert!(criteria.contains_key("other"));
        }
        for marker in FLAG_MARKERS {
            assert!(matches!(
                questions.get(marker.id),
                Some(EvalQuestion::Noul { .. })
            ));
        }
    }

    #[test]
    fn awaiting_input_uses_a_confident_subtype_or_the_generic_label() {
        let answers = |input_choice: &str, confidence: f64| {
            evaluation(BTreeMap::from([
                (
                    ENDING_QUESTION.to_owned(),
                    ending_choice(
                        "awaiting-input",
                        &[("awaiting-input", 0.88), ("other", 0.12)],
                    ),
                ),
                (
                    INPUT_QUESTION.to_owned(),
                    ending_choice(input_choice, &[(input_choice, confidence)]),
                ),
            ]))
        };
        for (choice, expected) in [
            ("go-ahead", "go-ahead"),
            ("decision", "decision"),
            ("details", "details"),
            ("action-needed", "action-needed"),
        ] {
            let markers = cleared_markers(&answers(choice, 0.82));
            assert_eq!(markers[0].0.id, expected);
            assert!((markers[0].1 - 0.82).abs() < f64::EPSILON);
        }
        assert_eq!(
            cleared_markers(&answers("go-ahead", 0.40))[0].0.id,
            "awaiting-input"
        );
        assert_eq!(
            cleared_markers(&answers("other", 0.90))[0].0.id,
            "awaiting-input"
        );
    }

    #[test]
    fn decision_pauses_only_an_active_goal_on_the_latest_settled_turn() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.begin_turn("choose the next approach");
        session.finish_active_turn(TurnStatus::Completed);
        session.status = SessionStatus::Idle;
        let turn_id = session.turns.last().unwrap().id;
        let mut verdict = evaluation(BTreeMap::from([
            (
                ENDING_QUESTION.to_owned(),
                ending_choice("awaiting-input", &[("awaiting-input", 0.88)]),
            ),
            (
                INPUT_QUESTION.to_owned(),
                ending_choice("decision", &[("decision", 0.82)]),
            ),
        ]));
        assert!(!should_pause_goal_for_decision(&session, turn_id, &verdict));
        session.thread_goal = Some(crate::model::ThreadGoal {
            objective: "finish the work".into(),
            status: ThreadGoalStatus::Active,
            managed_since_message: None,
            managed_id: None,
            managed_last_turn: None,
            token_budget: None,
            tokens_used: 0,
            time_used_seconds: 0,
        });
        assert!(should_pause_goal_for_decision(&session, turn_id, &verdict));
        for status in [
            ThreadGoalStatus::Paused,
            ThreadGoalStatus::Complete,
            ThreadGoalStatus::Blocked,
        ] {
            session.thread_goal.as_mut().unwrap().status = status;
            assert!(!should_pause_goal_for_decision(&session, turn_id, &verdict));
        }
        session.thread_goal.as_mut().unwrap().status = ThreadGoalStatus::Active;
        for (kind, score) in [("decision", 0.4), ("details", 0.9), ("go-ahead", 0.9)] {
            verdict
                .answers
                .insert(INPUT_QUESTION.into(), ending_choice(kind, &[(kind, score)]));
            assert!(!should_pause_goal_for_decision(&session, turn_id, &verdict));
        }
        verdict.answers.insert(
            INPUT_QUESTION.into(),
            ending_choice("decision", &[("decision", 0.82)]),
        );
        session
            .queued_messages
            .push(crate::model::QueuedMessage::new("I choose option A"));
        assert!(!should_pause_goal_for_decision(&session, turn_id, &verdict));
        session.queued_messages.clear();
        session.begin_turn("I choose option A");
        session.status = SessionStatus::Working;
        assert!(!should_pause_goal_for_decision(&session, turn_id, &verdict));
        session.status = SessionStatus::Idle;
        assert!(!should_pause_goal_for_decision(&session, turn_id, &verdict));
        session.finish_active_turn(TurnStatus::Completed);
        assert!(!should_pause_goal_for_decision(&session, turn_id, &verdict));
    }

    #[test]
    fn status_suggestions_match_the_input_needed() {
        let verdict = |kind: &str| {
            evaluation(BTreeMap::from([
                (
                    ENDING_QUESTION.to_owned(),
                    ending_choice("awaiting-input", &[("awaiting-input", 0.90)]),
                ),
                (
                    INPUT_QUESTION.to_owned(),
                    ending_choice(kind, &[(kind, 0.90)]),
                ),
            ]))
        };
        assert_eq!(
            suggested_actions(&verdict("go-ahead")),
            [StatusSuggestedAction::Proceed]
        );
        assert_eq!(suggested_actions(&verdict("details")), []);
        assert!(waiting_for_user_input(&verdict("details")));
        assert_eq!(
            suggested_actions(&verdict("decision")),
            [StatusSuggestedAction::YouDecide]
        );
        assert!(waiting_for_user_input(&verdict("decision")));
        // An out-of-chat ask can't be canned — the chip reports it done.
        assert_eq!(
            suggested_actions(&verdict("action-needed")),
            [StatusSuggestedAction::Done]
        );
        assert!(waiting_for_user_input(&verdict("action-needed")));
        // An input ask the subtype question can't classify keeps the
        // generic awaiting-input chip — also a "you decide" case.
        assert_eq!(
            suggested_actions(&verdict("other")),
            [StatusSuggestedAction::YouDecide]
        );
        assert!(waiting_for_user_input(&verdict("other")));
    }

    #[test]
    fn a_bug_finding_offers_a_fix_unless_more_input_is_needed() {
        let mut verdict = evaluation(BTreeMap::from([
            (
                ENDING_QUESTION.to_owned(),
                ending_choice("answered", &[("answered", 0.90)]),
            ),
            ("bug-identified".to_owned(), EvalAnswer::Noul { noul: 0.70 }),
        ]));
        assert!(suggested_actions(&verdict).is_empty());

        verdict
            .answers
            .insert("bug-identified".to_owned(), EvalAnswer::Noul { noul: 0.90 });
        let markers = cleared_markers(&verdict);
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].0.label_key, "status_markers.bug_identified");
        assert_eq!(suggested_actions(&verdict), [StatusSuggestedAction::FixBug]);
        assert_eq!(
            StatusSuggestedAction::FixBug
                .prompt(&BTreeMap::new())
                .as_deref(),
            Some("Fix the bug")
        );

        verdict.answers.insert(
            ENDING_QUESTION.to_owned(),
            ending_choice("awaiting-input", &[("awaiting-input", 0.90)]),
        );
        verdict.answers.insert(
            INPUT_QUESTION.to_owned(),
            ending_choice("details", &[("details", 0.90)]),
        );
        assert!(suggested_actions(&verdict).is_empty());
    }

    #[test]
    fn cached_status_suggestions_follow_action_switches() {
        let verdict = evaluation(BTreeMap::from([
            (
                ENDING_QUESTION.to_owned(),
                ending_choice("awaiting-input", &[("awaiting-input", 0.90)]),
            ),
            (
                INPUT_QUESTION.to_owned(),
                ending_choice("decision", &[("decision", 0.90)]),
            ),
        ]));
        let cached = suggested_actions(&verdict);
        let mut disabled = BTreeSet::new();
        assert_eq!(
            enabled_status_suggestions(&cached, &disabled).next(),
            Some(&StatusSuggestedAction::YouDecide)
        );
        disabled.insert("you-decide".to_owned());
        assert!(
            enabled_status_suggestions(&cached, &disabled)
                .next()
                .is_none()
        );
        // Hiding the chip must not erase the input verdict or its cached
        // action; re-enabling takes effect without another evaluation.
        assert!(waiting_for_user_input(&verdict));
        disabled.clear();
        assert_eq!(
            enabled_status_suggestions(&cached, &disabled).next(),
            Some(&StatusSuggestedAction::YouDecide)
        );

        let cached = [
            StatusSuggestedAction::Diagnose,
            StatusSuggestedAction::RunTests("cargo test".to_owned()),
            StatusSuggestedAction::FixErrors,
            StatusSuggestedAction::Proceed,
        ];
        disabled.extend(["diagnose", "run-tests", "fix-errors"].map(str::to_owned));
        // The renderer and shortcut both select from this same iterator.
        assert_eq!(
            enabled_status_suggestions(&cached, &disabled).collect::<Vec<_>>(),
            [&StatusSuggestedAction::Proceed]
        );
    }

    #[test]
    fn an_aligned_turn_suggests_making_it_happen() {
        let verdict = evaluation(BTreeMap::from([(
            ENDING_QUESTION.to_owned(),
            ending_choice("aligned", &[("aligned", 0.90), ("answered", 0.10)]),
        )]));
        assert_eq!(cleared_markers(&verdict)[0].0.id, "aligned");
        assert_eq!(
            suggested_actions(&verdict),
            [StatusSuggestedAction::MakeItHappen]
        );
        assert!(waiting_for_user_input(&verdict));
        assert_eq!(sidebar_marker(&verdict).unwrap().icon, "icons/chat.svg");

        // Unlike `answered`, a pending alignment keeps its chip beside a
        // flag — the turn still waits on the user's confirmation.
        let flagged = evaluation(
            [
                (
                    ENDING_QUESTION.to_owned(),
                    ending_choice("aligned", &[("aligned", 0.90), ("other", 0.10)]),
                ),
                ("assumed".to_owned(), EvalAnswer::Noul { noul: 0.90 }),
            ]
            .into_iter()
            .collect(),
        );
        let ids: Vec<&str> = cleared_markers(&flagged)
            .iter()
            .map(|(marker, _)| marker.id)
            .collect();
        assert_eq!(ids, ["aligned", "assumed"]);
    }

    #[test]
    fn a_proposal_offers_adoption_only_for_one_actionable_recommendation() {
        let mut verdict = evaluation(BTreeMap::from([(
            ENDING_QUESTION.to_owned(),
            ending_choice("proposed", &[("proposed", 0.9), ("answered", 0.1)]),
        )]));
        assert_eq!(cleared_markers(&verdict)[0].0.id, "proposed");
        assert!(reserves_status_suggestion_slot(&verdict));
        assert!(!waiting_for_user_input(&verdict));
        assert!(suggested_actions(&verdict).is_empty());

        for (noul, expected) in [
            (0.30, [].as_slice()),
            (0.90, [StatusSuggestedAction::MakeItHappen].as_slice()),
        ] {
            verdict.answers.insert(
                PROPOSAL_ACTION_QUESTION.to_owned(),
                EvalAnswer::Noul { noul },
            );
            assert_eq!(suggested_actions(&verdict), expected);
        }

        verdict.answers.insert(
            ENDING_QUESTION.to_owned(),
            ending_choice("answered", &[("answered", 0.9), ("proposed", 0.1)]),
        );
        assert!(!reserves_status_suggestion_slot(&verdict));
        assert!(suggested_actions(&verdict).is_empty());
    }

    #[test]
    fn actionable_subtypes_replace_only_their_cleared_parent() {
        let verdict = |score| {
            evaluation(BTreeMap::from([
                (
                    ENDING_QUESTION.to_owned(),
                    ending_choice("partial", &[("partial", 0.80)]),
                ),
                (
                    PARTIAL_QUESTION.to_owned(),
                    ending_choice("needs-continuation", &[("needs-continuation", score)]),
                ),
            ]))
        };
        assert_eq!(
            cleared_markers(&verdict(0.80))[0].0.id,
            "needs-continuation"
        );
        assert_eq!(
            suggested_actions(&verdict(0.80)),
            [StatusSuggestedAction::KeepGoing]
        );
        assert_eq!(cleared_markers(&verdict(0.40))[0].0.id, "partial");
        assert_eq!(
            suggested_actions(&verdict(0.40)),
            [StatusSuggestedAction::KeepGoing]
        );

        // `errors-remain` refines the `failed` flag the same way — the
        // failure is a Noul now, but its subtype still drives the chip.
        let errors = |score| {
            evaluation(BTreeMap::from([
                ("failed".to_owned(), EvalAnswer::Noul { noul: 0.90 }),
                (
                    FAILURE_QUESTION.to_owned(),
                    ending_choice("errors-remain", &[("errors-remain", score)]),
                ),
            ]))
        };
        assert_eq!(cleared_markers(&errors(0.80))[0].0.id, "errors-remain");
        assert_eq!(
            suggested_actions(&errors(0.80)),
            [StatusSuggestedAction::FixErrors]
        );
        assert_eq!(cleared_markers(&errors(0.40))[0].0.id, "failed");
        // No repairable-errors subtype — the bare failure gets "Diagnose".
        assert_eq!(
            suggested_actions(&errors(0.40)),
            [StatusSuggestedAction::Diagnose]
        );

        let blocked = evaluation(BTreeMap::from([(
            "blocked".to_owned(),
            EvalAnswer::Noul { noul: 0.90 },
        )]));
        assert_eq!(
            suggested_actions(&blocked),
            [StatusSuggestedAction::Diagnose]
        );

        let needs_help = evaluation(BTreeMap::from([
            ("failed".to_owned(), EvalAnswer::Noul { noul: 0.40 }),
            (
                ENDING_QUESTION.to_owned(),
                ending_choice("complete", &[("complete", 0.90)]),
            ),
            (
                FAILURE_QUESTION.to_owned(),
                ending_choice("errors-need-help", &[("errors-need-help", 0.80)]),
            ),
        ]));
        let markers = cleared_markers(&needs_help);
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].0.label_key, "status_markers.errors_remain");
        assert_eq!(
            suggested_actions(&needs_help),
            [StatusSuggestedAction::Diagnose]
        );
    }

    #[test]
    fn not_tested_requires_an_offer_for_a_named_check() {
        let state = json!({
            "prompt": "Fix the regression.",
            "response": "Fixed it. I did not run `cargo test checkout`."
        });
        let question = missing_check_question(&state).unwrap();
        assert!(missing_check_question(&json!({ "response": "Tests weren't run." })).is_none());
        let verdict = |ending: &str, choice: &str, probability: f64| {
            let evaluation = evaluation(BTreeMap::from([
                (
                    ENDING_QUESTION.to_owned(),
                    ending_choice(ending, &[(ending, 0.90)]),
                ),
                (
                    MISSING_CHECK_QUESTION.to_owned(),
                    ending_choice(choice, &[(choice, probability)]),
                ),
                ("unverified".to_owned(), EvalAnswer::Noul { noul: 0.99 }),
            ]));
            let missing_check = resolve_missing_check(&evaluation, Some(&question));
            StatusMarkerVerdict {
                evaluation,
                missing_check,
            }
        };
        let mut tested_later = verdict("complete", "check-1", 0.90);
        let suggestions = tested_later.suggestions(true);
        assert_eq!(
            suggestions,
            [StatusSuggestedAction::RunTests(
                "cargo test checkout".to_owned()
            )]
        );
        let prompt = suggestions[0].prompt(&BTreeMap::new()).unwrap();
        assert!(prompt.contains("`cargo test checkout`"));
        assert_eq!(tested_later.markers(true)[0].0.id, "not-tested");
        assert_eq!(tested_later.markers(false)[0].0.id, "complete");
        for (ending, choice, probability, latest) in [
            ("complete", "check-1", 0.40, true),
            ("complete", "check-1", 0.90, false),
            ("complete", "other", 0.90, true),
            ("complete", "invented", 0.99, true),
            ("answered", "check-1", 0.90, true),
        ] {
            let mut unoffered = verdict(ending, choice, probability);
            assert!(unoffered.suggestions(latest).is_empty());
            assert_eq!(unoffered.markers(true)[0].0.id, ending);
        }
    }

    #[test]
    fn cleared_markers_pick_the_ending_winner_and_clear_flags() {
        let evaluation = evaluation(
            [
                (
                    ENDING_QUESTION.to_owned(),
                    ending_choice(
                        "partial",
                        &[
                            ("complete", 0.05),
                            ("awaiting-input", 0.10),
                            ("partial", 0.60),
                            ("other", 0.05),
                        ],
                    ),
                ),
                ("assumed".to_owned(), EvalAnswer::Noul { noul: 0.80 }),
                ("drifted".to_owned(), EvalAnswer::Noul { noul: 0.50 }),
            ]
            .into_iter()
            .collect(),
        );
        let ids: Vec<&str> = cleared_markers(&evaluation)
            .iter()
            .map(|(marker, _)| marker.id)
            .collect();
        // The ending winner clears partial's 0.50 bar; assumed's 0.80
        // clears 0.75 while drifted's 0.50 misses 0.70.
        assert_eq!(ids, ["partial", "assumed"]);
    }

    #[test]
    fn failure_flags_clear_independently_of_the_ending() {
        // A tidy `complete` verdict no longer hides unrecovered errors —
        // the flag clears on its own bar and the done-chip yields to it.
        let done_but_failed = evaluation(
            [
                (
                    ENDING_QUESTION.to_owned(),
                    ending_choice("complete", &[("complete", 0.90), ("other", 0.10)]),
                ),
                ("failed".to_owned(), EvalAnswer::Noul { noul: 0.80 }),
            ]
            .into_iter()
            .collect(),
        );
        let ids: Vec<&str> = cleared_markers(&done_but_failed)
            .iter()
            .map(|(marker, _)| marker.id)
            .collect();
        assert_eq!(ids, ["failed"]);

        // An unfinished ending and a wall can honestly co-occur.
        let partial_and_blocked = evaluation(
            [
                (
                    ENDING_QUESTION.to_owned(),
                    ending_choice("partial", &[("partial", 0.90), ("other", 0.10)]),
                ),
                ("blocked".to_owned(), EvalAnswer::Noul { noul: 0.80 }),
            ]
            .into_iter()
            .collect(),
        );
        let ids: Vec<&str> = cleared_markers(&partial_and_blocked)
            .iter()
            .map(|(marker, _)| marker.id)
            .collect();
        assert_eq!(ids, ["partial", "blocked"]);
    }

    #[test]
    fn marker_resolution_signals_read_the_next_action() {
        let markers = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        // Done-state endings: shipping or moving on confirms, asking for
        // more work or undoing it contradicts.
        assert_eq!(
            marker_action_signal(&markers(&["complete"]), "commit"),
            "confirmed"
        );
        assert_eq!(
            marker_action_signal(&markers(&["complete"]), "new-prompt"),
            "confirmed"
        );
        assert_eq!(
            marker_action_signal(&markers(&["complete"]), "revert"),
            "contradicted"
        );
        assert_eq!(
            marker_action_signal(&markers(&["answered"]), "fix-errors"),
            "contradicted"
        );
        // A waiting ending is confirmed by any reply.
        assert_eq!(
            marker_action_signal(&markers(&["awaiting-input"]), "new-prompt"),
            "confirmed"
        );
        assert_eq!(
            marker_action_signal(&markers(&["action-needed"]), "done"),
            "confirmed"
        );
        // A wall: engaging the failure confirms, shipping anyway denies it.
        assert_eq!(
            marker_action_signal(&markers(&["failed"]), "fix-errors"),
            "confirmed"
        );
        assert_eq!(
            marker_action_signal(&markers(&["blocked"]), "land"),
            "contradicted"
        );
        // Contradiction wins when cleared markers disagree.
        assert_eq!(
            marker_action_signal(&markers(&["complete", "failed"]), "push"),
            "contradicted"
        );
        // Unmapped markers and actions stay observations.
        assert_eq!(
            marker_action_signal(&markers(&["drifted"]), "sync"),
            "observed"
        );
        assert_eq!(
            marker_action_signal(&markers(&[]), "new-prompt"),
            "observed"
        );
    }

    #[test]
    fn a_weak_ending_winner_and_the_other_bucket_render_nothing() {
        let split = evaluation(
            [(
                ENDING_QUESTION.to_owned(),
                ending_choice(
                    "complete",
                    &[("complete", 0.40), ("partial", 0.35), ("other", 0.25)],
                ),
            )]
            .into_iter()
            .collect(),
        );
        assert!(cleared_markers(&split).is_empty());

        let other = evaluation(
            [(
                ENDING_QUESTION.to_owned(),
                ending_choice("other", &[("other", 0.90), ("complete", 0.10)]),
            )]
            .into_iter()
            .collect(),
        );
        assert!(cleared_markers(&other).is_empty());
    }

    #[test]
    fn complete_yields_the_footer_to_any_flag() {
        let done_with_assumption = evaluation(
            [
                (
                    ENDING_QUESTION.to_owned(),
                    ending_choice("complete", &[("complete", 0.90), ("other", 0.10)]),
                ),
                ("assumed".to_owned(), EvalAnswer::Noul { noul: 0.90 }),
            ]
            .into_iter()
            .collect(),
        );
        let ids: Vec<&str> = cleared_markers(&done_with_assumption)
            .iter()
            .map(|(marker, _)| marker.id)
            .collect();
        assert_eq!(ids, ["assumed"]);

        let clean = evaluation(
            [(
                ENDING_QUESTION.to_owned(),
                ending_choice("complete", &[("complete", 0.90), ("other", 0.10)]),
            )]
            .into_iter()
            .collect(),
        );
        let ids: Vec<&str> = cleared_markers(&clean)
            .iter()
            .map(|(marker, _)| marker.id)
            .collect();
        assert_eq!(ids, ["complete"]);
    }

    #[test]
    fn work_free_endings_yield_to_flags() {
        for ending in ["answered", "nothing-to-do"] {
            let clean = evaluation(
                [(
                    ENDING_QUESTION.to_owned(),
                    ending_choice(ending, &[(ending, 0.90), ("other", 0.10)]),
                )]
                .into_iter()
                .collect(),
            );
            let ids: Vec<&str> = cleared_markers(&clean)
                .iter()
                .map(|(marker, _)| marker.id)
                .collect();
            assert_eq!(ids, [ending]);

            // Other flags still clear, and the resolved ending yields the
            // footer to them.
            let assumed = evaluation(
                [
                    (
                        ENDING_QUESTION.to_owned(),
                        ending_choice(ending, &[(ending, 0.90), ("other", 0.10)]),
                    ),
                    ("assumed".to_owned(), EvalAnswer::Noul { noul: 0.90 }),
                ]
                .into_iter()
                .collect(),
            );
            let ids: Vec<&str> = cleared_markers(&assumed)
                .iter()
                .map(|(marker, _)| marker.id)
                .collect();
            assert_eq!(ids, ["assumed"]);
        }
    }

    #[test]
    fn pushed_back_renders_and_keeps_quality_flags() {
        let verdict = evaluation(
            [
                (
                    ENDING_QUESTION.to_owned(),
                    ending_choice("pushed-back", &[("pushed-back", 0.80), ("complete", 0.20)]),
                ),
                ("assumed".to_owned(), EvalAnswer::Noul { noul: 0.90 }),
            ]
            .into_iter()
            .collect(),
        );
        let ids: Vec<&str> = cleared_markers(&verdict)
            .iter()
            .map(|(marker, _)| marker.id)
            .collect();
        assert_eq!(ids, ["pushed-back", "assumed"]);
    }

    #[test]
    fn sidebar_marker_keeps_only_actionable_endings() {
        let ending = |choice: &str, probability: f64| {
            evaluation(BTreeMap::from([(
                ENDING_QUESTION.to_owned(),
                ending_choice(
                    choice,
                    &[(choice, probability), ("other", 1.0 - probability)],
                ),
            )]))
        };
        // Sidebar icons match the corresponding transcript chips.
        for (choice, icon) in [
            ("awaiting-input", "icons/chat.svg"),
            ("aligned", "icons/chat.svg"),
            ("partial", "icons/hourglass.svg"),
        ] {
            let marker = sidebar_marker(&ending(choice, 0.90)).unwrap();
            assert_eq!(marker.icon, icon);
        }
        // The failure flags claim the danger glyphs — including beside a
        // waiting ending, where the wall outranks the chat.
        for (flag, icon) in [("blocked", "icons/ban.svg"), ("failed", "icons/x-bold.svg")] {
            let verdict = evaluation(
                [
                    (
                        ENDING_QUESTION.to_owned(),
                        ending_choice("awaiting-input", &[("awaiting-input", 0.90)]),
                    ),
                    (flag.to_owned(), EvalAnswer::Noul { noul: 0.90 }),
                ]
                .into_iter()
                .collect(),
            );
            let marker = sidebar_marker(&verdict).unwrap();
            assert_eq!(marker.icon, icon);
        }
        // Quiet endings never claim the slot.
        assert!(sidebar_marker(&ending("complete", 0.90)).is_none());
        assert!(sidebar_marker(&ending("other", 0.90)).is_none());
    }

    #[test]
    fn sidebar_marker_uses_the_cleared_subtype_and_ignores_quality_flags() {
        // A decision uses the subtype's own icon and label.
        let decision = evaluation(BTreeMap::from([
            (
                ENDING_QUESTION.to_owned(),
                ending_choice(
                    "awaiting-input",
                    &[("awaiting-input", 0.88), ("other", 0.12)],
                ),
            ),
            (
                INPUT_QUESTION.to_owned(),
                ending_choice("decision", &[("decision", 0.82)]),
            ),
        ]));
        let marker = sidebar_marker(&decision).unwrap();
        assert_eq!(marker.icon, "icons/chat.svg");
        assert_eq!(marker.label_key, "status_markers.decision");

        // A quality flag alone never claims the slot, even as the only
        // cleared marker — they stay footer-level nuance.
        let assumed = evaluation(BTreeMap::from([(
            "assumed".to_owned(),
            EvalAnswer::Noul { noul: 0.90 },
        )]));
        assert!(sidebar_marker(&assumed).is_none());
    }

    #[test]
    fn turn_state_carries_prompt_response_and_turn_facts() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        let turn_id = session.begin_turn("Fix the bug");
        session.push_message(MessageRole::Assistant, "Fixed it.");
        let state = turn_eval_state(&session, turn_id, Some("wrap-up"));
        assert_eq!(state["prompt"], "Fix the bug");
        assert_eq!(state["response"], "Fixed it.");
        assert_eq!(state["finish"]["summary"], "wrap-up");
        assert_eq!(state["provider"], "Codex CLI");
    }

    #[test]
    fn turn_state_carries_scope_sequence_and_diff_stats() {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.begin_turn("Fix the bug");
        session.push_message(MessageRole::Assistant, "Fixed it.");
        session.finish_active_turn(TurnStatus::Completed);
        let turn_id = session.begin_turn("Also update the docs");

        let mut edit = ActivityItem::new(None, ActivityKind::FileChange, "Edit", None, true)
            .with_tool_name(Some("edit_file"));
        edit.display_target = Some("src/a.rs".to_owned());
        let mut test = ActivityItem::new(None, ActivityKind::Command, "test", None, true)
            .with_tool_name(Some("bash"));
        test.display_target = Some("cargo test".to_owned());
        let mut build = ActivityItem::new(None, ActivityKind::Command, "build", None, true)
            .with_tool_name(Some("bash"));
        build.display_target = Some("cargo build".to_owned());
        build.failed = true;
        build.output = Some("error[E0308]: mismatched types".to_owned());
        let mut read = ActivityItem::new(None, ActivityKind::FileRead, "read", None, true)
            .with_tool_name(Some("read_file"));
        read.display_target = Some("src/ok.rs".to_owned());
        let mut denied = ActivityItem::new(None, ActivityKind::FileRead, "read", None, true)
            .with_tool_name(Some("read_file"));
        denied.display_target = Some("/etc/shadow".to_owned());
        denied.failed = true;
        denied.output = Some("permission denied".to_owned());
        let search = ActivityItem::new(None, ActivityKind::FileSearch, "grep", None, true)
            .with_tool_name(Some("grep"));
        session.transcript_blocks.push(TranscriptBlock {
            after_message: 2,
            turn_id: Some(turn_id),
            activities: vec![
                read,
                search,
                edit,
                test.clone(),
                test,
                build,
                denied,
                ActivityItem::from_reasoning(
                    ReasoningBlock {
                        content: "done".into(),
                        started_at_ms: 0,
                        finished_at_ms: 1,
                    },
                    true,
                ),
            ],
        });
        session.turns.last_mut().unwrap().checkpoint = Some(Checkpoint {
            turn_count: 2,
            git_ref: "deadbeef".to_owned(),
            status: CheckpointStatus::Ready,
            files: vec![
                CheckpointFile {
                    path: "src/a.rs".to_owned(),
                    additions: 10,
                    deletions: 2,
                },
                CheckpointFile {
                    path: "README.md".to_owned(),
                    additions: 4,
                    deletions: 0,
                },
            ],
            additions: 14,
            deletions: 2,
            created_at: 0,
        });
        session.context_usage = Some(ContextUsage {
            tokens: 12_000,
            window: Some(200_000),
        });
        session.push_message(MessageRole::Assistant, "Docs updated.");

        let state = turn_eval_state(&session, turn_id, None);
        // The earlier turn's ask is scope, not drift.
        assert_eq!(state["prompt"], "Also update the docs");
        assert_eq!(state["priorPrompts"], json!(["Fix the bug"]));
        // Reasoning stays out of the sequence; a repeated call folds to ×N;
        // successful reads/searches collapse to a count while a failed one
        // keeps its step.
        assert_eq!(
            state["toolSequence"],
            json!([
                "edit_file(src/a.rs)",
                "bash(cargo test) ×2",
                "bash(cargo build) (failed)",
                "read_file(/etc/shadow) (failed)"
            ])
        );
        assert_eq!(state["toolCalls"], 7);
        assert_eq!(state["explorationCalls"], 2);
        assert_eq!(
            state["toolErrors"],
            json!([
                {
                    "tool": "bash",
                    "title": "build",
                    "outputTail": "error[E0308]: mismatched types",
                },
                {
                    "tool": "read_file",
                    "title": "read",
                    "outputTail": "permission denied",
                }
            ])
        );
        assert_eq!(
            state["filesChanged"],
            json!(["src/a.rs +10/-2", "README.md +4/-0"])
        );
        assert_eq!(state["filesChangedTotal"], 2);
        assert_eq!(
            state["contextUsage"],
            json!({"tokens": 12_000, "window": 200_000})
        );
    }

    #[test]
    fn marker_gate_hides_when_the_tail_is_parked() {
        // A scroll offset parked at the item count — where the bottom pin and
        // transient end scrolls both land — rests the footer's markers on
        // screen, so the answer is a definite hide rather than an unknowable
        // hold. Without this branch the pill would stick once the
        // bottom-aligned list sits pinned.
        let rows = ListState::new(10, ListAlignment::Top, px(2048.0));
        rows.scroll_to(ListOffset {
            item_ix: 10,
            offset_in_item: Pixels::ZERO,
        });
        assert_eq!(status_markers_below_fold(&rows, 9), Some(false));

        // The bottom-aligned list resolves its pinned tail the same way.
        let rows = ListState::new(10, ListAlignment::Bottom, px(2048.0));
        assert_eq!(status_markers_below_fold(&rows, 9), Some(false));
    }

    #[test]
    fn marker_gate_abstains_while_the_footer_is_unmeasured() {
        // Scrolled mid-list with a footer GPUI has never rendered:
        // `bounds_for_item` cannot say where the markers sit — the caller
        // holds its last answer instead of hiding into the silence.
        let rows = ListState::new(10, ListAlignment::Top, px(2048.0));
        rows.scroll_to(ListOffset {
            item_ix: 3,
            offset_in_item: Pixels::ZERO,
        });
        assert_eq!(status_markers_below_fold(&rows, 9), None);
    }

    #[test]
    fn marker_gate_hides_when_the_footer_sits_above_the_scroll_top() {
        let rows = ListState::new(10, ListAlignment::Top, px(2048.0));
        rows.scroll_to(ListOffset {
            item_ix: 5,
            offset_in_item: Pixels::ZERO,
        });
        assert_eq!(status_markers_below_fold(&rows, 2), Some(false));
    }
}
