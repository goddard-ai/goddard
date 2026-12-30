//! Next-action predictions: while the experiment is on, each naturally
//! settled turn gets one evaluation call that classifies the task and picks
//! the user's likely next move from a fixed candidate set. Confident picks
//! appear as suggestions; individually opted-in picks may run automatically
//! above their configured threshold. Every verdict lands in
//! `~/.goddard/action-predictions.jsonl` for calibration.
//!
//! The action journal (`~/.goddard/actions.jsonl`) is the raw material: a
//! closed vocabulary of consequential moves — prompt sends, Git operations,
//! session lifecycle, terminal runs — recorded at their dispatch sites.
//! Navigation, mid-turn controls, and consent stay out of it; a journal
//! entry is an action id plus a session, never content, and the file never
//! leaves the machine. The pending window ends at the session's next
//! prompt: intervening actions only resolve the prediction they fulfill.

use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;
use waku_client::git::PullStrategy;
use waku_protocol::eval::{EvalAnswer, EvalQuestion, Evaluation};
use waku_protocol::model::{AgentSession, SessionWorkspace};
use waku_protocol::routing::SessionPhase;
use waku_protocol::workspace::{
    NotificationReason, NotificationSubjectType, NotificationThread, PullRequestSummary,
    WorkspaceOperation, WorkspaceResult,
};

use crate::ui::shortcut::ShortcutHint;

use super::status_markers::StatusSuggestedAction;
use super::*;

/// One consequential user action, recorded at its dispatch site. The
/// journal file speaks `id()` — the same vocabulary the `nextAction`
/// question's options use — so a prediction and the action that resolves
/// it compare as strings.
#[derive(Clone, Copy, Debug)]
pub(super) enum JournalAction {
    /// A composer submission went out — bespoke text or, when `canned`
    /// names one of the fixed follow-ups, the prompt a suggestion chip
    /// would send. A user typing "run the tests" by hand is the same
    /// outcome as the chip sending it.
    PromptSend {
        canned: Option<&'static str>,
    },
    GitCommit,
    GitPush,
    /// The Git panel's Sync — pull upstream into the checked-out branch.
    GitSync,
    /// The sync strip's fetch/push and the landed-notice's PushBase or
    /// SyncBase: moves the base branch, not the checkout.
    GitSyncBase,
    GitLand,
    GitRebase,
    /// A message rewind's workspace restore — "revert to here".
    GitRevert,
    /// A shell command finished in a user terminal, or an app-launched
    /// custom command ran.
    TerminalRun,
    SessionArchive,
    SessionUnarchive,
    SessionNew,
    WorktreeNew,
    ModelSwitch,
}

impl JournalAction {
    /// The candidate id this entry fulfills.
    pub(super) fn id(&self) -> &'static str {
        match self {
            Self::PromptSend { canned } => canned.unwrap_or("new-prompt"),
            Self::GitCommit => "commit",
            Self::GitPush => "push",
            Self::GitSync => "sync",
            Self::GitSyncBase => "sync-base",
            Self::GitLand => "land",
            Self::GitRebase => "rebase",
            Self::GitRevert => "revert",
            Self::TerminalRun => "terminal-command",
            Self::SessionArchive => "archive",
            Self::SessionUnarchive => "unarchive",
            Self::SessionNew => "new-task",
            Self::WorktreeNew => "new-worktree",
            Self::ModelSwitch => "switch-model",
        }
    }

    /// Prompt sends close the pending window whether or not they fulfill a
    /// prediction: "before the next prompt" ends here.
    fn ends_prediction_window(&self) -> bool {
        matches!(self, Self::PromptSend { .. })
    }
}

/// Stable ids and localized defaults for suggested prompts. The settings
/// page edits the payload while predictions keep these ids unchanged.
pub(super) const CANNED_PROMPTS: &[(&str, &str)] = &[
    ("do-that", "suggestions.do_that"),
    ("proceed", "suggestions.proceed"),
    ("make-it-happen", "suggestions.make_it_happen"),
    ("keep-going", "suggestions.keep_going"),
    ("done", "suggestions.done"),
    ("run-tests", "suggestions.run_tests"),
    ("fix-bug", "suggestions.fix_bug"),
    ("fix-errors", "suggestions.fix_errors"),
    ("commit-changes", "suggestions.commit_changes"),
    ("add-tests", "suggestions.add_tests"),
    ("review-changes", "suggestions.review_changes"),
    ("open-pr", "suggestions.open_pr"),
    ("you-decide", "suggestions.you_decide_prompt"),
    ("implement-plan", "suggestions.implement_plan_prompt"),
    ("approve-plan", "boss.plan_approve_prompt"),
    ("diagnose", "suggestions.diagnose_prompt"),
    ("whats-next", "suggestions.whats_next_prompt"),
    ("address-review", "suggestions.address_review_prompt"),
    ("fix-ci", "suggestions.fix_ci_prompt"),
];
pub(super) fn default_suggested_prompt(action: &str) -> Option<String> {
    let (_, key) = CANNED_PROMPTS.iter().find(|(id, _)| *id == action)?;
    Some(tr!(key))
}

pub(super) fn suggested_prompt(
    action: &str,
    overrides: &BTreeMap<String, String>,
) -> Option<String> {
    let default = default_suggested_prompt(action)?;
    let template = overrides
        .get(action)
        .filter(|value| valid_suggested_prompt(action, value))
        .cloned()
        .unwrap_or(default);
    Some(template)
}

/// Human-readable defaults for the evaluator, independent of the sent text.
pub(super) fn default_prompt_condition(action: &str) -> &'static str {
    match action {
        "do-that" => {
            "The assistant clearly recommends one specific, actionable next step that it can carry out, and the user can authorize it without resolving a choice or providing missing information. Do not suggest this for advice the assistant cannot perform or when there is no clear recommendation."
        }
        "proceed" => "The agent is waiting for permission to continue with an agreed approach.",
        "make-it-happen" => {
            "The agent agrees with or recommends one concrete approach it can carry out. The work is ready to start with the user's go-ahead."
        }
        "keep-going" => {
            "Requested work remains unfinished and the agent can make progress without more user input."
        }
        "done" => "The requested work is complete and the task can be closed.",
        "run-tests" => "Executable code changed and relevant tests have not been run.",
        "fix-bug" => "The turn identified a specific, unfixed bug the assistant can work on.",
        "fix-errors" => "An unresolved error prevents completion of the requested work.",
        "commit-changes" => "Changes are ready to be committed.",
        "add-tests" => "The changes need additional test coverage.",
        "review-changes" => "Completed changes would benefit from review.",
        "open-pr" => "The branch is ready to push and open a pull request.",
        "you-decide" => {
            "The agent asks for a decision it can reasonably make on the user's behalf."
        }
        "implement-plan" => "A plan is ready for implementation.",
        "approve-plan" => {
            "The plan is ready for finalization. This suggestion is controlled by the plan workflow, not Jev."
        }
        "diagnose" => "The agent is blocked and further diagnosis could identify a way forward.",
        "whats-next" => "The user would benefit from asking the agent what to do next.",
        "address-review" => "Review feedback is available and needs to be addressed.",
        "fix-ci" => "CI is failing and the agent should investigate and fix it.",
        _ => "Suggest when this action is appropriate for the current turn.",
    }
}

pub(super) fn include_employee_context(prompt: String, employee: Option<(&str, &str)>) -> String {
    let Some((name, job_title)) = employee else {
        return prompt;
    };
    format!("Employee: {name} ({job_title})\n\n{prompt}")
}

pub(super) fn visible_suggestion_label(label: &str) -> String {
    let display_label: String = label.replace('\n', " ").chars().take(96).collect();
    if label.chars().count() > 96 || label.contains('\n') {
        format!("{display_label}…")
    } else {
        display_label
    }
}

pub(super) fn valid_suggested_prompt(_action: &str, prompt: &str) -> bool {
    let trimmed = prompt.trim();
    !trimmed.is_empty() && trimmed.chars().count() <= 2_000
}

/// The canned id for a submitted prompt, when its text is one of the fixed
/// follow-ups — case- and whitespace-insensitive, so a hand-typed
/// equivalent counts as the same outcome.
pub(super) fn canned_prompt_id(
    prompt: &str,
    overrides: &BTreeMap<String, String>,
) -> Option<&'static str> {
    let normalized = prompt.trim();
    CANNED_PROMPTS
        .iter()
        .find(|(id, _)| {
            suggested_prompt(id, overrides)
                .is_some_and(|configured| configured.trim().eq_ignore_ascii_case(normalized))
        })
        .map(|(id, _)| *id)
}

/// Candidate ids a chip can execute itself. Everything else in the
/// vocabulary resolves predictions but never renders — `new-prompt` and
/// `other` are outcomes, session lifecycle picks are better left to the
/// sidebar, and `revert`/`terminal-command` stay manual in v1.
pub(super) const ACTIONABLE_SUGGESTIONS: &[&str] = &[
    "do-that",
    "run-tests",
    "fix-bug",
    "fix-errors",
    "commit-changes",
    "add-tests",
    "review-changes",
    "open-pr",
    "you-decide",
    "implement-plan",
    "diagnose",
    "whats-next",
    "address-review",
    "fix-ci",
    "commit",
    "push",
    "sync",
    "land",
];

/// The settings row's title for an actionable id — the same label the
/// chip would carry, so the list reads like the suggestions it gates.
/// `None` for ids outside the actionable vocabulary.
pub(super) fn suggested_action_title(action: &str) -> Option<String> {
    match action {
        "commit" => Some(tr!("suggestions.commit")),
        "push" => Some(tr!("suggestions.push")),
        "sync" => Some(tr!("suggestions.sync")),
        "land" => Some(tr!("suggestions.land")),
        // The newer ids carry their own titles — their chips label the
        // action while their canned prompts hold the text that sends.
        "you-decide" => Some(tr!("suggestions.you_decide")),
        "approve-plan" => Some(tr!("boss.plan_finalize")),
        "implement-plan" => Some(tr!("suggestions.implement_plan")),
        "diagnose" => Some(tr!("suggestions.diagnose")),
        "whats-next" => Some(tr!("suggestions.whats_next")),
        "address-review" => Some(tr!("suggestions.address_review")),
        "fix-ci" => Some(tr!("suggestions.fix_ci")),
        _ => CANNED_PROMPTS
            .iter()
            .find(|(id, _)| *id == action)
            .map(|(_, key)| tr!(key)),
    }
}

