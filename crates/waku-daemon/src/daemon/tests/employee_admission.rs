use super::*;
use waku_protocol::boss::{EmployeeGoal, EmployeeLifecycle, EmployeeSettle, SummonAdmission};

// Exercise the actual stdio adapter and durable scheduler against an isolated
// repository. Only the external provider process is substituted.
fn fixture() -> (PathBuf, WakuBackend, Uuid, String) {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("employee-access-{}", Uuid::new_v4()));
    let (mut backend, boss, head) = chain_backend(&root);
    assert_eq!(open_test_boss(&backend), boss);
    set_test_employee_defaults(&backend, true);
    backend.runtime_test_start = None;
    backend
        .summon_scheduler_started
        .store(false, std::sync::atomic::Ordering::Release);
    let binary = root.join("provider-stub");
    std::fs::write(&binary, r#"#!/bin/sh
while IFS= read -r line; do
    case "$line" in
        *'"method":"thread/start"'*|*'"method":"thread/resume"'*)
            case "$line" in
                *'"sandbox":"read-only"'*) kind=readOnly; policy=never ;;
                *) kind=workspaceWrite; policy=on-request ;;
            esac
            reviewer=auto_review
            if test -f "$(dirname "$0")/refuse"; then reviewer=user; fi
            printf '{"id":1,"result":{"thread":{"id":"fixture-%s"},"approvalPolicy":"%s","approvalsReviewer":"%s","sandbox":{"type":"%s"},"cwd":"%s","model":"gpt-5.5","reasoningEffort":"high"}}\n' "$$" "$policy" "$reviewer" "$kind" "$PWD"
            ;;
        *'"method":"turn/start"'*)
            case "$line" in
                *'"sandboxPolicy":{"type":"readOnly"}'*'"threadId"'*|*'"threadId"'*'"sandboxPolicy":{"type":"readOnly"}'*) echo readOnly ;;
                *) echo other ;;
            esac >> "$(dirname "$0")/sent"
            ;;
    esac
done
"#).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(boss).unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("Check this project");
        state.mark_session_dirty(boss);
        backend.task_store.save(&mut state).unwrap();
    }
    (root, backend, boss, head)
}

