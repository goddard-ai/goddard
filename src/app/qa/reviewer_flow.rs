//! Desktop presentation of a durable Guided QA review.
use std::collections::HashMap;
use std::rc::Rc;

use uuid::Uuid;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ReviewScope {
    pub session: Uuid,
    pub revision: String,
    pub manifest: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CheckKey {
    pub id: String,
    pub version: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Attempt {
    pub id: Uuid,
    pub check: CheckKey,
}

#[derive(Clone)]
pub(super) struct Check {
    pub key: CheckKey,
    pub group: String,
    pub title: String,
    pub instruction: String,
    pub has_report: bool,
    pub has_draft: bool,
    pub state: CheckState,
    pub result_detail: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StartKind {
    Start,
    Resume,
    Restart,
}

impl StartKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "Start check",
            Self::Resume => "Resume check",
            Self::Restart => "Restart check",
        }
    }
}

#[derive(Clone)]
pub(super) enum CheckState {
    Runnable(StartKind),
    Deferred(String),
    Blocked(String),
    SetupBlocked(String),
    NeedsRepair(String),
    Passed,
    ProvisionalPass,
}

impl CheckState {
    pub fn start_kind(&self) -> Option<StartKind> {
        match self {
            Self::Runnable(kind) => Some(*kind),
            _ => None,
        }
    }

    pub fn unresolved_reason(&self) -> Option<&str> {
        match self {
            Self::Deferred(reason)
            | Self::Blocked(reason)
            | Self::SetupBlocked(reason)
            | Self::NeedsRepair(reason) => Some(reason),
            Self::Runnable(_) => Some("Check still needs review"),
            Self::ProvisionalPass => Some("Pass is awaiting finalization"),
            Self::Passed => None,
        }
    }
}

/// Published only after the authority has verified the candidate and destination.
/// The controller must revalidate this exact pair and ready tip on activation.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Promotion {
    pub destination: String,
    pub proof: String,
}

pub(super) struct Snapshot {
    pub scope: ReviewScope,
    pub checks: Rc<[Check]>,
    pub phase: Phase,
    pub notice: Option<String>,
    pub destination: String,
    pub promotion: Option<Promotion>,
    pub ready_base: Option<String>,
    pub ref_outcomes: Vec<String>,
    pub can_refresh: bool,
}

pub(super) enum Phase {
    Loading,
    Checklist,
    Preparing(Attempt),
    ManualSetup(Attempt),
    Guidance(Attempt, String),
    Decide(Attempt),
    PreparationFailed {
        attempt: Attempt,
        reason: String,
        can_verify_manual_setup: bool,
    },
    Report(Attempt),
    Undo(Attempt),
    Results,
    Recovery {
        reason: String,
        retryable: bool,
    },
    Promoting(String),
    PromotionRecovery {
        operation: Uuid,
        reason: String,
        can_review_again: bool,
    },
    Verified {
        receipt: String,
        newer_commits: bool,
        cleanup_pending: bool,
    },
}

#[derive(Clone, Copy)]
pub(super) enum Update {
    Snapshot,
    Settled,
    Restored,
    DoneFinalized(Uuid),
    ReportLinked(Uuid),
    Deferred,
}

#[derive(PartialEq, Eq, Debug)]
pub(super) enum Landing {
    Snapshot,
    Checklist,
    Results,
    Select(usize),
    Prepare(usize),
}

pub(super) fn landing(
    previous: &Snapshot,
    next: &Snapshot,
    update: Update,
    foreground: bool,
) -> Landing {
    // Callers supply an operation update only after the new state is durable.
    // A background or duplicate completion cannot start a target.
    let completed = match (&previous.phase, update) {
        (Phase::Undo(attempt), Update::DoneFinalized(id))
        | (Phase::Report(attempt), Update::ReportLinked(id))
            if attempt.id == id =>
        {
            Some(attempt)
        }
        _ => None,
    };
    if matches!(update, Update::Restored) && matches!(next.phase, Phase::Checklist | Phase::Results)
    {
        return Landing::Checklist;
    }
    if !matches!(next.phase, Phase::Checklist) || previous.scope != next.scope {
        return Landing::Snapshot;
    }
    if matches!(previous.phase, Phase::Results) {
        return Landing::Results;
    }
    if matches!(update, Update::Deferred) {
        return first_runnable(&next.checks).map_or(Landing::Results, Landing::Select);
    }
    if next.scope.manifest.is_none() {
        return Landing::Snapshot;
    }
    let Some(completed) = completed else {
        return Landing::Snapshot;
    };
    let Some(check) = next
        .checks
        .iter()
        .find(|check| check.key == completed.check)
    else {
        return Landing::Snapshot;
    };
    if !matches!(
        (&check.state, update),
        (CheckState::Passed, Update::DoneFinalized(_))
            | (CheckState::NeedsRepair(_), Update::ReportLinked(_))
    ) {
        return Landing::Snapshot;
    }
    match first_runnable(&next.checks) {
        None => Landing::Results,
        Some(index) if foreground => Landing::Prepare(index),
        Some(_) => Landing::Snapshot,
    }
}

