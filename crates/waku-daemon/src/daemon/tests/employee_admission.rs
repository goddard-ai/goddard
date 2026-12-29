use super::*;
use waku_protocol::boss::{EmployeeGoal, EmployeeLifecycle, EmployeeSettle, SummonAdmission};

// Exercise the actual stdio adapter and durable scheduler against an isolated
// repository. Only the external provider process is substituted.
fn fixture() -> (PathBuf, WakuBackend, Uuid, String) {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("employee-access-{}", Uuid::new_v4()));
    let (mut backend, boss, head) = chain_backend(&root);
    assert_eq!(open_test_boss(&backend), boss);
    use_synthetic_employee_driver(&backend, false);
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
                *'"sandbox":"read-only"'*) kind=readOnly; policy=never; reviewer=auto_review ;;
                *'"sandbox":"danger-full-access"'*) kind=dangerFullAccess; policy=never; reviewer=user ;;
                *) kind=workspaceWrite; policy=on-request; reviewer=auto_review ;;
            esac
            if test -f "$(dirname "$0")/refuse"; then policy=untrusted; fi
            printf '{"id":1,"result":{"thread":{"id":"fixture-%s"},"approvalPolicy":"%s","approvalsReviewer":"%s","sandbox":{"type":"%s"},"cwd":"%s","model":"gpt-5.5","reasoningEffort":"high"}}\n' "$$" "$policy" "$reviewer" "$kind" "$PWD"
            ;;
        *'"method":"turn/start"'*)
            case "$line" in
                *'"sandboxPolicy":{"type":"readOnly"}'*'"threadId"'*|*'"threadId"'*'"sandboxPolicy":{"type":"readOnly"}'*) echo readOnly ;;
                *'"approvalPolicy":"never"'*'"sandboxPolicy":{"type":"dangerFullAccess"}'*) echo dangerFullAccess ;;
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
fn boss_access_at_summon_survives_queued_restart() {
    for (role, selected, later, expected) in [
        (EmployeeGoal::Assistant, RuntimeMode::FullAccess, RuntimeMode::Ask, "dangerFullAccess"),
        (EmployeeGoal::Actor, RuntimeMode::FullAccess, RuntimeMode::Ask, "dangerFullAccess"),
        (EmployeeGoal::Assistant, RuntimeMode::Ask, RuntimeMode::FullAccess, "readOnly"),
    ] {
        let (root, backend, boss, _) = fixture();
        set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
        backend.task_state.lock().session_mut(boss).unwrap().runtime_mode = selected;
        let (id, status, _) = launch(&root, &backend, boss, role, "main");
        assert_eq!(status, EmployeeLifecycle::Queued);
        let full_access = selected == RuntimeMode::FullAccess;
        {
            let mut state = backend.task_state.lock();
            state.session_mut(boss).unwrap().runtime_mode = later;
            state.mark_session_dirty(boss);
            backend.task_store.save(&mut state).unwrap();
        }
        let employee = backend.boss.employee(id).unwrap();
        assert_eq!(employee.has_full_access(), full_access);
        assert!(!employee.boss_authority);
        assert!(!backend.employee_inherits_full_access(id, RuntimeMode::FullAccess));
        if role == EmployeeGoal::Assistant {
            assert!(!employee.permissions.summon_employees && !employee.permissions.computer_use);
            assert!(employee.permissions.integration_ids.is_empty());
            assert!(employee.permissions.bucket_ids.is_empty());
        }
        assert_eq!(backend.task_state.lock().session_mut(id).unwrap().runtime_mode, employee.verified_runtime_mode());
        let provider = std::fs::read(root.join("provider-stub")).unwrap();
        drop(backend);

        let mut backend = reopen_backend(&root);
        // Reopen installs a placeholder used by synthetic driver fixtures.
        std::fs::write(root.join("provider-stub"), provider).unwrap();
        use_synthetic_employee_driver(&backend, false);
        backend.runtime_test_start = None;
        *backend.broker_root.lock() = Some(root.join("broker"));
        set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
        backend.run_summon_scheduler();
        let employee = backend.boss.employee(id).unwrap();
        assert_eq!(employee.lifecycle(), EmployeeLifecycle::Working, "{:?}", employee.ticket);
        assert_eq!(wait_for_prompts(&root, 1).trim(), expected);
        let ticket = employee.ticket.unwrap();
        let check = ticket.checks.last().unwrap();
        assert_eq!(check.read_only, !full_access);
        assert_eq!(check.verified.as_ref().unwrap().auto, !full_access);
        drop(backend);
        remove_tree(root);
    }
}