/// Commit remains review-gated; Pull changes always requires a manual click.
pub(super) const AUTOMATIC_ACTIONS: &[&str] = &[
    "do-that",
    "run-tests",
    "fix-errors",
    "commit-changes",
    "add-tests",
    "review-changes",
    "open-pr",
    "you-decide",
    "implement-plan",
    "diagnose",
    "whats-next",
    "address-review",
    "fix-ci",
    "push",
    "land",
];

fn automatic_action_allowed(
    action: &str,
    probability: f64,
    thresholds: &BTreeMap<String, u8>,
) -> bool {
    AUTOMATIC_ACTIONS.contains(&action)
        && thresholds.get(action).is_some_and(|threshold| {
            probability.is_finite() && probability >= f64::from((*threshold).clamp(80, 100)) / 100.0
        })
}

/// A suggestion renders only when the model is confident and committed:
/// the argmax clears this probability and beats the runner-up by this
/// margin. Both are starting values to revisit against the shadow log.
const SUGGESTION_MIN_PROBABILITY: f64 = 0.5;
const SUGGESTION_MIN_MARGIN: f64 = 0.15;

/// The "move fast, break things" set: forward-momentum picks whose render
/// gate relaxes while the mode is on. Review-style picks and outcome-only
/// candidates keep the standard bar — eager, not indiscriminate.
pub(super) const MOVE_FAST_ACTIONS: &[&str] = &[
    "do-that",
    "run-tests",
    "fix-errors",
    "commit-changes",
    "open-pr",
    "you-decide",
    "implement-plan",
    "diagnose",
    "address-review",
    "fix-ci",
    "commit",
    "push",
    "sync",
    "land",
];

/// The relaxed gate a momentum pick clears while the mode is on.
const MOVE_FAST_MIN_PROBABILITY: f64 = 0.35;
const MOVE_FAST_MIN_MARGIN: f64 = 0.05;

/// One journaled action held in memory — the tail `recentActions` reads.
/// The file carries the same shape: `{"at", "session", "action"}`.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct JournalRecord {
    pub at: u64,
    pub session: Option<Uuid>,
    pub action: String,
}

/// A scored `nextAction` waiting on its outcome.
pub(super) struct PendingActionPrediction {
    pub id: Uuid,
    pub session_id: Uuid,
    /// The option the model ranked first.
    pub predicted: String,
    /// Every option the question offered — an unlisted action hitting an
    /// `other` prediction is a hit, not silence.
    pub candidates: Vec<String>,
    /// The suggestion was accepted or run automatically — adoption, distinct
    /// from the correctness outcome the resolution records.
    pub adopted: bool,
}

/// The floating suggestion above the composer — either a pending
/// prediction's gated pick or a deterministic follow-up to a Git action.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ActionSuggestion {
    /// `None` for deterministic follow-ups that are not part of Jev.
    pub prediction_id: Option<Uuid>,
    pub session_id: Uuid,
    /// Prevent a deferred activation from picking up a different turn's Land.
    pub turn_id: Option<Uuid>,
    /// The candidate id; `suggestion_parts` maps it to label, icon, and
    /// dispatch.
    pub action: &'static str,
    /// The base branch for the post-land push follow-up.
    pub base: Option<String>,
    /// An inbox-event pick preempts the turn-status row the way a
    /// deterministic follow-up does — the notification is fresher than
    /// the settled turn's verdict.
    pub preempts_status: bool,
}

#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) struct TurnLandQuery {
    pub(super) cwd: PathBuf,
    session_id: Uuid,
    turn_id: Uuid,
    turn_count: usize,
    base: Option<String>,
}

enum DisplayedSuggestion {
    Status(Uuid, StatusSuggestedAction),
    Action(ActionSuggestion),
}

impl ActionSuggestion {
    fn is_preemptive(&self) -> bool {
        self.prediction_id.is_none() || self.preempts_status
    }
}

/// What a chip does when clicked.
enum SuggestionDispatch {
    /// Submit the fixed follow-up through the normal send path — it
    /// journals as `prompt_send` with the canned id, resolving the
    /// prediction itself.
    Prompt(&'static str),
    /// Open the commit dialog — reviewing the generated message is part of
    /// the commit, so the chip opens it rather than committing blind.
    Commit,
    /// Push the session's workspace through the panel's op machinery.
    Push,
    /// Pull upstream into the session's workspace.
    Sync,
    /// Land the composer session's worktree onto its base.
    Land,
    /// Push the base branch after landing.
    PushBase,
    /// Archive the task after its base was pushed.
    Archive,
    ToggleQueuedArchive,
}

/// The dispatch behind an actionable candidate id.
fn suggestion_dispatch(action: &str) -> Option<SuggestionDispatch> {
    match action {
        "commit" => Some(SuggestionDispatch::Commit),
        "push" => Some(SuggestionDispatch::Push),
        "sync" => Some(SuggestionDispatch::Sync),
        "land" => Some(SuggestionDispatch::Land),
        "push-base" => Some(SuggestionDispatch::PushBase),
        "archive" => Some(SuggestionDispatch::Archive),
        "archive-after-push" | "cancel-queued-archive" => {
            Some(SuggestionDispatch::ToggleQueuedArchive)
        }
        canned => CANNED_PROMPTS
            .iter()
            .find(|(id, _)| *id == canned)
            .map(|(id, _)| SuggestionDispatch::Prompt(id)),
    }
}

/// The pick worth rendering: an actionable argmax that clears the
/// confidence gate. Returns the candidate's static id for the chip. While
/// the move-fast mode is on, momentum picks clear a relaxed gate.
fn gated_suggestion(
    choice: &str,
    probabilities: &BTreeMap<String, f64>,
    move_fast: bool,
) -> Option<&'static str> {
    let action = *ACTIONABLE_SUGGESTIONS.iter().find(|id| **id == choice)?;
    let (min_probability, min_margin) = if move_fast && MOVE_FAST_ACTIONS.contains(&action) {
        (MOVE_FAST_MIN_PROBABILITY, MOVE_FAST_MIN_MARGIN)
    } else {
        (SUGGESTION_MIN_PROBABILITY, SUGGESTION_MIN_MARGIN)
    };
    let top = probabilities.get(choice).copied().unwrap_or(0.0);
    let runner_up = probabilities
        .iter()
        .filter(|(id, _)| id.as_str() != choice)
        .map(|(_, probability)| *probability)
        .fold(0.0, f64::max);
    (top >= min_probability && top - runner_up >= min_margin).then_some(action)
}

/// The follow-up candidate an inbox thread points at, when it points at
/// one: `ci_activity` on a session-owned pull request is "Fix CI";
/// authored, subscribed, comment, and mention activity covers reviews
/// and comments alike — "Address review". Everything else has no chip.
fn inbox_candidate(reason: NotificationReason) -> Option<&'static str> {
    match reason {
        NotificationReason::CiActivity => Some("fix-ci"),
        NotificationReason::Comment
        | NotificationReason::Author
        | NotificationReason::Subscribed
        | NotificationReason::Mention => Some("address-review"),
        _ => None,
    }
}

/// What the option means in the `suggestion` question — the model needs
/// the chip's actual effect, not the id.
fn inbox_candidate_description(candidate: &str) -> String {
    match candidate {
        "address-review" => "Offer a chip labeled \"Address review\" that asks the agent to \
            address the review comments on the pull request"
            .to_owned(),
        "fix-ci" => "Offer a chip labeled \"Fix CI\" that asks the agent to fix the \
            failing checks on the pull request"
            .to_owned(),
        other => other.to_owned(),
    }
}

/// What a journaled action does to a pending prediction: an exact
/// candidate match is a hit, an `other` prediction hits on any action the
/// question never listed, and a prompt send ends the window — its own
/// match fulfills, everything else misses. A `land` retires a pending
/// "push and open a PR" pick: the worktree's commits are on the base, so
/// there is no longer a head to propose.
fn prediction_outcome(
    prediction: &PendingActionPrediction,
    action_id: &str,
    window_ended: bool,
) -> Option<&'static str> {
    let hit = action_id == prediction.predicted
        || (prediction.predicted == "other"
            && !prediction
                .candidates
                .iter()
                .any(|candidate| candidate == action_id));
    let mooted = action_id == "land" && prediction.predicted == "open-pr";
    if hit {
        Some("hit")
    } else if window_ended || mooted {
        Some("miss")
    } else {
        None
    }
}

/// The decision-log feature tag these evaluations record under, so the
/// daemon's log keeps them distinct from the turn-status calls.
const EVAL_FEATURE: &str = "next-action";

/// Inbox-triggered evaluations record under their own tag — same
/// prediction journal, different event.
const INBOX_EVAL_FEATURE: &str = "inbox-action";

/// Journal entries kept in memory for the `recentActions` state field; the
/// file keeps everything, the prior only needs the recent shape.
const JOURNAL_TAIL_MAX: usize = 200;

/// Journal file size at which a load rewrites it down to the in-memory
/// tail — a slow-leak guard, not per-append work.
const JOURNAL_FILE_MAX_BYTES: u64 = 256 * 1024;

fn journal_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".goddard")
        .join("actions.jsonl")
}

fn prediction_log_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".goddard")
        .join("action-predictions.jsonl")
}

/// Append one JSON line; a write failure is silent — the journal is
/// instrumentation, never a reason to disturb the action it recorded.
pub(super) fn append_jsonl(path: &Path, value: &impl Serialize) {
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    if let Ok(line) = serde_json::to_string(value) {
        let _ = writeln!(file, "{line}");
    }
}

/// Read the journal's tail back on launch so a restart does not reset the
/// behavioral prior. Overgrown files rewrite down to the tail here — the
/// one moment a rewrite costs nothing.
pub(super) fn load_action_journal() -> VecDeque<JournalRecord> {
    let path = journal_path();
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return VecDeque::new();
    };
    let mut records: VecDeque<JournalRecord> = VecDeque::new();
    for line in contents.lines() {
        let Ok(record) = serde_json::from_str::<JournalRecord>(line) else {
            continue;
        };
        records.push_back(record);
    }
    while records.len() > JOURNAL_TAIL_MAX {
        records.pop_front();
    }
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > JOURNAL_FILE_MAX_BYTES) {
        let tail: Vec<String> = records
            .iter()
            .filter_map(|record| serde_json::to_string(record).ok())
            .collect();
        let _ = std::fs::write(&path, tail.join("\n") + "\n");
    }
    records
}