/// Queue headings follow the first occurrence of a group. Within a group,
/// checks retain their manifest order even when a completed row is hidden.
fn first_runnable(checks: &[Check]) -> Option<usize> {
    let mut groups = HashMap::new();
    checks
        .iter()
        .enumerate()
        .filter_map(|(index, check)| {
            let group = *groups.entry(check.group.as_str()).or_insert(index);
            check.state.start_kind().map(|_| (group, index))
        })
        .min()
        .map(|(_, index)| index)
}

pub(super) fn all_checks_passed(checks: &[Check]) -> bool {
    checks
        .iter()
        .all(|check| matches!(check.state, CheckState::Passed))
}

#[derive(Clone, Copy)]
pub(super) enum MoveSelection {
    Previous,
    Next,
    First,
    Last,
}

pub(super) fn move_selection(
    ordered_rows: &[usize],
    selected: Option<usize>,
    movement: MoveSelection,
) -> Option<usize> {
    let last = ordered_rows.len().checked_sub(1)?;
    let position = selected.and_then(|index| ordered_rows.iter().position(|&row| row == index));
    let next = match movement {
        MoveSelection::First => 0,
        MoveSelection::Last => last,
        MoveSelection::Previous => position.map_or(last, |index| index.saturating_sub(1)),
        MoveSelection::Next => position.map_or(0, |index| (index + 1).min(last)),
    };
    ordered_rows.get(next).copied()
}

