use super::*;
use uuid::Uuid;
use waku_protocol::boss::{Assignment, BossEmployee, EmployeeGoal, SummonTicket};
use waku_protocol::model::ProviderKind;

/// A service with a boss session and helpers for admitted employees —
/// the daemon's summon path splits admission, employee record, and
/// finisher designation the same way.
pub(super) fn outcome_fixture(root: &std::path::Path) -> (BossService, Uuid) {
    let service = BossService::open(root.to_path_buf()).unwrap();
    let boss = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            Ok(())
        })
        .unwrap();
    (service, boss)
}

pub(super) fn admit(
    service: &BossService,
    boss: Uuid,
    title: &str,
    assignment: Option<Assignment>,
) -> BossEmployee {
    let mut employee = service
        .prepare_employee(
            boss,
            Some(service.document().personas[0].id),
            title.into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    employee.assignment = assignment;
    service
        .update(|state| {
            state.employees.push(employee.clone());
            Ok(())
        })
        .unwrap();
    employee
}

/// A ticket stamped for the summon path — outcome linkage rides the
/// ticket like the daemon's dispatch does.
pub(crate) fn test_ticket(outcome_id: Option<Uuid>) -> SummonTicket {
    SummonTicket {
        local_write_approved: None,
        checks: Vec::new(),
        sequence: 0,
        generation: 1,
        provider: ProviderKind::Codex,
        model: "gpt-5.5".into(),
        reasoning_effort: None,
        service_tier: None,
        prompt: "do it".into(),
        project: "/tmp".into(),
        workspace: None,
        base_branch: None,
        adopt_worktree: None,
        resources: waku_protocol::resources::ResourceSet::default(),
        allow_burst: false,
        human_interaction: false,
        force_start: false,
        composer_receipts: Vec::new(),
        assistant_prompt: None,
        internal_research: false,
        assistant_full_access: None,
        pending_prompts: Vec::new(),
        transferred_prompt_ids: Vec::new(),
        group_id: None,
        priority: None,
        outcome_id,
        reservation: None,
        pending_resources: None,
        pending_reservation: None,
        blocked_by: Vec::new(),
        dispatch_event: None,
        interruptions: Vec::new(),
        resume_count: 0,
        last_resumed_cause: None,
    }
}