#[test]
fn full_access_deputy_passes_access_without_passing_boss_authority() {
    let (root, backend, boss, _) = fixture();
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend.task_state.lock().session_mut(boss).unwrap().runtime_mode = RuntimeMode::FullAccess;
    let mut op = summon_op(&backend, &root, "Deputy", ProviderKind::Codex, Some("gpt-5.5"));
    let BossOperation::Summon { boss_authority, work_goal, outcome_id, .. } = &mut op else {
        unreachable!()
    };
    *boss_authority = true;
    *work_goal = EmployeeGoal::Actor;
    *outcome_id = Some(backend.boss.create_outcome(None, "Delegate", "Delegated").unwrap().id);
    let BossResult::Summoned { session_id, .. } = backend
        .submit_boss_operation(Some(boss), op, &EventSink::detached())
        .unwrap()
    else {
        panic!("missing deputy")
    };
    let (id, _, _) = launch(&root, &backend, session_id, EmployeeGoal::Actor, "main");
    let child = backend.boss.employee(id).unwrap();
    assert!(child.has_full_access());
    assert!(!child.boss_authority);
    drop(backend);
    remove_tree(root);
}

#[test]
fn local_actor_needs_human_approval_for_the_exact_non_git_project() {
    let (root, backend, boss, _) = fixture();
    let folder = root.join("plain");
    std::fs::create_dir_all(folder.join("repo")).unwrap();
    let (id, status, admission) = launch(&folder, &backend, boss, EmployeeGoal::Actor, "main");
    assert_eq!(status, EmployeeLifecycle::Queued);
    assert_eq!(admission.workspace, Some(AgentWorkspace::Local));
    let stub = std::fs::read(root.join("provider-stub")).unwrap();
    drop(backend);
    let mut backend = reopen_backend(&root);
    use_synthetic_employee_driver(&backend, false);
    backend.runtime_test_start = None;
    *backend.broker_root.lock() = Some(root.join("broker"));
    std::fs::write(root.join("provider-stub"), stub).unwrap();
    backend.run_summon_scheduler();
    assert_eq!(
        backend.boss.employee(id).unwrap().lifecycle(),
        EmployeeLifecycle::Queued
    );
    let approve = |caller, project| {
        backend.submit_boss_operation(
            caller,
            BossOperation::Control {
                session_id: id,
                action: waku_protocol::boss::EmployeeControl::ApproveLocalWrites { project },
            },
            &EventSink::detached(),
        )
    };
    let path = dunce::canonicalize(folder.join("repo"))
        .unwrap()
        .display()
        .to_string();
    assert!(approve(Some(boss), path.clone()).is_err());
    assert!(approve(None, "another folder".into()).is_err());
    backend.control_employee_start_now(None, id).unwrap();
    assert_eq!(
        backend.boss.employee(id).unwrap().lifecycle(),
        EmployeeLifecycle::Queued
    );
    assert!(!root.join("sent").exists());
    approve(None, path.clone()).unwrap();
    backend.run_summon_scheduler();
    wait_for_prompts(&root, 1);
    let ticket = backend.boss.employee(id).unwrap().ticket.unwrap();
    assert_eq!(ticket.checks[0].verified.as_ref().unwrap().workspace, path);
    let (base, started) = backend.ticket_base_for(id).unwrap();
    assert!(started && backend.check_employee_workspace(id, &base).is_ok());
    git2::Repository::init(&path).unwrap();
    assert!(backend.check_employee_workspace(id, &ticket).is_err());
    drop(backend);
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
    assert_eq!(
        Path::new(&read.workspace),
        dunce::canonicalize(root.join("repo")).unwrap()
    );
    assert!(read.managed_id.is_empty());
    assert_eq!(write.revision, head);
    assert!(!write.managed_id.is_empty());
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
    let (_, status, bad) = launch(&root, &backend, boss, EmployeeGoal::Actor, "missing");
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