/// The checkout's branch is the remote's own default — a "push and open
/// a PR" head identical to its base. `remote_default` only ever reports
/// `origin/HEAD`'s target: `default_branch`'s display fallback to
/// `current` would make every branch of a remote-less repo read as the
/// default.
fn checkout_on_default_branch(snapshot: &BranchSnapshot) -> bool {
    snapshot.current.is_some() && snapshot.current == snapshot.remote_default
}

/// The options the `nextAction` question offers: feasibility-gated
/// candidates plus `new-prompt`, which names the common case — the user
/// writing their own message — so `other` stays honest about genuinely
/// unenumerated moves. `open_pr` is the caller's verdict that the
/// session's branch could still produce one — not on the default branch,
/// no open PR already standing. `keep-going` is deliberately absent: a
/// continuation-worthy turn produces the status row's own chip, which
/// reserves the suggestion slot — a prediction could only render where
/// the status verdict saw nothing to continue, and the prediction log
/// showed it missing there ~99% of the time.
fn next_action_candidates(
    session: &AgentSession,
    turn_id: Uuid,
    open_pr: bool,
) -> Vec<(&'static str, &'static str)> {
    let turn = session.turns.iter().find(|turn| turn.id == turn_id);
    let files_changed = turn
        .and_then(|turn| turn.checkpoint.as_ref())
        .is_some_and(|checkpoint| !checkpoint.files.is_empty());
    let saw_failure = session
        .transcript_blocks
        .iter()
        .filter(|block| block.turn_id == Some(turn_id))
        .flat_map(|block| block.activities.iter())
        .any(|activity| activity.failed && !crate::model::is_context_compaction(activity));
    let mut candidates: Vec<(&'static str, &'static str)> = vec![
        (
            "do-that",
            "Ask the agent to carry out its single clear recommendation",
        ),
        ("whats-next", "Ask the agent what to do next"),
        ("archive", "Archive this session"),
        ("new-task", "Start a new task"),
        ("new-worktree", "Start a task in a new worktree"),
        (
            "new-prompt",
            "Write and send a prompt of their own — something not listed",
        ),
    ];
    if session.phase == Some(SessionPhase::Planning) {
        candidates.push((
            "implement-plan",
            "Tell the agent the plan looks good — implement it",
        ));
    }
    if files_changed {
        candidates.extend([
            ("run-tests", "Ask the agent to run the tests"),
            ("commit-changes", "Ask the agent to commit the changes"),
            ("add-tests", "Ask the agent to add tests for the change"),
            ("review-changes", "Ask the agent to review the changes"),
        ]);
        if open_pr {
            candidates.push(("open-pr", "Ask the agent to push and open a PR"));
        }
        candidates.extend([
            ("commit", "Commit the changes through the Git UI"),
            ("push", "Push the work to its remote"),
            ("revert", "Rewind the workspace to before this turn"),
        ]);
    }
    if saw_failure {
        candidates.push(("fix-errors", "Ask the agent to fix the errors"));
    }
    if matches!(session.workspace, SessionWorkspace::Worktree { .. }) {
        candidates.push((
            "land",
            "Land the worktree's current commits onto its base. A positive unlandedCommits count \
             means there is new work to land, even if the user landed the worktree before.",
        ));
    }
    candidates
}

/// The question map sent with every prediction call: `taskType` rides
/// along purely for the calibration log — it answers later whether some
/// task kinds predict better — while `nextAction` is the shadow pick.
fn action_prediction_questions(
    candidates: Vec<(&'static str, &'static str)>,
    move_fast: bool,
) -> BTreeMap<String, EvalQuestion> {
    let mut criteria: BTreeMap<String, Option<String>> = candidates
        .into_iter()
        .map(|(id, description)| (id.to_owned(), Some(description.to_owned())))
        .collect();
    criteria.insert("other".to_owned(), None);
    let mut next_action_instructions = "The assistant's turn just settled. Which of these is the \
        user most likely to do before their next prompt in this session? Judge from the \
        turn's outcome and the user's recent actions."
        .to_owned();
    if move_fast {
        next_action_instructions.push_str(
            " The user runs a move-fast, break-things posture: prefer picks that push the work \
            forward — land, push, commit, fix, keep going — over review or tidy-up.",
        );
    }
    BTreeMap::from([
        (
            "taskType".to_owned(),
            EvalQuestion::Choice {
                instructions: "Classify what the user asked this turn to do.".to_owned(),
                criteria: [
                    ("fix", Some("Repair a bug, failure, or regression")),
                    ("feature", Some("Build new behavior or UI")),
                    ("refactor", Some("Restructure without changing behavior")),
                    (
                        "question",
                        Some("Answer or explain — no code change expected"),
                    ),
                    ("chore", Some("Maintenance: deps, config, cleanup")),
                    ("other", None),
                ]
                .into_iter()
                .map(|(id, description)| (id.to_owned(), description.map(str::to_owned)))
                .collect(),
            },
        ),
        (
            "nextAction".to_owned(),
            EvalQuestion::Choice {
                instructions: next_action_instructions,
                criteria,
            },
        ),
    ])
}

fn apply_unlanded_commits(
    state: &mut serde_json::Value,
    questions: &mut BTreeMap<String, EvalQuestion>,
    ahead: u64,
) {
    state["unlandedCommits"] = json!(ahead);
    if ahead == 0
        && let Some(EvalQuestion::Choice { criteria, .. }) = questions.get_mut("nextAction")
    {
        criteria.remove("land");
    }
}

/// Whether a session's composer surface takes predicted actions at all.
/// A planning session's meaningful move is the plan flow's Finalize
/// chip — generic next-action picks have no slot there, so neither the
/// settle-triggered nor the inbox-triggered eval ever runs for one.
fn action_predictions_apply(session: &AgentSession) -> bool {
    !session.is_planning()
}

impl Waku {
    fn turn_land_query(&self, session: &AgentSession) -> Option<TurnLandQuery> {
        if !self.state.action_predictions_enabled
            || self.state.disabled_suggested_actions.contains("land")
            || !action_predictions_apply(session)
            || session.is_busy()
            || session.active_turn_id().is_some()
            || self.session_is_landing(session)
        {
            return None;
        }
        let SessionWorkspace::Worktree { base_branch, .. } = &session.workspace else {
            return None;
        };
        let turn = session.turns.last()?;
        if turn.status != TurnStatus::Completed
            || !turn
                .checkpoint
                .as_ref()
                .is_some_and(|checkpoint| checkpoint.status == CheckpointStatus::Ready)
        {
            return None;
        }
        Some(TurnLandQuery {
            cwd: self.workspace_path_for_session(session)?.to_path_buf(),
            session_id: session.id,
            turn_id: turn.id,
            turn_count: turn.turn_count,
            base: base_branch.clone(),
        })
    }