pub(super) fn entry_label(
    saved: bool,
    legacy: bool,
    progress: Option<(usize, usize)>,
    verified_results: bool,
    setup_needed: bool,
    availability: Option<Option<usize>>,
) -> Option<String> {
    let label = if legacy {
        "Close previous QA session".into()
    } else if saved {
        if verified_results {
            "View QA results".into()
        } else if let Some((passed, total)) = progress {
            format!("Resume QA ({passed}/{total})")
        } else {
            "Resume QA".into()
        }
    } else if availability == Some(None) {
        return None;
    } else if setup_needed {
        "Set up QA".into()
    } else if let Some(Some(count @ 1..)) = availability {
        format!("Start QA ({count})")
    } else {
        "Start QA".into()
    };
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(id: &str, state: CheckState) -> Check {
        Check {
            key: CheckKey {
                id: id.into(),
                version: 1,
            },
            group: "Projects".into(),
            title: id.into(),
            has_report: false,
            has_draft: false,
            instruction: String::new(),
            state,
            result_detail: None,
        }
    }

    fn snapshot(phase: Phase, checks: Vec<Check>) -> Snapshot {
        Snapshot {
            scope: ReviewScope {
                session: Uuid::nil(),
                revision: "tested".into(),
                manifest: Some("loaded checklist".into()),
            },
            checks: checks.into(),
            phase,
            notice: None,
            destination: "local ready".into(),
            promotion: None,
            ready_base: None,
            ref_outcomes: Vec::new(),
            can_refresh: false,
        }
    }

    #[test]
    fn foreground_completion_prepares_first_runnable_after_durable_result() {
        let done = check("checked", CheckState::Passed);
        let attempt = Attempt {
            id: Uuid::nil(),
            check: done.key.clone(),
        };
        let previous = snapshot(Phase::Undo(attempt.clone()), vec![]);
        let next = snapshot(
            Phase::Checklist,
            vec![
                done,
                check("dependent", CheckState::Blocked("Needs repair".into())),
                check("next", CheckState::Runnable(StartKind::Start)),
            ],
        );
        assert_eq!(
            landing(&previous, &next, Update::DoneFinalized(attempt.id), true),
            Landing::Prepare(2)
        );
        assert_eq!(
            landing(&previous, &next, Update::DoneFinalized(attempt.id), false),
            Landing::Snapshot
        );
        assert_eq!(
            landing(&next, &next, Update::DoneFinalized(attempt.id), true),
            Landing::Snapshot
        );
        assert_eq!(
            landing(&previous, &next, Update::Restored, true),
            Landing::Checklist
        );
        assert_eq!(
            landing(&previous, &next, Update::Deferred, true),
            Landing::Select(2)
        );
    }

    #[test]
    fn a_stale_finalization_cannot_start_a_check_on_a_refreshed_candidate() {
        let done = check("checked", CheckState::Passed);
        let attempt = Attempt {
            id: Uuid::nil(),
            check: done.key.clone(),
        };
        let previous = snapshot(Phase::Undo(attempt.clone()), vec![]);
        let mut next = snapshot(
            Phase::Checklist,
            vec![done, check("next", CheckState::Runnable(StartKind::Start))],
        );
        next.scope.revision = "refreshed".into();
        assert_eq!(
            landing(&previous, &next, Update::DoneFinalized(attempt.id), true),
            Landing::Snapshot
        );
    }

    #[test]
    fn a_progress_poll_preserves_results_but_ordinary_restore_uses_the_checklist() {
        let previous = snapshot(Phase::Results, vec![]);
        let next = snapshot(Phase::Checklist, vec![]);
        assert_eq!(
            landing(&previous, &next, Update::Snapshot, true),
            Landing::Results
        );
        assert_eq!(
            landing(&previous, &next, Update::Restored, true),
            Landing::Checklist
        );
    }

    #[test]
    fn provisional_pass_is_not_a_finalized_check() {
        assert!(!all_checks_passed(&[check(
            "provisional",
            CheckState::ProvisionalPass
        )]));
        assert!(all_checks_passed(&[check("passed", CheckState::Passed)]));
    }

    #[test]
    fn auto_advance_uses_group_order_even_when_the_first_group_has_completed_rows() {
        let mut other_group = check("other", CheckState::Runnable(StartKind::Start));
        other_group.group = "Tasks".into();
        let checks = [
            check("done", CheckState::Passed),
            other_group,
            check("next", CheckState::Runnable(StartKind::Start)),
        ];
        assert_eq!(first_runnable(&checks), Some(2));
    }

    #[test]
    fn report_waits_for_linkage_and_later_never_prepares() {
        let reported = check("reported", CheckState::NeedsRepair("Report linked".into()));
        let attempt = Attempt {
            id: Uuid::nil(),
            check: reported.key.clone(),
        };
        let previous = snapshot(Phase::Report(attempt.clone()), vec![]);
        let next = snapshot(Phase::Checklist, vec![reported]);
        assert_eq!(
            landing(&previous, &next, Update::Snapshot, true),
            Landing::Snapshot
        );
        assert_eq!(
            landing(&previous, &next, Update::ReportLinked(attempt.id), true),
            Landing::Results
        );
        assert_eq!(
            landing(&previous, &next, Update::Deferred, true),
            Landing::Results
        );
    }

    #[test]
    fn navigation_uses_visible_order_with_no_initial_selection() {
        assert_eq!(move_selection(&[2, 0], None, MoveSelection::Next), Some(2));
        assert_eq!(
            move_selection(&[2, 0], Some(2), MoveSelection::Next),
            Some(0)
        );
        assert_eq!(
            move_selection(&[2, 0], Some(2), MoveSelection::Previous),
            Some(2)
        );
        assert_eq!(move_selection(&[], None, MoveSelection::Last), None);
    }

    #[test]
    fn entry_prefers_saved_state_and_requires_results_authority() {
        assert_eq!(
            entry_label(false, false, None, false, true, Some(None)),
            None
        );
        assert_eq!(
            entry_label(false, false, None, false, false, Some(Some(0))).as_deref(),
            Some("Start QA")
        );
        assert_eq!(
            entry_label(true, false, Some((0, 0)), false, false, None).as_deref(),
            Some("Resume QA (0/0)")
        );
        assert_eq!(
            entry_label(true, false, Some((1, 1)), true, false, Some(None)).as_deref(),
            Some("View QA results")
        );
    }
}