fn wait_for_prompts(root: &Path, count: usize) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let sent = std::fs::read_to_string(root.join("sent")).unwrap_or_default();
        if sent.lines().count() == count {
            return sent;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Expected {count} admitted prompts"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn launch(
    root: &Path,
    backend: &WakuBackend,
    boss: Uuid,
    role: EmployeeGoal,
    base: &str,
) -> (Uuid, EmployeeLifecycle, SummonAdmission) {
    let mut op = summon_op(
        backend,
        root,
        "Check project",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    let BossOperation::Summon {
        work_goal,
        outcome_id,
        base_branch,
        reasoning_effort,
        ..
    } = &mut op
    else {
        unreachable!()
    };
    *work_goal = role;
    *base_branch = Some(base.into());
    *reasoning_effort = Some("high".into());
    if role == EmployeeGoal::Actor {
        *outcome_id = Some(
            backend
                .boss
                .create_outcome(None, "Check changes", "Checks recorded")
                .unwrap()
                .id,
        );
    }
    let BossResult::Summoned {
        session_id,
        state,
        admission: Some(admission),
    } = backend
        .submit_boss_operation(Some(boss), op, &EventSink::detached())
        .unwrap()
    else {
        panic!("missing admission")
    };
    (session_id, state, admission)
}

#[test]
fn default_is_strict_and_scoped_callers_cannot_weaken_queued_tickets() {
    let root = std::env::temp_dir().join(format!("employee-policy-{}", Uuid::new_v4()));
    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    *backend.broker_root.lock() = Some(root.join("broker"));
    assert!(backend.boss.require_verified_employees());
    assert!(
        backend
            .boss
            .handle(
                Some(boss),
                BossOperation::SetEmployeeDefaults {
                    require_verification: false
                }
            )
            .is_err()
    );
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    let (id, status, _) = launch(&root, &backend, boss, EmployeeGoal::Actor, "main");
    assert_eq!(status, EmployeeLifecycle::Queued);
    set_test_employee_defaults(&backend, false);
    assert!(backend.employee_requires_verification(id));
    drop(backend);
    let restored = reopen_backend(&root);
    assert!(!restored.boss.require_verified_employees());
    assert!(restored.employee_requires_verification(id));
    drop(restored);
    remove_tree(root);
}

#[test]
fn distinct_verified_roles_preserve_evidence_and_recheck_effort_and_resume() {
    let (root, backend, boss, head) = fixture();
    let (assistant, status, a) = launch(&root, &backend, boss, EmployeeGoal::Assistant, "main");
    assert_eq!(status, EmployeeLifecycle::Working, "{a:?}");
    let (actor, status, b) = launch(&root, &backend, boss, EmployeeGoal::Actor, "main");
    assert_eq!(status, EmployeeLifecycle::Working, "{b:?}");
    let read = a.checks.last().unwrap();
    let write = b.checks.last().unwrap();
    assert!(read.read_only && !write.read_only);
    let read = read.verified.as_ref().unwrap();
    let write = write.verified.as_ref().unwrap();
    assert!(read.auto && write.auto);
    assert_eq!(read.revision, head);
    assert_eq!(write.revision, head);
    assert_ne!(read.workspace, write.workspace);
    assert_ne!(read.managed_id, write.managed_id);
    let sent = wait_for_prompts(&root, 2);
    assert_eq!(sent.lines().filter(|line| *line == "readOnly").count(), 1);
    assert!(
        backend
            .control_employee_model(
                Some(boss),
                actor,
                ProviderKind::Claude,
                "other",
                None,
                &EventSink::detached()
            )
            .is_err()
    );
    let saved = Path::new(&write.workspace).join("partial");
    std::fs::write(&saved, "retain").unwrap();
    std::fs::write(root.join("refuse"), "").unwrap();
    let (model, effort) = catalog_model_and_non_default_effort(ProviderKind::Codex);
    backend
        .control_employee_model(
            Some(boss),
            actor,
            ProviderKind::Codex,
            &model,
            Some(effort),
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(actor).unwrap();
    assert!(employee.expired(), "{:?}", employee.lifecycle());
    let ticket = employee.ticket.unwrap();
    assert_eq!(ticket.reasoning_effort.as_deref(), Some("high"));
    assert!(ticket.checks.last().unwrap().blocked.is_some());
    assert_eq!(std::fs::read_to_string(saved).unwrap(), "retain");
    assert_eq!(
        std::fs::read_to_string(root.join("sent"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    backend
        .task_state
        .lock()
        .session_mut(actor)
        .unwrap()
        .workspace = SessionWorkspace::Local;
    assert!(backend.resume_employee(actor, Some(boss)).is_err());
    backend
        .finish_boss_employee(assistant, false, EmployeeSettle::Stopped)
        .unwrap();
    drop(backend);
    let restored = reopen_backend(&root);
    let ticket = restored.boss.employee(assistant).unwrap().ticket.unwrap();
    assert_eq!(
        ticket.checks[0].verified.as_ref().unwrap().runtime_id,
        read.runtime_id
    );
    drop(restored);
    remove_tree(root);
}

#[test]
fn capacity_wait_does_not_authorize_a_disabled_provider_or_bad_base() {
    let (root, backend, source, _) = fixture();
    // Keep the supervisor busy so a failure report cannot launch the stub
    // that counts employee starts.
    let mut session = AgentSession::new(backend.task_state.lock().sessions[0].project_id, ProviderKind::Codex);
    session.begin_turn("Check this project");
    let boss = session.id;
    let input = session.messages.last().unwrap().id;
    {
        let mut tasks = backend.task_state.lock();
        tasks.push_session(session);
        backend.task_store.save(&mut tasks).unwrap();
    }
    assert_ne!(boss, source);
    backend.boss.start_background_request(input, "Check this project".into(), boss, None).unwrap();
    let (_, status, bad) = launch(&root, &backend, boss, EmployeeGoal::Assistant, "missing");
    assert_eq!(status, EmployeeLifecycle::Expired);
    assert!(
        bad.checks[0]
            .blocked
            .as_deref()
            .unwrap()
            .contains("unavailable")
    );
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    let (id, status, queued) = launch(&root, &backend, boss, EmployeeGoal::Assistant, "main");
    assert_eq!(status, EmployeeLifecycle::Queued);
    assert!(queued.checks.is_empty());
    let mut settings = backend.settings.get();
    settings.disabled_providers.push(ProviderKind::Codex);
    backend.settings.replace(settings).unwrap();
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(id).unwrap();
    assert!(employee.expired());
    assert!(
        employee.ticket.unwrap().checks[0]
            .blocked
            .as_deref()
            .unwrap()
            .contains("Auto")
    );
    assert!(!root.join("sent").exists());
    drop(backend);
    remove_tree(root);
}

#[test]
fn live_provider_drift_stops_work_and_preserves_the_checkout() {
    let (root, backend, boss, _) = fixture();
    let (id, status, admission) = launch(&root, &backend, boss, EmployeeGoal::Actor, "main");
    assert_eq!(status, EmployeeLifecycle::Working, "{admission:?}");
    let mut settings = backend.settings.get();
    settings.disabled_providers.push(ProviderKind::Codex);
    backend.settings.replace(settings).unwrap();
    backend.monitor_employee_access();
    let employee = backend.boss.employee(id).unwrap();
    assert!(employee.expired());
    assert!(!backend.sessions.lock().contains_key(&id));
    let ticket = employee.ticket.unwrap();
    assert!(ticket.checks.last().unwrap().blocked.is_some());
    let verified = ticket.checks[0].verified.as_ref().unwrap();
    assert!(Path::new(&verified.workspace).join("README.md").is_file());
    assert!(
        verified.committed.is_none() && verified.submitted.is_none() && verified.landed.is_none()
    );
    drop(backend);
    remove_tree(root);
}

#[test]
fn enabling_verification_while_queued_blocks_the_old_local_request() {
    let (root, backend, boss, _) = fixture();
    set_test_employee_defaults(&backend, false);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    let (id, status, _) = launch(&root, &backend, boss, EmployeeGoal::Actor, "main");
    assert_eq!(status, EmployeeLifecycle::Queued);
    set_test_employee_defaults(&backend, true);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(id).unwrap();
    assert!(employee.expired());
    assert!(
        employee.ticket.unwrap().checks[0]
            .blocked
            .as_ref()
            .unwrap()
            .contains("worktree")
    );
    assert!(!root.join("sent").exists());
    drop(backend);
    remove_tree(root);
}

#[test]
fn stopped_actor_rechecks_before_resume_and_keeps_the_same_checkout() {
    let (root, backend, boss, _) = fixture();
    let (id, status, admission) = launch(&root, &backend, boss, EmployeeGoal::Actor, "main");
    assert_eq!(status, EmployeeLifecycle::Working, "{admission:?}");
    wait_for_prompts(&root, 1);
    let first = admission.checks[0].verified.as_ref().unwrap();
    let saved = Path::new(&first.workspace).join("partial");
    std::fs::write(&saved, "preserved").unwrap();
    backend
        .finish_boss_employee(id, false, EmployeeSettle::Stopped)
        .unwrap();
    backend.resume_employee(id, Some(boss)).unwrap();
    let employee = backend.boss.employee(id).unwrap();
    let ticket = employee.ticket.as_ref().unwrap();
    assert_eq!(
        employee.lifecycle(),
        EmployeeLifecycle::Working,
        "{:?}",
        ticket.checks
    );
    assert_eq!(ticket.checks.len(), 2);
    let second = ticket.checks[1].verified.as_ref().unwrap();
    assert!(ticket.checks[1].generation > ticket.checks[0].generation);
    assert_ne!(first.runtime_id, second.runtime_id);
    assert_eq!(first.workspace, second.workspace);
    assert_eq!(std::fs::read_to_string(saved).unwrap(), "preserved");
    backend
        .finish_boss_employee(id, false, EmployeeSettle::Stopped)
        .unwrap();
    drop(backend);
    remove_tree(root);
}