    pub(super) fn refresh_turn_land_suggestion(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self
            .composer_session()
            .and_then(|session| self.turn_land_query(session))
        else {
            return;
        };
        let Some(workspace) = self.workspace_client_for_session(query.session_id) else {
            return;
        };
        let Query::Missing(token) = self.turn_land_suggestions.read(&query) else {
            return;
        };
        cx.spawn(async move |waku, cx| {
            let available = cx
                .background_executor()
                .spawn(async move {
                    matches!(
                        workspace.request(WorkspaceOperation::InspectTurnLand {
                            cwd: query.cwd,
                            session_id: query.session_id,
                            turn_count: query.turn_count,
                            base: query.base,
                        }),
                        Ok(WorkspaceResult::Bool { value: true })
                    )
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                if !waku.turn_land_suggestions.fulfill(token, available) {
                    waku.refresh_turn_land_suggestion(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn turn_land_suggestion(&self, session: &AgentSession) -> Option<ActionSuggestion> {
        if self.git_panel_operation.is_some()
            || self.branch_operation_pending
            || self.plan_approval_pending(session)
        {
            return None;
        }
        let query = self.turn_land_query(session)?;
        if self.action_prediction_in_flight.contains(&query.turn_id)
            || self.status_marker_in_flight.contains(&query.turn_id)
            || !self
                .turn_land_suggestions
                .peek(&query)
                .is_some_and(|ready| *ready)
        {
            return None;
        }
        Some(ActionSuggestion {
            prediction_id: None,
            session_id: session.id,
            turn_id: Some(query.turn_id),
            action: "land",
            base: None,
            preempts_status: false,
        })
    }

    /// Route a settled turn into prediction: score it now when its session
    /// is on screen, queue it behind the session otherwise — the next open
    /// drains the queue. Same shape as the status-marker routing a line up.
    pub(super) fn note_turn_finished_for_action_predictions(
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
        if !self.state.action_predictions_enabled {
            return;
        }
        if self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| !action_predictions_apply(session))
        {
            return;
        }
        self.pending_action_prediction_turns
            .insert(session_id, vec![(turn_id, summary)]);
        self.drain_pending_action_prediction_turns(session_id, cx);
    }

    /// Evaluate the newest pending turn once the selected session is eligible.
    pub(super) fn drain_pending_action_prediction_turns(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let eligible = self.state.selected_session == Some(session_id)
            && self
                .pending_action_prediction_turns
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
        if let Some(mut pending) = self.pending_action_prediction_turns.remove(&session_id)
            && let Some((turn_id, summary)) = pending.pop()
        {
            self.request_action_prediction_eval(session_id, turn_id, summary, cx);
        }
    }

    /// Build the turn's state — the status-marker payload plus the fields
    /// a next-action judgment reads — and ask its session's daemon for the
    /// prediction, off the UI thread. An unusable eval backend —
    /// unconfigured or missing its credential — means the feature simply
    /// does not fire.
    fn request_action_prediction_eval(
        &mut self,
        session_id: Uuid,
        turn_id: Uuid,
        summary: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.state.action_predictions_enabled
            || self.action_prediction_in_flight.contains(&turn_id)
        {
            return;
        }
        let Some(daemon) = self.daemons.daemon_for_session(session_id) else {
            return;
        };
        if !daemon.settings().eval_ready() {
            return;
        }
        // "Push and open a PR" has no head to propose when the checkout
        // sits on the remote's default branch, and nothing to do once an
        // open PR already exists for the branch. Unknown branch state
        // keeps the candidate — the snapshot suppresses only what it can
        // prove.
        let workspace_path = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| self.workspace_path_for_session(session))
            .map(Path::to_path_buf);
        let open_pr = !self.session_has_open_pr(session_id)
            && workspace_path
                .as_deref()
                .and_then(|path| self.branch_snapshot_for_workspace(path, cx))
                .is_none_or(|snapshot| !checkout_on_default_branch(&snapshot));
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        let land_checkout = match &session.workspace {
            SessionWorkspace::Worktree { base_branch, .. } => {
                workspace_path.map(|cwd| (cwd, base_branch.clone()))
            }
            _ => None,
        };
        let mut state = status_markers::turn_eval_state(session, turn_id, summary.as_deref());
        if let Some(object) = state.as_object_mut() {
            object.insert("contextUsage".to_owned(), json!(session.context_usage));
            object.insert(
                "worktree".to_owned(),
                json!(session.workspace.is_worktree()),
            );
            object.insert(
                "recentActions".to_owned(),
                json!(
                    self.action_journal
                        .iter()
                        .map(|record| record.action.as_str())
                        .collect::<Vec<_>>()
                ),
            );
        }
        let mut questions = action_prediction_questions(
            next_action_candidates(session, turn_id, open_pr),
            self.state.move_fast_break_things,
        );
        if let Some(EvalQuestion::Choice { criteria, .. }) = questions.get_mut("nextAction") {
            for (id, description) in criteria.iter_mut() {
                if CANNED_PROMPTS.iter().any(|(action, _)| action == id) {
                    *description = Some(
                        self.state
                            .suggested_prompt_conditions
                            .get(id)
                            .cloned()
                            .unwrap_or_else(|| default_prompt_condition(id).to_owned()),
                    );
                }
            }
        }
        let tx = self.action_prediction_tx.clone();
        let event_wake = self.event_wake_tx.clone();
        self.action_prediction_in_flight.insert(turn_id);
        cx.background_executor()
            .spawn(async move {
                let client = daemon.client();
                // Keep Land eligible when the daemon cannot inspect the checkout.
                if let Some((cwd, base)) = land_checkout
                    && let Ok(WorkspaceResult::GitPanel {
                        snapshot: Some(snapshot),
                    }) = waku_client::WorkspaceClient::new(client.clone())
                        .request(WorkspaceOperation::InspectGitPanel { cwd, base })
                {
                    let ahead = snapshot.land_target.map_or(0, |target| target.ahead);
                    apply_unlanded_commits(&mut state, &mut questions, ahead);
                }
                let result = client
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
                        waku_client::ResponsePayload::Evaluation { evaluation } => Ok(evaluation),
                        _ => Err("the daemon returned an invalid evaluation response".to_owned()),
                    });
                if tx.send((session_id, turn_id, result)).is_ok() {
                    signal_event_pump(&event_wake);
                }
            })
            .detach();
    }

    /// Land answered predictions. A failed call drops quietly — the pending
    /// list simply never gains the entry, matching every other eval
    /// fallback.
    pub(super) fn drain_action_prediction_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        while let Ok((session_id, turn_id, result)) = self.action_prediction_events.try_recv() {
            self.action_prediction_in_flight.remove(&turn_id);
            changed = true;
            match result {
                Ok(evaluation) => {
                    if self.state.selected_session != Some(session_id)
                        || !self.state.sessions.iter().any(|session| {
                            session.id == session_id
                                && super::status_markers::turn_eval_eligible(session, turn_id)
                        })
                    {
                        if self.state.sessions.iter().any(|session| {
                            session.id == session_id
                                && session.turns.last().is_some_and(|turn| turn.id == turn_id)
                        }) {
                            self.pending_action_prediction_turns
                                .entry(session_id).or_insert_with(|| vec![(turn_id, None)]);
                        }
                        continue;
                    }
                    self.log_prediction(session_id, turn_id, &evaluation, cx);
                }
                Err(error) => {
                    eprintln!("Goddard: action prediction evaluation failed: {error}");
                }
            }
        }
        changed
    }

    /// A notification that resolved to a session's pull request arrived or
    /// re-fired unread — the only trigger worth evaluating. Sessions off
    /// screen queue their newest thread for the next open; everything else
    /// about the eval — credentials, dispatch, drain — matches the
    /// settle-triggered path.
    pub(super) fn note_inbox_notification(
        &mut self,
        thread: &NotificationThread,
        cx: &mut Context<Self>,
    ) {
        if !self.state.action_predictions_enabled
            || !thread.unread
            || thread.subject_type != NotificationSubjectType::PullRequest
            || inbox_candidate(thread.reason).is_none()
        {
            return;
        }
        let key = (thread.id.clone(), thread.updated_at);
        if self.inbox_suggestion_seen.contains(&key)
            || self.inbox_suggestion_in_flight.contains(&key)
        {
            return;
        }
        let Some((session_id, summary)) = self.session_owning_pull_request(thread) else {
            return;
        };
        // Incognito sessions leave no trace — no eval, no journal.
        if self.session_incognito(session_id) {
            return;
        }
        if self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| !action_predictions_apply(session))
        {
            return;
        }
        if self.state.selected_session == Some(session_id) {
            self.request_inbox_action_eval(session_id, thread.clone(), summary, cx);
        } else {
            // Newest wins — an earlier queued thread for the same session is
            // stale context once a newer event lands.
            self.pending_inbox_suggestions
                .insert(session_id, (thread.clone(), summary));
        }
    }

    /// Evaluate the queued thread when its session is opened.
    pub(super) fn drain_pending_inbox_suggestions(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some((thread, summary)) = self.pending_inbox_suggestions.remove(&session_id) else {
            return;
        };
        self.request_inbox_action_eval(session_id, thread, summary, cx);
    }

    /// Ask the daemon whether this notification warrants a suggestion chip.
    /// One `suggestion` Choice: the event-matched candidate against
    /// `ignore`. The thread's (id, updated_at) keys dedup — a thread that
    /// re-fires unread on new activity is a new question.
    fn request_inbox_action_eval(
        &mut self,
        session_id: Uuid,
        thread: NotificationThread,
        summary: PullRequestSummary,
        cx: &mut Context<Self>,
    ) {
        let key = (thread.id.clone(), thread.updated_at);
        if self.inbox_suggestion_in_flight.contains(&key) {
            return;
        }
        let Some(daemon) = self.daemons.daemon_for_session(session_id) else {
            return;
        };
        if daemon
            .settings()
            .eval
            .is_none_or(|eval| eval.credential_missing())
        {
            return;
        }
        let Some(candidate) = inbox_candidate(thread.reason) else {
            return;
        };
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        let state = json!({
            "session": { "title": session.display_title() },
            "notification": {
                "repo": thread.repo,
                "title": thread.title,
                "reason": thread.reason,
                "url": thread.url,
                "updatedAt": thread.updated_at,
            },
            "pullRequest": {
                "number": summary.number,
                "title": summary.title,
                "url": summary.url,
                "state": summary.state,
                "isDraft": summary.is_draft,
                "reviewDecision": summary.review_decision,
                "checkStatus": summary.check_status,
            },
            "recentActions": self
                .action_journal
                .iter()
                .map(|record| record.action.as_str())
                .collect::<Vec<_>>(),
        });
        let questions = BTreeMap::from([(
            "suggestion".to_owned(),
            EvalQuestion::Choice {
                instructions: "A GitHub notification just fired for the pull request this \
                    coding session opened. Decide whether offering the user a one-tap \
                    follow-up prompt right now would help — a chip that sends the canned \
                    prompt named by the option to this session's agent. Offer it only when \
                    the notification plausibly needs the user's action here and recentActions \
                    do not show it already handled; choose `ignore` for FYI-level, stale, or \
                    resolved activity."
                    .to_owned(),
                criteria: [
                    (
                        candidate.to_owned(),
                        Some(inbox_candidate_description(candidate)),
                    ),
                    (
                        "ignore".to_owned(),
                        Some(
                            "Offer nothing — the notification needs no action in this session"
                                .to_owned(),
                        ),
                    ),
                ]
                .into_iter()
                .collect(),
            },
        )]);
        self.inbox_suggestion_in_flight.insert(key.clone());
        self.inbox_suggestion_seen.insert(key.clone());
        let tx = self.inbox_suggestion_tx.clone();
        let event_wake = self.event_wake_tx.clone();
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
                            feature: Some(INBOX_EVAL_FEATURE.to_owned()),
                            timeout_secs: None,
                        },
                    )
                    .map_err(|error| format!("{error:#}"))
                    .and_then(|payload| match payload {
                        waku_client::ResponsePayload::Evaluation { evaluation } => Ok(evaluation),
                        _ => Err("the daemon returned an invalid evaluation response".to_owned()),
                    });
                if tx.send((session_id, key, result)).is_ok() {
                    signal_event_pump(&event_wake);
                }
            })
            .detach();
    }

    /// Land inbox evaluations. A gated candidate claims the chip slot ahead
    /// of the turn-status row — the notification is the fresher event.
    pub(super) fn drain_inbox_suggestion_events(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        while let Ok((session_id, key, result)) = self.inbox_suggestion_events.try_recv() {
            self.inbox_suggestion_in_flight.remove(&key);
            match result {
                Ok(evaluation) => {
                    self.apply_inbox_suggestion(session_id, key, &evaluation, cx);
                    changed = true;
                }
                Err(error) => {
                    eprintln!("Goddard: inbox suggestion evaluation failed: {error}");
                }
            }
        }
        changed
    }

    fn apply_inbox_suggestion(
        &mut self,
        session_id: Uuid,
        key: (String, u64),
        evaluation: &Evaluation,
        cx: &mut Context<Self>,
    ) {
        let Some(EvalAnswer::Choice {
            choice,
            probabilities,
            ..
        }) = evaluation.answers.get("suggestion")
        else {
            return;
        };
        let suggestion = gated_suggestion(choice, probabilities, self.state.move_fast_break_things)
            .filter(|action| !self.state.disabled_suggested_actions.contains(*action));
        let prediction_id = Uuid::new_v4();
        let candidates: Vec<String> = probabilities.keys().cloned().collect();
        append_jsonl(
            &prediction_log_path(),
            &json!({
                "type": "prediction",
                "id": prediction_id,
                "at": unix_time(),
                "session": session_id,
                "notification": key.0,
                "predicted": choice,
                "probabilities": probabilities,
                "candidates": candidates,
            }),
        );
        // Only an actionable pick can resolve — `ignore` verdicts log for
        // calibration but sit out the hit/miss journal.
        if ACTIONABLE_SUGGESTIONS.contains(&choice.as_str()) {
            self.pending_action_predictions
                .push(PendingActionPrediction {
                    id: prediction_id,
                    session_id,
                    predicted: choice.clone(),
                    candidates,
                    adopted: false,
                });
        }
        let Some(action) = suggestion else { return };
        if self.has_preemptive_suggestion(session_id) {
            return;
        }
        self.action_suggestion = Some(ActionSuggestion {
            prediction_id: Some(prediction_id),
            session_id,
            turn_id: None,
            action,
            base: None,
            preempts_status: true,
        });
        // Auto-run mirrors the settle path, with the thread's timestamp
        // standing in for the turn's completion time.
        if !automatic_action_allowed(
            action,
            probabilities.get(action).copied().unwrap_or(0.0),
            &self.state.automatic_suggested_actions,
        ) || self.state.selected_session != Some(session_id)
            || self
                .action_journal
                .iter()
                .any(|record| record.session == Some(session_id) && record.at > key.1)
            || !self.state.sessions.iter().any(|session| {
                session.id == session_id
                    && session.status == SessionStatus::Idle
                    && session.queued_messages.is_empty()
            })
        {
            return;
        }
        if let Some(pending) = self
            .pending_action_predictions
            .iter_mut()
            .find(|prediction| prediction.id == prediction_id)
        {
            pending.adopted = true;
        }
        if let Some(prompt) = suggested_prompt(action, &self.state.suggested_prompts) {
            self.submit_canned_prompt_to(session_id, action, prompt, cx);
        }
    }

    /// Record the model's pick as a pending prediction and append the
    /// `prediction` line — candidates and the full distribution included,
    /// so the log can answer both "was the argmax right" and "was the
    /// distribution honest" at analysis time. `taskType` is logged for the
    /// same reason and never read at runtime.
    fn log_prediction(
        &mut self,
        session_id: Uuid,
        turn_id: Uuid,
        evaluation: &Evaluation,
        cx: &mut Context<Self>,
    ) {
        // Incognito sessions write nothing to the prediction log either.
        if self.session_incognito(session_id) {
            return;
        }
        let Some(EvalAnswer::Choice {
            choice,
            probabilities,
            ..
        }) = evaluation.answers.get("nextAction")
        else {
            return;
        };
        let task_type = match evaluation.answers.get("taskType") {
            Some(EvalAnswer::Choice { choice, .. }) => Some(choice.clone()),
            _ => None,
        };
        let prediction = PendingActionPrediction {
            id: Uuid::new_v4(),
            session_id,
            predicted: choice.clone(),
            candidates: probabilities.keys().cloned().collect(),
            adopted: false,
        };
        // A deterministic follow-up must remain visible if an older Jev
        // request finishes after the Git action that created it.
        let has_follow_up = self.has_preemptive_suggestion(session_id);
        // A new settled turn supersedes the previous prediction even when
        // its prediction is too weak to show a chip.
        if !has_follow_up
            && self
                .action_suggestion
                .as_ref()
                .is_some_and(|suggestion| suggestion.session_id == session_id)
        {
            self.action_suggestion = None;
        }
        // A switched-off action never surfaces: no chip, no automatic run.
        // The prediction itself still logs — the shadow record feeds
        // calibration regardless of the display preference.
        let suggestion = gated_suggestion(choice, probabilities, self.state.move_fast_break_things)
            .filter(|action| !self.state.disabled_suggested_actions.contains(*action))
            .filter(|action| *action != "open-pr" || !self.session_has_open_pr(session_id));
        if let Some(action) = suggestion
            && !has_follow_up
        {
            self.action_suggestion = Some(ActionSuggestion {
                prediction_id: Some(prediction.id),
                session_id,
                turn_id: None,
                action,
                base: None,
                preempts_status: false,
            });
        }
        append_jsonl(
            &prediction_log_path(),
            &json!({
                "type": "prediction",
                "id": prediction.id,
                "at": unix_time(),
                "session": session_id,
                "turn": turn_id,
                "predicted": prediction.predicted,
                "taskType": task_type,
                "probabilities": probabilities,
                "candidates": prediction.candidates,
            }),
        );
        self.pending_action_predictions.push(prediction);
        let Some(action) = suggestion else { return };
        if !self.state.action_predictions_enabled
            || !automatic_action_allowed(
                action,
                probabilities.get(action).copied().unwrap_or(0.0),
                &self.state.automatic_suggested_actions,
            )
            || self.state.selected_session != Some(session_id)
            || (action == "land"
                && self.composer_session().map(|session| session.id) != Some(session_id))
            || self.action_journal.iter().any(|record| {
                record.session == Some(session_id)
                    && self
                        .state
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .and_then(|session| session.turns.last())
                        .and_then(|turn| turn.completed_at)
                        .is_some_and(|completed_at| record.at > completed_at)
            })
            || !self.state.sessions.iter().any(|session| {
                session.id == session_id
                    && session.status == SessionStatus::Idle
                    && session.queued_messages.is_empty()
                    && session.turns.last().is_some_and(|turn| {
                        turn.id == turn_id && turn.status == TurnStatus::Completed
                    })
            })
        {
            return;
        }
        if let Some(pending) = self.pending_action_predictions.last_mut() {
            pending.adopted = true;
        }
        match suggestion_dispatch(action) {
            Some(SuggestionDispatch::Prompt(id)) => {
                if let Some(prompt) = suggested_prompt(id, &self.state.suggested_prompts) {
                    self.submit_canned_prompt_to(session_id, id, prompt, cx);
                }
            }
            Some(SuggestionDispatch::Push | SuggestionDispatch::Sync) => {
                let workspace = self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .and_then(|session| {
                        self.workspace_path_for_session(session)
                            .map(Path::to_path_buf)
                    });
                if let Some(workspace) = workspace {
                    if action == "push" {
                        self.start_workspace_push_with_follow_up(workspace, Some(session_id), cx);
                    } else {
                        self.start_workspace_sync(workspace, PullStrategy::Rebase, cx);
                    }
                }
            }
            Some(SuggestionDispatch::Land) => self.land_composer_session(PullStrategy::Rebase, cx),
            _ => {}
        }
    }

    /// The journal's one entry point: every consequential-action dispatch
    /// site calls through here. Appends the record, keeps the in-memory
    /// tail bounded, and resolves any predictions this action settles.
    /// Nothing is journaled while the experiment is off.
    pub(super) fn record_action(&mut self, session: Option<Uuid>, action: JournalAction) {
        // Status-marker verdicts resolve on the same actions — they keep
        // resolving while predictions are off since their journal is a
        // separate experiment's calibration record.
        self.resolve_marker_verdict(session, action);
        // These actions end or move the task's suggestion context. Clear
        // before the experiment gate so deterministic follow-ups work even
        // when action predictions are disabled.
        if matches!(
            action,
            JournalAction::PromptSend { .. }
                | JournalAction::SessionArchive
                | JournalAction::SessionUnarchive
        ) && let Some(session_id) = session
            && self
                .action_suggestion
                .as_ref()
                .is_some_and(|suggestion| suggestion.session_id == session_id)
        {
            self.action_suggestion = None;
        }
        if !self.state.action_predictions_enabled {
            return;
        }
        // Incognito sessions leave no trace — a journaled row would persist
        // the session id past the session's own lifetime.
        if session.is_some_and(|id| self.session_incognito(id)) {
            return;
        }
        let at = unix_time();
        append_jsonl(
            &journal_path(),
            &json!({
                "at": at,
                "session": session,
                "action": action.id(),
            }),
        );
        self.action_journal.push_back(JournalRecord {
            at,
            session,
            action: action.id().to_owned(),
        });
        while self.action_journal.len() > JOURNAL_TAIL_MAX {
            self.action_journal.pop_front();
        }
        self.resolve_pending_predictions(session, action);
    }

    /// A journaled action closes predictions scoped to its session: an
    /// exact candidate match is a hit, an `other` prediction hits on any
    /// action the question never listed, and a prompt send ends the
    /// window — fulfilling its own match and missing everything else.
    /// Actions that fulfill nothing leave the window open; quit censors
    /// silently by leaving the prediction unresolved.
    fn resolve_pending_predictions(&mut self, session: Option<Uuid>, action: JournalAction) {
        let Some(session) = session else {
            return;
        };
        let action_id = action.id();
        let window_ended = action.ends_prediction_window();
        let mut resolved: Vec<(Uuid, &'static str, bool)> = Vec::new();
        self.pending_action_predictions.retain(|prediction| {
            if prediction.session_id != session {
                return true;
            }
            match prediction_outcome(prediction, action_id, window_ended) {
                Some(outcome) => {
                    resolved.push((prediction.id, outcome, prediction.adopted));
                    false
                }
                None => true,
            }
        });
        for (prediction_id, outcome, adopted) in resolved {
            self.note_prediction_resolved(prediction_id, outcome, action_id, adopted);
        }
    }

    /// Whether the sidebar's pull-request scan knows of an open PR on the
    /// session's branch — drafts count, merged and closed do not. A
    /// session absent from the map is "not scanned yet", never proof of
    /// none.
    fn session_has_open_pr(&self, session_id: Uuid) -> bool {
        self.sidebar_pull_requests
            .borrow()
            .get(&session_id)
            .is_some_and(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.state == waku_client::PullRequestState::Open)
            })
    }

    /// An open pull request on the session's branch fulfills a pending
    /// "push and open a PR" pick however it was opened — the chip's
    /// prompt send is only one path there. Runs when the sidebar's PR
    /// scan lands.
    pub(super) fn resolve_open_pr_predictions(&mut self) {
        let entries = self.sidebar_pull_requests.borrow();
        let mut resolved: Vec<(Uuid, bool)> = Vec::new();
        self.pending_action_predictions.retain(|prediction| {
            if prediction.predicted != "open-pr"
                || !entries.get(&prediction.session_id).is_some_and(|entries| {
                    entries
                        .iter()
                        .any(|entry| entry.state == waku_client::PullRequestState::Open)
                })
            {
                return true;
            }
            resolved.push((prediction.id, prediction.adopted));
            false
        });
        drop(entries);
        for (prediction_id, adopted) in resolved {
            self.note_prediction_resolved(prediction_id, "hit", "open-pr", adopted);
        }
    }

    /// Log a prediction's outcome and drop the suggestion chip standing
    /// behind it — one record shape whether a journaled action or an
    /// observed pull request did the resolving.
    fn note_prediction_resolved(
        &mut self,
        prediction_id: Uuid,
        outcome: &'static str,
        action: &'static str,
        adopted: bool,
    ) {
        if self
            .action_suggestion
            .as_ref()
            .is_some_and(|suggestion| suggestion.prediction_id == Some(prediction_id))
        {
            self.action_suggestion = None;
        }
        append_jsonl(
            &prediction_log_path(),
            &json!({
                "type": "resolution",
                "prediction": prediction_id,
                "at": unix_time(),
                "outcome": outcome,
                "action": action,
                "adopted": adopted,
            }),
        );
    }

    /// The session a workspace-bound action belongs to — the selected one
    /// first, then any session whose checkout is the path. `None` still
    /// journals (the prior is global); it just resolves nothing.
    pub(super) fn journal_session_for_workspace(&self, workspace: &Path) -> Option<Uuid> {
        let owns =
            |session: &AgentSession| self.workspace_path_for_session(session) == Some(workspace);
        self.state
            .selected_session
            .and_then(|id| self.state.sessions.iter().find(|session| session.id == id))
            .filter(|session| owns(session))
            .or_else(|| self.state.sessions.iter().find(|session| owns(session)))
            .map(|session| session.id)
    }

    /// Install an unconditional post-action suggestion for one task.
    pub(super) fn set_action_follow_up(
        &mut self,
        session_id: Uuid,
        action: &'static str,
        base: Option<String>,
    ) {
        self.action_suggestion = Some(ActionSuggestion {
            prediction_id: None,
            session_id,
            turn_id: None,
            action,
            base,
            preempts_status: true,
        });
    }

    /// Forget pending predictions and in-flight bookkeeping; the journal
    /// and prediction logs are the durable record and stay — toggling off
    /// only stops the feature's runtime state from going stale. Deterministic
    /// Git follow-ups are independent of this setting.
    pub(super) fn clear_action_predictions(&mut self) {
        self.pending_action_predictions.clear();
        self.pending_action_prediction_turns.clear();
        self.action_prediction_in_flight.clear();
        self.pending_inbox_suggestions.clear();
        self.inbox_suggestion_in_flight.clear();
        self.inbox_suggestion_seen.clear();
        if self
            .action_suggestion
            .as_ref()
            .is_some_and(|suggestion| suggestion.prediction_id.is_some())
        {
            self.action_suggestion = None;
        }
    }

    /// The chip's presentation: icon and localized label. `None` means the
    /// candidate is not renderable — call sites reach here only through
    /// `gated_suggestion`, which already filtered to actionable ids.
    pub(super) fn suggestion_parts(&self, action: &str) -> Option<(&'static str, String)> {
        if let Some(label) = self.state.suggested_prompt_labels.get(action) {
            return Some(("icons/chat.svg", label.clone()));
        }
        match action {
            "commit" => Some(("icons/git-commit-horizontal.svg", tr!("suggestions.commit"))),
            "push" => Some(("icons/arrow-up.svg", tr!("suggestions.push"))),
            "push-base" => Some(("icons/arrow-up.svg", tr!("suggestions.push_changes"))),
            "archive" => Some(("icons/archive.svg", tr!("suggestions.archive"))),
            "archive-after-push" => {
                Some(("icons/archive.svg", tr!("suggestions.archive_after_push")))
            }
            "cancel-queued-archive" => Some((
                "icons/archive.svg",
                tr!("suggestions.cancel_queued_archive"),
            )),
            "sync" => Some(("icons/arrow-down.svg", tr!("suggestions.sync"))),
            "land" => Some(("icons/git-merge.svg", tr!("suggestions.land"))),
            // These canned ids label the action rather than echoing the
            // prompt the chip sends.
            "implement-plan" => Some(("icons/chat.svg", tr!("suggestions.implement_plan"))),
            "approve-plan" => Some(("icons/chat.svg", tr!("boss.plan_finalize"))),
            "boss-whats-next" => Some(("icons/chat.svg", tr!("boss.whats_next"))),
            "whats-next" => Some(("icons/chat.svg", tr!("suggestions.whats_next"))),
            "address-review" => Some(("icons/chat.svg", tr!("suggestions.address_review"))),
            "fix-ci" => Some(("icons/chat.svg", tr!("suggestions.fix_ci"))),
            canned => {
                let label = suggested_action_title(canned)?;
                Some(("icons/chat.svg", label))
            }
        }
    }

    fn stored_action_suggestion(&self, session: &AgentSession) -> Option<&ActionSuggestion> {
        self.action_suggestion.as_ref().filter(|suggestion| {
            suggestion.session_id == session.id
                && (suggestion.action != "land" || !self.session_is_landing(session))
        })
    }

    fn preemptive_suggestion(&self, session: &AgentSession) -> Option<&ActionSuggestion> {
        self.stored_action_suggestion(session)
            .filter(|suggestion| suggestion.is_preemptive())
    }

    fn has_preemptive_suggestion(&self, session_id: Uuid) -> bool {
        self.action_suggestion.as_ref().is_some_and(|suggestion| {
            suggestion.session_id == session_id && suggestion.is_preemptive()
        })
    }

    /// Pull eligibility comes from the current daemon snapshot.
    fn regular_action_suggestion(&self, session: &AgentSession) -> Option<ActionSuggestion> {
        let stored = self.stored_action_suggestion(session);
        if !self.state.action_predictions_enabled
            || self.state.disabled_suggested_actions.contains("sync")
            || !action_predictions_apply(session)
            || session.is_busy()
            || session.active_turn_id().is_some()
            || self.git_panel_operation.is_some()
            || self.branch_operation_pending
        {
            return stored.cloned();
        }
        let can_pull = self
            .workspace_path_for_session(session)
            .and_then(|workspace| self.branch_snapshots.peek(workspace))
            .is_some_and(
                |snapshot| matches!(snapshot.as_ref(), Ok(Some(snapshot)) if snapshot.can_pull),
            );
        if !can_pull {
            return stored.cloned();
        }
        Some(ActionSuggestion {
            prediction_id: None,
            session_id: session.id,
            turn_id: None,
            action: "sync",
            base: None,
            preempts_status: false,
        })
    }

    /// Resolve visibility, rendering and activation from the same cached
    /// state. This path never starts a Git query.
    fn displayed_suggestion(&self) -> Option<DisplayedSuggestion> {
        let session = self.composer_session()?;
        // Boss Chat can take a new request even while other work is running.
        if let Some(key) = self.boss_chat_key_for(session) {
            if !self.state.action_predictions_enabled
                || self.state.disabled_suggested_actions.contains("whats-next")
                || self.boss_ui.reply_drafts.contains_key(&key)
            {
                return None;
            }
            return Some(DisplayedSuggestion::Action(ActionSuggestion {
                prediction_id: None,
                session_id: session.id,
                turn_id: None,
                action: "boss-whats-next",
                base: None,
                preempts_status: false,
            }));
        }
        if let Some(follow_up) = self
            .git_panel_operation
            .as_ref()
            .and_then(|op| op.archive_follow_up)
            .filter(|follow_up| follow_up.session_id == session.id)
        {
            return Some(DisplayedSuggestion::Action(ActionSuggestion {
                prediction_id: None,
                session_id: session.id,
                turn_id: None,
                action: match follow_up.state {
                    push_base::PushArchive::Waiting => "archive-after-push",
                    push_base::PushArchive::Queued => "cancel-queued-archive",
                    push_base::PushArchive::Ready | push_base::PushArchive::Hidden(_) => "archive",
                },
                base: None,
                preempts_status: true,
            }));
        }
        if let Some(suggestion) = self.preemptive_suggestion(session) {
            return self
                .suggestion_parts(suggestion.action)
                .map(|_| DisplayedSuggestion::Action(suggestion.clone()));
        }
        if session.active_turn_id().is_some() {
            return None;
        }
        if let Some(turn) = session.turns.last()
            && let Some(actions) = self.turn_status_suggestions.get(&turn.id)
        {
            if self.state.status_markers_enabled
                && turn.status == TurnStatus::Completed
                && let Some(action) = status_markers::enabled_status_suggestions(
                    actions,
                    &self.state.disabled_suggested_actions,
                )
                .next()
            {
                return Some(DisplayedSuggestion::Status(turn.id, action.clone()));
            }
            // The status verdict owns the ordinary prediction slot even
            // when it has no enabled chip. Land can fill the empty row.
        } else if let Some(suggestion) = self.regular_action_suggestion(session)
            && self.suggestion_parts(suggestion.action).is_some()
        {
            return Some(DisplayedSuggestion::Action(suggestion));
        }
        self.turn_land_suggestion(session)
            .map(DisplayedSuggestion::Action)
    }

    pub(super) fn action_suggestion_row_visible(&self, cx: &App) -> bool {
        self.composer_is_empty(cx) && self.displayed_suggestion().is_some()
    }

    /// Suggested actions sit in the composer's accessory row and wrap before
    /// the composer controls when the available width is narrow.
    pub(super) fn render_action_suggestion(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.composer_is_empty(cx) {
            return None;
        }
        // The scratchpad owns the lane's airspace while it is up — its
        // control row anchors where these chips would float. Press to
        // Talk's chrome owns the same slot while an indicator, bubble,
        // or outcome is up.
        if self.voice_scratchpad_visible() || self.main_composer_press_to_talk_claimed() {
            return None;
        }
        let session = self.composer_session()?;
        let suggestion = match self.displayed_suggestion()? {
            DisplayedSuggestion::Status(_, _) => return self.render_status_suggestion(window, cx),
            DisplayedSuggestion::Action(suggestion) => suggestion,
        };
        let (icon_path, label) = self.suggestion_parts(suggestion.action)?;
        // ⌘⏎ fires the chip while the composer is empty — advertise the
        // chord exactly when it is bound, resolved as if the field were
        // focused (the binding lives on the TextInput context).
        let shortcut_label = if self.composer_is_empty(cx)
            && !self.plan_approval_suggestion_available(session)
        {
            ShortcutHint::action_in(&crate::input::SubmitSteer, &self.composer_focus(cx))
                .resolve(window, cx)
        } else {
            None
        };
        let tooltip = label.clone();
        let display_label = visible_suggestion_label(&label);
        let theme = Theme::current(cx);
        // The turn's verdict pill leads the row while the footer holding its
        // inline copy sits below the fold — the standalone transcript float
        // yields to this row, so the two never occupy the same slot.
        let marker_pill =
            self.floating_status_marker_pill(self.active_transcript_rows(), &theme, cx);
        let click_suggestion = suggestion.clone();
        let keyboard_suggestion = suggestion.clone();
        Some(
            div()
                .min_w_0()
                .max_w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(marker_pill)
                .child(
                    div()
                        .id("action-suggestion")
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .h(px(24.0))
                        .max_w_full()
                        .px(px(9.0))
                        .rounded(px(8.0))
                        .border(hairline())
                        .border_color(theme.border_subtle)
                        .bg(theme.raised)
                        .cursor_default()
                        .track_focus(&self.action_suggestion_focus)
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
                                .when_some(shortcut_label, |row, label| {
                                    row.child(
                                        div()
                                            .flex_none()
                                            .text_size(sp(11.0))
                                            .text_color(theme.text_tertiary)
                                            .child(label),
                                    )
                                }),
                        )
                        .tooltip(Tooltip::text(tooltip))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.accept_action_suggestion(&click_suggestion, window, cx);
                        }))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                this.accept_action_suggestion(&keyboard_suggestion, window, cx);
                                cx.stop_propagation();
                            }
                        })),
                )
                // A pending plan approval and a voicing briefing's
                // pause/resume trail the row using the same chip shell.
                .children(self.plan_approval_chip(window, &theme, cx)),
        )
    }

    /// Run the suggestion: mark the prediction adopted for the resolution
    /// log, then dispatch the same way the action's own affordance does —
    /// a canned prompt submits through the composer path, a Git action
    /// through the panel's op machinery.
    fn accept_action_suggestion(
        &mut self,
        expected: &ActionSuggestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.composer_is_empty(cx) {
            return;
        }
        let Some(DisplayedSuggestion::Action(suggestion)) = self.displayed_suggestion() else {
            return;
        };
        // A refresh or selection change must never turn a queued click or
        // shortcut into a different action than the one the user saw.
        if &suggestion != expected {
            return;
        }
        if suggestion.action == "boss-whats-next" {
            self.submit_canned_prompt_to(
                suggestion.session_id,
                suggestion.action,
                tr!("boss.whats_next_prompt"),
                cx,
            );
            return;
        }
        if let Some(prediction) = self
            .pending_action_predictions
            .iter_mut()
            .find(|prediction| Some(prediction.id) == suggestion.prediction_id)
        {
            prediction.adopted = true;
        }
        match suggestion_dispatch(suggestion.action) {
            Some(SuggestionDispatch::Prompt(id)) => {
                if let Some(prompt) = suggested_prompt(id, &self.state.suggested_prompts) {
                    self.submit_canned_prompt_to(suggestion.session_id, id, prompt, cx);
                }
            }
            Some(SuggestionDispatch::Commit) => self.open_commit_dialog(window, cx),
            Some(SuggestionDispatch::Land) => self.land_composer_session(PullStrategy::Rebase, cx),
            Some(SuggestionDispatch::PushBase) => {
                let Some(base) = suggestion.base else {
                    return;
                };
                let workspace = self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == suggestion.session_id)
                    .and_then(|session| {
                        self.workspace_path_for_session(session)
                            .map(Path::to_path_buf)
                    });
                if let Some(workspace) = workspace {
                    self.start_push_base(workspace, base, cx);
                }
            }
            Some(SuggestionDispatch::Archive) => {
                self.archive_session(suggestion.session_id, window, cx);
            }
            Some(SuggestionDispatch::ToggleQueuedArchive) => {
                if let Some(op) = self.git_panel_operation.as_mut()
                    && let Some(follow_up) = op.archive_follow_up.as_mut()
                    && follow_up.session_id == suggestion.session_id
                {
                    follow_up.state = match follow_up.state {
                        push_base::PushArchive::Waiting => push_base::PushArchive::Queued,
                        push_base::PushArchive::Queued => push_base::PushArchive::Waiting,
                        _ => return,
                    };
                    cx.notify();
                }
            }
            Some(dispatch) => {
                let workspace = self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == suggestion.session_id)
                    .and_then(|session| {
                        self.workspace_path_for_session(session)
                            .map(Path::to_path_buf)
                    });
                if let Some(workspace) = workspace {
                    match dispatch {
                        SuggestionDispatch::Push => self.start_workspace_push_with_follow_up(
                            workspace,
                            Some(suggestion.session_id),
                            cx,
                        ),
                        SuggestionDispatch::Sync => {
                            self.start_workspace_pull_changes(workspace, cx)
                        }
                        _ => {}
                    }
                }
            }
            None => {}
        }
    }

    pub(super) fn suggested_action_shortcut(
        &mut self,
        _: &crate::input::SubmitSteer,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.big_picture.is_open()
            || !self.composer_is_empty(cx)
            || !self.accept_displayed_suggestion(cx)
        {
            cx.propagate();
        }
    }

    /// ⌘⏎ on an empty composer fires whatever the suggestion lane is
    /// showing, with the same layering `render_action_suggestion` draws —
    /// with one precedence: a pending plan approval owns the chord
    /// outright, since a planning session's meaningful action is the plan
    /// flow's review or approval chip whatever else the lane is showing. Otherwise a
    /// deterministic Git follow-up wins first; a settled turn's status row
    /// claims the slot after that and its leftmost chip is the one the
    /// chord hits. Land can fill an otherwise empty row. Returns whether a suggestion fired —
    /// `false` means the keystroke falls through to its usual empty-draft
    /// meaning.
    ///
    /// Dispatch defers a tick: the caller is a `ComposerEvent` subscription
    /// that already holds this entity mutably, and the accept paths need a
    /// `&mut Window` besides — both resolve once the notification returns.
    pub(super) fn accept_displayed_suggestion(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.composer_is_empty(cx) {
            return false;
        }
        let approval_session = self
            .composer_session()
            .filter(|session| self.plan_approval_suggestion_available(session))
            .map(|session| (session.id, self.planning_session_reviewed(session)));
        let displayed = self.displayed_suggestion();
        if approval_session.is_none() && displayed.is_none() {
            return false;
        }
        let waku = cx.entity();
        let window_handle = self.window_handle;
        cx.defer(move |cx| {
            let _ = window_handle.update(cx, move |_, window, cx| {
                let _ = waku.update(cx, |this, cx| {
                    if let Some((session_id, reviewed)) = approval_session {
                        this.request_plan_finalization(session_id, reviewed, cx);
                        return;
                    }
                    match &displayed {
                        Some(DisplayedSuggestion::Status(turn_id, action)) => {
                            this.accept_status_suggestion(*turn_id, action, cx);
                        }
                        Some(DisplayedSuggestion::Action(suggestion)) => {
                            this.accept_action_suggestion(suggestion, window, cx);
                        }
                        None => {}
                    }
                });
            });
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use waku_protocol::model::{
        ActivityItem, ActivityKind, AgentTurn, Checkpoint, CheckpointFile, CheckpointStatus,
        ProviderKind, SessionPlanning, TranscriptBlock, TurnStatus,
    };

    use super::*;

    fn session_with_turn(checkpoint: Option<Checkpoint>) -> (AgentSession, Uuid) {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        let turn_id = Uuid::new_v4();
        session.turns.push(AgentTurn {
            id: turn_id,
            turn_count: 1,
            status: TurnStatus::Completed,
            provider_turn_started: true,
            provider_started_at: None,
            provider_resume_at: None,
            interruption: None,
            started_at: 1,
            completed_at: Some(2),
            checkpoint,
        });
        (session, turn_id)
    }

    fn candidate_ids(session: &AgentSession, turn_id: Uuid) -> Vec<&'static str> {
        next_action_candidates(session, turn_id, true)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    fn open_pr_prediction(candidates: &[&str]) -> PendingActionPrediction {
        PendingActionPrediction {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            predicted: "open-pr".to_owned(),
            candidates: candidates.iter().map(|id| id.to_string()).collect(),
            adopted: false,
        }
    }

    #[test]
    fn canned_prompt_ids_match_the_submitted_text() {
        let defaults = BTreeMap::new();
        assert_eq!(
            canned_prompt_id("Run the tests", &defaults),
            Some("run-tests")
        );
        assert_eq!(
            canned_prompt_id("  continue  ", &defaults),
            Some("keep-going")
        );
        assert_eq!(
            canned_prompt_id("CONTINUE", &defaults),
            Some("keep-going")
        );
        assert_eq!(canned_prompt_id("run the tests please", &defaults), None);
        assert_eq!(canned_prompt_id("", &defaults), None);
        assert_eq!(canned_prompt_id("Do that", &defaults), Some("do-that"));

        let overrides = BTreeMap::from([("run-tests".to_owned(), "Run focused tests".to_owned())]);
        assert_eq!(
            suggested_prompt("run-tests", &overrides).as_deref(),
            Some("Run focused tests")
        );
        assert_eq!(
            canned_prompt_id("run focused tests", &overrides),
            Some("run-tests")
        );
        assert_eq!(canned_prompt_id("Run the tests", &overrides), None);
    }

    #[test]
    fn suggested_action_prompt_includes_only_target_employee_context() {
        let action = "Run the focused tests".to_owned();
        assert_eq!(
            include_employee_context(action.clone(), Some(("Ada", "Reviewer"))),
            "Employee: Ada (Reviewer)\n\nRun the focused tests"
        );
        assert_eq!(include_employee_context(action.clone(), None), action);
    }

    #[test]
    fn a_turn_without_changes_offers_no_work_candidates() {
        let (session, turn_id) = session_with_turn(None);
        let ids = candidate_ids(&session, turn_id);
        for gated in [
            "run-tests",
            "commit-changes",
            "add-tests",
            "review-changes",
            "open-pr",
            "commit",
            "push",
            "revert",
            "fix-errors",
            // The status row owns continuation — see `next_action_candidates`.
            "keep-going",
        ] {
            assert!(!ids.contains(&gated), "unexpected candidate: {gated}");
        }
        for always in [
            "do-that",
            "whats-next",
            "archive",
            "new-task",
            "new-worktree",
            "new-prompt",
        ] {
            assert!(ids.contains(&always), "missing candidate: {always}");
        }
        // No tracked phase — the plan approval prompt stays out.
        assert!(!ids.contains(&"implement-plan"));
    }

    #[test]
    fn planning_sessions_take_no_action_predictions() {
        let (mut session, _) = session_with_turn(None);
        assert!(action_predictions_apply(&session));
        session.planning = Some(SessionPlanning {
            plan_file: "plans/auth.md".into(),
            idea: "Auth".into(),
            label: waku_client::WireTranslation::new("boss.planning_label", []),
            finalized_at: None,
        });
        assert!(!action_predictions_apply(&session));
    }

    #[test]
    fn a_planning_phase_turn_offers_implement_plan() {
        let (mut session, turn_id) = session_with_turn(None);
        assert!(!candidate_ids(&session, turn_id).contains(&"implement-plan"));
        session.phase = Some(SessionPhase::Planning);
        assert!(candidate_ids(&session, turn_id).contains(&"implement-plan"));
        session.phase = Some(SessionPhase::Executing);
        assert!(!candidate_ids(&session, turn_id).contains(&"implement-plan"));
    }

    #[test]
    fn a_turn_with_changes_offers_the_work_candidates() {
        let (session, turn_id) = session_with_turn(Some(Checkpoint {
            turn_count: 1,
            git_ref: "refs/waku/checkpoint".to_owned(),
            status: CheckpointStatus::Ready,
            files: vec![CheckpointFile {
                path: "src/lib.rs".to_owned(),
                additions: 3,
                deletions: 1,
            }],
            additions: 3,
            deletions: 1,
            created_at: 1,
        }));
        let ids = candidate_ids(&session, turn_id);
        for expected in [
            "run-tests",
            "commit-changes",
            "open-pr",
            "commit",
            "push",
            "revert",
        ] {
            assert!(ids.contains(&expected), "missing candidate: {expected}");
        }
    }

    #[test]
    fn an_unviable_open_pr_is_not_offered() {
        let (session, turn_id) = session_with_turn(Some(Checkpoint {
            turn_count: 1,
            git_ref: "refs/waku/checkpoint".to_owned(),
            status: CheckpointStatus::Ready,
            files: vec![CheckpointFile {
                path: "src/lib.rs".to_owned(),
                additions: 3,
                deletions: 1,
            }],
            additions: 3,
            deletions: 1,
            created_at: 1,
        }));
        let ids: Vec<&'static str> = next_action_candidates(&session, turn_id, false)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert!(!ids.contains(&"open-pr"));
        assert!(ids.contains(&"push"));
    }

    #[test]
    fn only_a_checkout_on_the_remotes_default_counts_as_default() {
        let snapshot = |current: Option<&str>, remote_default: Option<&str>| BranchSnapshot {
            repository: PathBuf::from("/repo"),
            current: current.map(str::to_owned),
            detached_head: None,
            default_branch: None,
            remote_default: remote_default.map(str::to_owned),
            origin_url: None,
            upstream: None,
            branches: Vec::new(),
            additions: 0,
            deletions: 0,
            can_pull: false,
        };
        assert!(checkout_on_default_branch(&snapshot(
            Some("main"),
            Some("main")
        )));
        assert!(!checkout_on_default_branch(&snapshot(
            Some("feature"),
            Some("main")
        )));
        // A display fallback that set `default_branch` to `current` must
        // not read as the default — the remote's was never resolved.
        assert!(!checkout_on_default_branch(&snapshot(Some("main"), None)));
        // Detached HEAD has no branch to compare.
        assert!(!checkout_on_default_branch(&snapshot(None, Some("main"))));
    }

    #[test]
    fn landing_moots_a_pending_open_pr() {
        let prediction = open_pr_prediction(&["open-pr", "land", "push"]);
        assert_eq!(prediction_outcome(&prediction, "land", false), Some("miss"));
        // Other actions leave the window open; the prompt send still ends it.
        assert_eq!(prediction_outcome(&prediction, "push", false), None);
        assert_eq!(prediction_outcome(&prediction, "push", true), Some("miss"));
        assert_eq!(
            prediction_outcome(&prediction, "open-pr", false),
            Some("hit")
        );
    }

    #[test]
    fn a_failed_activity_offers_fix_errors() {
        let (mut session, turn_id) = session_with_turn(None);
        let mut activity = ActivityItem::new(None, ActivityKind::Command, "cargo test", None, true);
        activity.failed = true;
        session.transcript_blocks.push(TranscriptBlock {
            after_message: 0,
            turn_id: Some(turn_id),
            activities: vec![activity],
        });
        assert!(candidate_ids(&session, turn_id).contains(&"fix-errors"));
    }

    #[test]
    fn the_suggestion_gate_wants_confidence_margin_and_an_actionable_pick() {
        let probabilities = |picks: &[(&str, f64)]| {
            picks
                .iter()
                .map(|(id, p)| (id.to_string(), *p))
                .collect::<BTreeMap<_, _>>()
        };
        // Confident, committed, and actionable — renders.
        let p = probabilities(&[("run-tests", 0.6), ("new-prompt", 0.4)]);
        assert_eq!(gated_suggestion("run-tests", &p, false), Some("run-tests"));
        // Confident but committed to a non-renderable pick — nothing.
        let p = probabilities(&[("archive", 0.8), ("run-tests", 0.2)]);
        assert_eq!(gated_suggestion("archive", &p, false), None);
        // Actionable but under the probability floor — nothing.
        let p = probabilities(&[("run-tests", 0.4), ("new-prompt", 0.6)]);
        assert_eq!(gated_suggestion("run-tests", &p, false), None);
        // Actionable and confident but too close to the runner-up.
        let p = probabilities(&[("run-tests", 0.55), ("commit", 0.45)]);
        assert_eq!(gated_suggestion("run-tests", &p, false), None);
    }

    #[test]
    fn move_fast_relaxes_the_gate_for_momentum_picks_only() {
        let probabilities = |picks: &[(&str, f64)]| {
            picks
                .iter()
                .map(|(id, p)| (id.to_string(), *p))
                .collect::<BTreeMap<_, _>>()
        };
        // Under the standard floor but ahead of the pack — renders only
        // with the mode on.
        let p = probabilities(&[("land", 0.4), ("new-prompt", 0.3), ("archive", 0.3)]);
        assert_eq!(gated_suggestion("land", &p, false), None);
        assert_eq!(gated_suggestion("land", &p, true), Some("land"));
        // The relaxed margin commits on a closer race.
        let p = probabilities(&[("push", 0.55), ("commit", 0.45)]);
        assert_eq!(gated_suggestion("push", &p, false), None);
        assert_eq!(gated_suggestion("push", &p, true), Some("push"));
        // Cautious picks keep the standard bar even in the mode.
        let p = probabilities(&[("review-changes", 0.4), ("new-prompt", 0.3)]);
        assert_eq!(gated_suggestion("review-changes", &p, true), None);
        // A non-renderable pick stays silent whatever the mode.
        let p = probabilities(&[("archive", 0.8), ("land", 0.2)]);
        assert_eq!(gated_suggestion("archive", &p, true), None);
        // The relaxed floor still wants a real plurality.
        let p = probabilities(&[("land", 0.3), ("new-prompt", 0.3), ("archive", 0.4)]);
        assert_eq!(gated_suggestion("land", &p, true), None);
    }

    #[test]
    fn every_renderable_suggestion_has_a_dispatch() {
        for action in ACTIONABLE_SUGGESTIONS {
            assert!(suggestion_dispatch(action).is_some(), "{action}");
        }
    }

    #[test]
    fn land_candidate_tracks_new_commits_after_a_previous_landing() {
        let (mut session, turn_id) = session_with_turn(None);
        session.workspace = SessionWorkspace::Worktree {
            path: PathBuf::from("/tmp/worktree"),
            name: "worktree".to_owned(),
            branch: None,
            base_branch: None,
            adopted_by: None,
            borrowed: false,
        };
        session.landed_at = Some(1);
        let land_offered = |ahead| {
            let mut questions =
                action_prediction_questions(next_action_candidates(&session, turn_id, true), false);
            let mut state = json!({});
            apply_unlanded_commits(&mut state, &mut questions, ahead);
            assert_eq!(state["unlandedCommits"], json!(ahead));
            matches!(&questions["nextAction"], EvalQuestion::Choice { criteria, .. }
                if criteria.contains_key("land"))
        };
        assert!(!land_offered(0));
        assert!(land_offered(1));
    }

    #[test]
    fn automatic_actions_require_an_explicit_opt_in_and_at_least_80_percent() {
        let mut thresholds = BTreeMap::new();
        assert!(!automatic_action_allowed("run-tests", 1.0, &thresholds));
        thresholds.insert("run-tests".to_owned(), 70);
        assert!(!automatic_action_allowed("run-tests", 0.799, &thresholds));
        assert!(automatic_action_allowed("run-tests", 0.80, &thresholds));
        thresholds.insert("run-tests".to_owned(), 99);
        assert!(!automatic_action_allowed("run-tests", 0.98, &thresholds));
        assert!(automatic_action_allowed("run-tests", 0.99, &thresholds));
        // A legacy persisted threshold must never auto-run Pull changes.
        thresholds.insert("sync".to_owned(), 80);
        assert!(!automatic_action_allowed("sync", 1.0, &thresholds));
        thresholds.insert("commit".to_owned(), 95);
        assert!(!automatic_action_allowed("commit", 1.0, &thresholds));
    }
}
