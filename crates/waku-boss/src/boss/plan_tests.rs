use super::*;
use std::fs;
use uuid::Uuid;
use waku_protocol::boss::{
    BossOperation, BossPlan, BossResult, EmployeeGoal, EmployeeLifecycle, PlanActor, PlanItemInput,
    PlanItemState, PlanItemTransition, PlanOutcome, PlanTransition,
};

#[test]
fn normalize_plan_file_maps_every_spelling_to_the_canonical_document() {
    for spelling in [
        "auth.md",
        "plans/auth.md",
        "workspace/plans/auth.md",
        "memory/plans/auth.md",
        "memory//plans/auth.md",
        "  plans/auth.md  ",
    ] {
        assert_eq!(
            normalize_plan_file(spelling).unwrap(),
            "plans/auth.md",
            "{spelling}"
        );
    }
    assert_eq!(
        normalize_plan_file("plans/deep/auth.md").unwrap(),
        "plans/deep/auth.md"
    );
}

#[test]
fn normalize_plan_file_rejects_traversal_absolute_and_non_markdown() {
    for spelling in [
        "../auth.md",
        "plans/../auth.md",
        "memory/../../etc/x.md",
        "/etc/x.md",
        "C:/x.md",
        "auth.txt",
        "plans/",
        "",
    ] {
        assert!(normalize_plan_file(spelling).is_err(), "{spelling}");
    }
}

/// New planning sessions inherit work breakdown guidance from their
/// planning role even when no execution has started yet.
#[test]
fn new_planning_sessions_receive_parallel_work_guidance() {
    let root = std::env::temp_dir().join(format!("boss-plan-parallel-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    let planning = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            state.planning.push(BossPlan {
                approved_revisions: Vec::new(),
                id: Uuid::new_v4(),
                session_id: planning,
                plan_file: "plans/parallel.md".into(),
                idea: "Parallel work".into(),
                finalized_at: None,
                items: Vec::new(),
                outcome: None,
                history: Vec::new(),
            });
            Ok(())
        })
        .unwrap();

    let prompt = service.prompt_with_context(planning, "start planning".into());
    assert!(prompt.contains("identify which items can run in parallel"));
    assert!(prompt.contains("Do not serialize independent work merely to avoid merge conflicts"));
    assert!(
        prompt
            .contains("Mark dependencies only for real prerequisites or shared-state constraints")
    );
    fs::remove_dir_all(root).unwrap();
}

/// A planning session is the same principal as the boss chat for
/// file-owner authority; finalization stamps once, then every spelling
/// of the document refuses writes while reads stay open.
#[test]
fn a_planning_principal_writes_files_and_its_finalized_document_freezes() {
    let root = std::env::temp_dir().join(format!("boss-plan-freeze-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    let planning = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            state.planning.push(BossPlan {
                approved_revisions: Vec::new(),
                id: Uuid::new_v4(),
                session_id: planning,
                plan_file: "plans/auth.md".into(),
                idea: "Auth".into(),
                finalized_at: None,
                items: Vec::new(),
                outcome: None,
                history: Vec::new(),
            });
            Ok(())
        })
        .unwrap();
    assert!(!service.is_boss(planning));
    assert!(service.is_boss_principal(planning));
    assert!(service.is_managed(planning));
    assert_eq!(service.plan(planning).unwrap().plan_file, "plans/auth.md");
    assert_eq!(
        service.plan_for_file("plans/auth.md").unwrap().session_id,
        planning
    );
    service
        .handle(
            Some(planning),
            BossOperation::WriteFile {
                path: "memory/notes.md".into(),
                content: "boss-owned".into(),
            },
        )
        .unwrap();
    assert!(
        service
            .handle(
                Some(Uuid::new_v4()),
                BossOperation::WriteFile {
                    path: "memory/notes.md".into(),
                    content: "nope".into(),
                },
            )
            .is_err()
    );
    service
        .handle(
            None,
            BossOperation::WriteFile {
                path: "plans/auth.md".into(),
                content: "draft".into(),
            },
        )
        .unwrap();
    let stamped = service
        .finalize_plan(
            "plans/auth.md",
            None,
            100,
            &test_review(&service, "plans/auth.md"),
        )
        .unwrap();
    assert_eq!(stamped.finalized_at, Some(100));
    // The stamp is monotonic: re-finalizing cannot re-time it.
    assert!(
        service
            .finalize_plan(
                "plans/auth.md",
                None,
                200,
                &test_review(&service, "plans/auth.md")
            )
            .is_err()
    );
    assert_eq!(
        service.plan_for_file("plans/auth.md").unwrap().finalized_at,
        Some(100)
    );
    for spelling in ["plans/auth.md", "plans//auth.md", "memory/plans/auth.md"] {
        assert!(
            service
                .handle(
                    None,
                    BossOperation::WriteFile {
                        path: spelling.into(),
                        content: "edit".into(),
                    },
                )
                .is_err(),
            "{spelling}"
        );
    }
    let BossResult::File { content, .. } = service
        .handle(
            None,
            BossOperation::ReadFile {
                path: "plans/auth.md".into(),
            },
        )
        .unwrap()
    else {
        panic!("the frozen document still reads")
    };
    // The legacy `memory/` spelling reads the same document.
    let BossResult::File {
        content: legacy, ..
    } = service
        .handle(
            None,
            BossOperation::ReadFile {
                path: "memory/plans/auth.md".into(),
            },
        )
        .unwrap()
    else {
        panic!("the legacy spelling still resolves")
    };
    assert_eq!(legacy, "draft");
    assert_eq!(content, "draft");
    service
        .handle(
            None,
            BossOperation::WriteFile {
                path: "memory/work/notes.md".into(),
                content: "unrelated".into(),
            },
        )
        .unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn planning_files_share_the_boss_store_and_recover_project_drafts() {
    let root = std::env::temp_dir().join(format!("boss-plan-store-{}", Uuid::new_v4()));
    let project = root.join("project-worktree");
    fs::create_dir_all(project.join("plans")).unwrap();
    fs::write(project.join("plans/auth.md"), "legacy draft").unwrap();
    let service = BossService::open(root.clone()).unwrap();
    let plan = test_plan("plans/auth.md");
    let session = plan.session_id;
    add_plan(&service, plan);
    service.set_project_context(session, project.clone());
    let stored = service.plan_document_path("auth.md").unwrap();
    assert_eq!(stored, root.join("files/plans/auth.md"));
    assert_eq!(service.workspace(session).unwrap(), root.join("files"));
    assert_eq!(fs::read_to_string(&stored).unwrap(), "legacy draft");
    assert_eq!(
        fs::read_to_string(project.join("plans/auth.md")).unwrap(),
        "legacy draft"
    );

    // A provider's relative edit and Boss operations address one document.
    fs::write(
        service.workspace(session).unwrap().join("plans/auth.md"),
        "revised",
    )
    .unwrap();
    service.set_project_context(session, project.clone());
    assert!(
        matches!(service.handle(Some(session), BossOperation::ReadFile {
        path: "plans/auth.md".into(),
    }).unwrap(), BossResult::File { content, .. } if content == "revised")
    );
    service
        .handle(
            Some(session),
            BossOperation::WriteFile {
                path: "memory/plans/auth.md".into(),
                content: "approved".into(),
            },
        )
        .unwrap();
    assert_eq!(fs::read_to_string(&stored).unwrap(), "approved");
    let context = service.prompt_with_context(session, "resume".into());
    assert!(context.contains(&stored.display().to_string()));
    assert!(context.contains("never through project-relative filesystem writes"));
    service
        .handle(
            Some(session),
            BossOperation::PublishDeliverable {
                path: stored.display().to_string(),
                name: None,
                reference: false,
            },
        )
        .unwrap();
    service
        .finalize_plan(
            "plans/auth.md",
            None,
            100,
            &test_review(&service, "plans/auth.md"),
        )
        .unwrap();
    assert!(
        service
            .handle(
                Some(session),
                BossOperation::WriteFile {
                    path: "plans/auth.md".into(),
                    content: "late".into(),
                }
            )
            .is_err()
    );

    // Older runtimes used the private Boss workspace even when a
    // different project supplied the session context.
    let plan = test_plan("plans/billing.md");
    let session = plan.session_id;
    add_plan(&service, plan);
    let legacy = service.owned_workspace().unwrap().join("plans/billing.md");
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, "workspace draft").unwrap();
    service.set_project_context(session, project);
    assert_eq!(
        fs::read_to_string(service.plan_document_path("billing.md").unwrap()).unwrap(),
        "workspace draft"
    );
    assert!(legacy.exists());
    fs::remove_dir_all(root).unwrap();
}

/// A `memory/plans/` written before plans moved to the files root
/// lands at `plans/` on open; a `plans/` that already exists keeps its
/// entries while the legacy tree's missing names move over.
#[test]
fn legacy_memory_plans_migrate_to_the_files_root() {
    let root = std::env::temp_dir().join(format!("boss-plan-migrate-{}", Uuid::new_v4()));
    fs::create_dir_all(root.join("files/memory/plans/deep")).unwrap();
    fs::write(root.join("files/memory/plans/auth.md"), "auth").unwrap();
    fs::write(root.join("files/memory/plans/deep/notes.md"), "deep").unwrap();
    let service = BossService::open(root.clone()).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("files/plans/auth.md")).unwrap(),
        "auth"
    );
    assert_eq!(
        fs::read_to_string(root.join("files/plans/deep/notes.md")).unwrap(),
        "deep"
    );
    assert!(!root.join("files/memory/plans").exists());
    drop(service);
    fs::remove_dir_all(root).unwrap();

    // Both trees present: the existing `plans/` wins conflicts while
    // the legacy tree's missing names still move.
    let root = std::env::temp_dir().join(format!("boss-plan-merge-{}", Uuid::new_v4()));
    fs::create_dir_all(root.join("files/memory/plans")).unwrap();
    fs::create_dir_all(root.join("files/plans")).unwrap();
    fs::write(root.join("files/memory/plans/auth.md"), "old auth").unwrap();
    fs::write(root.join("files/memory/plans/billing.md"), "billing").unwrap();
    fs::write(root.join("files/plans/auth.md"), "new auth").unwrap();
    let service = BossService::open(root.clone()).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("files/plans/auth.md")).unwrap(),
        "new auth"
    );
    assert_eq!(
        fs::read_to_string(root.join("files/plans/billing.md")).unwrap(),
        "billing"
    );
    drop(service);
    fs::remove_dir_all(root).unwrap();
}

/// Reports for employees a planning session summoned land back on it
/// while it is active; an archived supervisor escalates to the boss
/// session. `session_active` comes from the bound backend — unbound,
/// a service still answers for live planning sessions.
#[test]
fn a_planning_supervisor_takes_reports_while_active() {
    let root = std::env::temp_dir().join(format!("boss-plan-report-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    let planning = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            state.planning.push(BossPlan {
                approved_revisions: Vec::new(),
                id: Uuid::new_v4(),
                session_id: planning,
                plan_file: "plans/auth.md".into(),
                idea: "Auth".into(),
                finalized_at: None,
                items: Vec::new(),
                outcome: None,
                history: Vec::new(),
            });
            Ok(())
        })
        .unwrap();
    let mut employee = service
        .prepare_employee(
            planning,
            Some(service.document().personas[0].id),
            "Job".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    employee.supervisor_id = planning;
    assert_eq!(service.report_target(&employee), Some(planning));
    // An employee the planning session did not summon still reports to
    // its own supervisor's chain.
    employee.supervisor_id = Uuid::new_v4();
    assert_eq!(service.report_target(&employee), Some(boss));
    fs::remove_dir_all(root).unwrap();
}

/// A draft plan record for the tests below — `session_id` doubles as
/// the planning session's identity.
fn test_review(service: &BossService, reference: &str) -> waku_protocol::boss::PlanReview {
    let file = service.plan_document_path(reference).unwrap();
    if !file.exists() {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "# Reviewed fixture\n").unwrap();
    }
    service.preview_plan(reference).unwrap().0
}

#[test]
fn boss_chat_plan_publication_tracks_revisions_without_an_approval_event() {
    use waku_protocol::boss_chat::{EventContent, Prompt, Routing};

    let request = Uuid::new_v4();
    let root = std::env::temp_dir().join(format!("boss-plan-chat-{request}"));
    let service = BossService::open(root.clone()).unwrap();
    service
        .register_chat_prompt(Prompt {
            id: request,
            text: "Plan offline drafts".into(),
            submitted_at: 1,
            project_id: None,
            reply_to: None,
            reply_appearance: None,
            reply_excerpt: None,
            full_access_source: None,
            routing: Routing::Pending,
        })
        .unwrap();
    let coordinator = Uuid::new_v4();
    service
        .route_chat_prompt(
            request,
            Routing::Routed {
                request_id: request,
            },
        )
        .unwrap();
    service
        .bind_chat_coordinator(request, coordinator, None)
        .unwrap();
    let plan = test_plan("plans/drafts.md");
    let session = plan.session_id;
    let path = service.plan_document_path(&plan.plan_file).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    service.add_plan_from(plan, Some(coordinator)).unwrap();
    for text in ["First draft", "Revised draft"] {
        fs::write(&path, text).unwrap();
        service
            .handle(
                Some(session),
                BossOperation::PublishDeliverable {
                    path: path.to_string_lossy().into_owned(),
                    name: None,
                    reference: false,
                },
            )
            .unwrap();
    }
    service.set_plan_finalized_at(session, 10).unwrap();
    let state = service.document();
    assert_eq!(state.chat_events.len(), 2);
    for event in &state.chat_events {
        assert_eq!(event.request_id, request);
        assert!(
            matches!(event.content, EventContent::Deliverable { deliverable_id }
            if state.deliverables.iter().any(|file| file.id == deliverable_id
                && file.plan_id == Some(state.planning[0].id)))
        );
    }
    let _ = fs::remove_dir_all(root);
}

fn test_plan(plan_file: &str) -> BossPlan {
    BossPlan {
        approved_revisions: Vec::new(),
        id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        plan_file: plan_file.into(),
        idea: "Plan".into(),
        finalized_at: None,
        items: Vec::new(),
        outcome: None,
        history: Vec::new(),
    }
}

fn add_plan(service: &BossService, plan: BossPlan) -> Uuid {
    let id = plan.id;
    service
        .update(|state| {
            state.planning.push(plan);
            Ok(())
        })
        .unwrap();
    id
}

#[test]
fn plan_continuation_preserves_order_and_requires_review_after_restart() {
    let root = std::env::temp_dir().join(format!("boss-plan-continuation-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let mut plan = test_plan("plans/chain.md");
    plan.finalized_at = Some(1);
    let plan_id = add_plan(&service, plan);
    let plan = service
        .update_plan_items(
            Some(boss),
            "chain.md",
            vec![
                PlanItemInput {
                    id: None,
                    title: "Build".into(),
                },
                PlanItemInput {
                    id: None,
                    title: "Verify".into(),
                },
            ],
        )
        .unwrap();
    let mut employee = service
        .prepare_employee(
            boss,
            Some(service.document().personas[0].id),
            "Build".into(),
            None,
            false,
            EmployeeGoal::Goal,
            None,
        )
        .unwrap();
    employee.plan_id = Some(plan_id);
    employee.item_id = Some(plan.items[0].id);
    employee.blocker = Some("Resolve the build failure".into());
    employee.set_lifecycle(EmployeeLifecycle::Expired, 1);
    service.add_employee(employee.clone()).unwrap();
    // Retirement releases the identity, not unresolved plan evidence.
    assert_eq!(service.retire_expired(u64::MAX).unwrap().len(), 1);
    drop(service);
    let service = BossService::open(root.clone()).unwrap();
    let snapshot = service.plan_continuation_context(&employee).unwrap();
    assert!(snapshot.contains("\"nextDispatchableItemId\":null"));
    assert!(snapshot.contains("Resolve the build failure"));
    assert!(snapshot.contains("plans/chain.md"));
    // A completion report cannot itself advance the queue. Only the
    // supervisor's explicit resolution exposes the next ordered unit.
    service
        .set_plan_item_state(
            Some(boss),
            "chain.md",
            plan.items[0].id,
            PlanItemState::Done,
        )
        .unwrap();
    let snapshot = service.plan_continuation_context(&employee).unwrap();
    assert!(snapshot.contains(&format!(
        "\"nextDispatchableItemId\":\"{}\"",
        plan.items[1].id
    )));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn plan_items_declare_reshape_and_drop_by_omission() {
    let root = std::env::temp_dir().join(format!("boss-plan-items-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            Ok(())
        })
        .unwrap();
    add_plan(&service, test_plan("plans/auth.md"));
    // Employees never reach the bookkeeping channel.
    let employee = Uuid::new_v4();
    assert!(
        service
            .update_plan_items(Some(employee), "plans/auth.md", Vec::new())
            .is_err()
    );
    // A draft plan declares its course before approval.
    let plan = service
        .update_plan_items(
            Some(boss),
            "auth.md",
            vec![
                PlanItemInput {
                    id: None,
                    title: "Probe".into(),
                },
                PlanItemInput {
                    id: None,
                    title: "Build".into(),
                },
                PlanItemInput {
                    id: None,
                    title: "Verify".into(),
                },
            ],
        )
        .unwrap();
    let titles: Vec<&str> = plan.items.iter().map(|item| item.title.as_str()).collect();
    assert_eq!(titles, ["Probe", "Build", "Verify"]);
    assert!(
        plan.items
            .iter()
            .all(|item| item.state == PlanItemState::ToDo && item.history.is_empty())
    );
    let probe = plan.items[0].id;
    let verify = plan.items[2].id;
    // Reorder, rename, add, and omit — the omission drops, struck but
    // kept, with the boss recorded on its audit entry.
    let plan = service
        .update_plan_items(
            Some(boss),
            &plan.id.to_string(),
            vec![
                PlanItemInput {
                    id: Some(verify),
                    title: "Verify all".into(),
                },
                PlanItemInput {
                    id: None,
                    title: "Polish".into(),
                },
                PlanItemInput {
                    id: Some(probe),
                    title: "Probe".into(),
                },
            ],
        )
        .unwrap();
    let titles: Vec<(&str, PlanItemState)> = plan
        .items
        .iter()
        .map(|item| (item.title.as_str(), item.state))
        .collect();
    assert_eq!(
        titles,
        [
            ("Verify all", PlanItemState::ToDo),
            ("Polish", PlanItemState::ToDo),
            ("Probe", PlanItemState::ToDo),
            ("Build", PlanItemState::Dropped),
        ]
    );
    let build = &plan.items[3];
    assert_eq!(
        build.history.as_slice(),
        [PlanItemTransition {
            state: PlanItemState::Dropped,
            at: build.history[0].at,
            actor: PlanActor::Boss,
        }]
    );
    // The breakdown survives a daemon restart.
    drop(service);
    let reopened = BossService::open(root.clone()).unwrap();
    let plan = reopened.plan_for_file("plans/auth.md").unwrap();
    assert_eq!(plan.items.len(), 4);
    assert_eq!(plan.items[3].state, PlanItemState::Dropped);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn plan_outcome_lifecycle_is_audited_and_reopens() {
    let root = std::env::temp_dir().join(format!("boss-plan-outcome-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            Ok(())
        })
        .unwrap();
    add_plan(&service, test_plan("plans/auth.md"));
    // A draft has no outcome to set.
    for outcome in [
        PlanOutcome::Completed,
        PlanOutcome::Abandoned,
        PlanOutcome::Approved,
    ] {
        assert!(
            service
                .set_plan_outcome(None, "plans/auth.md", outcome)
                .is_err(),
            "{outcome:?} on a draft"
        );
    }
    // Finalization seeds the breakdown and audits the approval.
    let plan = service
        .finalize_plan(
            "plans/auth.md",
            Some(vec!["Probe".into(), "Verify".into()]),
            100,
            &test_review(&service, "plans/auth.md"),
        )
        .unwrap();
    assert_eq!(plan.outcome(), PlanOutcome::Approved);
    assert_eq!(
        plan.items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        ["Probe", "Verify"]
    );
    assert_eq!(
        plan.history.as_slice(),
        [PlanTransition {
            outcome: PlanOutcome::Approved,
            at: 100,
            actor: PlanActor::User,
        }]
    );
    // The boss closes the plan; its actor lands on the trail.
    let plan = service
        .set_plan_outcome(Some(boss), "plans/auth.md", PlanOutcome::Completed)
        .unwrap();
    assert_eq!(plan.outcome(), PlanOutcome::Completed);
    assert_eq!(plan.history.len(), 2);
    assert_eq!(plan.history[1].outcome, PlanOutcome::Completed);
    assert_eq!(plan.history[1].actor, PlanActor::Boss);
    // A closed plan refuses re-close and reshaping until reopened.
    assert!(
        service
            .set_plan_outcome(None, "plans/auth.md", PlanOutcome::Abandoned)
            .is_err()
    );
    assert!(
        service
            .update_plan_items(None, "plans/auth.md", Vec::new())
            .is_err()
    );
    // Reopen returns to approved with a third audited transition.
    let plan = service
        .set_plan_outcome(None, "plans/auth.md", PlanOutcome::Approved)
        .unwrap();
    assert_eq!(plan.outcome(), PlanOutcome::Approved);
    assert_eq!(plan.history.len(), 3);
    assert_eq!(plan.history[2].outcome, PlanOutcome::Approved);
    assert_eq!(plan.history[2].actor, PlanActor::User);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn plan_item_states_check_drop_and_reopen() {
    let root = std::env::temp_dir().join(format!("boss-plan-item-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    add_plan(&service, test_plan("plans/auth.md"));
    let plan = service
        .update_plan_items(
            None,
            "plans/auth.md",
            vec![PlanItemInput {
                id: None,
                title: "Probe".into(),
            }],
        )
        .unwrap();
    let item = plan.items[0].id;
    // A user check-off lands on the item's audit trail.
    let plan = service
        .set_plan_item_state(None, "plans/auth.md", item, PlanItemState::Done)
        .unwrap();
    assert_eq!(plan.items[0].state, PlanItemState::Done);
    assert_eq!(plan.items[0].history.len(), 1);
    assert_eq!(plan.items[0].history[0].actor, PlanActor::User);
    service
        .set_plan_item_state(None, "plans/auth.md", item, PlanItemState::Dropped)
        .unwrap();
    // Reopen returns the item to to-do.
    let plan = service
        .set_plan_item_state(None, "plans/auth.md", item, PlanItemState::ToDo)
        .unwrap();
    assert_eq!(plan.items[0].state, PlanItemState::ToDo);
    assert_eq!(plan.items[0].history.len(), 3);
    assert_eq!(plan.items[0].history[2].state, PlanItemState::ToDo);
    // A closed plan refuses item bookkeeping until reopened.
    service
        .finalize_plan(
            "plans/auth.md",
            None,
            100,
            &test_review(&service, "plans/auth.md"),
        )
        .unwrap();
    service
        .set_plan_outcome(None, "plans/auth.md", PlanOutcome::Abandoned)
        .unwrap();
    assert!(
        service
            .set_plan_item_state(None, "plans/auth.md", item, PlanItemState::Done)
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn plan_tag_resolution_accepts_ids_and_file_spellings() {
    let root = std::env::temp_dir().join(format!("boss-plan-tag-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let plan = test_plan("plans/auth.md");
    let id = plan.id;
    let session = plan.session_id;
    add_plan(&service, plan);
    // Drafts tag — a planning session's research employees are plan work.
    for reference in [
        "plans/auth.md",
        "auth.md",
        "memory/plans/auth.md",
        &id.to_string(),
        &session.to_string(),
    ] {
        assert_eq!(
            service.plan_assignment(reference, None).unwrap(),
            (id, None),
            "{reference}"
        );
    }
    assert!(service.plan_assignment("plans/missing.md", None).is_err());
    assert!(
        service
            .plan_assignment(&Uuid::new_v4().to_string(), None)
            .is_err()
    );
    // Done or dropped items and closed plans refuse new tags.
    let plan = service
        .update_plan_items(
            None,
            "plans/auth.md",
            vec![PlanItemInput {
                id: None,
                title: "Probe".into(),
            }],
        )
        .unwrap();
    let item = plan.items[0].id;
    service
        .set_plan_item_state(None, "plans/auth.md", item, PlanItemState::Done)
        .unwrap();
    assert!(
        service
            .plan_assignment("plans/auth.md", Some(item))
            .is_err()
    );
    assert!(
        service
            .plan_assignment("plans/auth.md", Some(Uuid::new_v4()))
            .is_err()
    );
    service
        .finalize_plan(
            "plans/auth.md",
            None,
            10,
            &test_review(&service, "plans/auth.md"),
        )
        .unwrap();
    service
        .set_plan_outcome(None, "plans/auth.md", PlanOutcome::Abandoned)
        .unwrap();
    assert!(service.plan_assignment("plans/auth.md", None).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn set_employee_plan_retags_relinks_and_clears() {
    let root = std::env::temp_dir().join(format!("boss-employee-plan-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            Ok(())
        })
        .unwrap();
    add_plan(&service, test_plan("plans/auth.md"));
    let other = add_plan(&service, test_plan("plans/billing.md"));
    let plan = service
        .update_plan_items(
            Some(boss),
            "plans/auth.md",
            vec![PlanItemInput {
                id: None,
                title: "Probe".into(),
            }],
        )
        .unwrap();
    let item = plan.items[0].id;
    let mut employee = service
        .prepare_employee(
            boss,
            Some(service.document().personas[0].id),
            "Job".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    employee.assignment_kind = waku_protocol::boss::PlanAssignmentKind::Research;
    employee.state = waku_protocol::boss::EmployeeLifecycle::Expired.into();
    let session = employee.session_id;
    service
        .update(|state| {
            state.employees.push(employee);
            Ok(())
        })
        .unwrap();
    // An item link needs a plan — the employee has none yet.
    assert!(
        service
            .set_employee_plan(session, None, Some(Some(item)))
            .is_err()
    );
    // Tag plan + item, then re-link the item only.
    service
        .set_employee_plan(session, Some(Some("auth.md".into())), Some(Some(item)))
        .unwrap();
    let employee = service.employee(session).unwrap();
    assert_eq!(employee.plan_id, Some(plan.id));
    assert_eq!(employee.item_id, Some(item));
    // Clearing just the item keeps the plan — the employee reads as
    // unallocated plan work.
    service
        .set_employee_plan(session, None, Some(None))
        .unwrap();
    let employee = service.employee(session).unwrap();
    assert_eq!(employee.plan_id, Some(plan.id));
    assert_eq!(employee.item_id, None);
    // Re-tagging the plan without restating the item drops to
    // unallocated.
    service
        .set_employee_plan(session, Some(Some("auth.md".into())), Some(Some(item)))
        .unwrap();
    service
        .set_employee_plan(session, Some(Some(other.to_string())), None)
        .unwrap();
    let employee = service.employee(session).unwrap();
    assert_eq!(employee.plan_id, Some(other));
    assert_eq!(employee.item_id, None);
    // An explicit null clears the tag outright.
    service
        .set_employee_plan(session, Some(None), None)
        .unwrap();
    let employee = service.employee(session).unwrap();
    assert_eq!(employee.plan_id, None);
    assert_eq!(employee.item_id, None);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn plan_groups_list_open_plans_by_child_activity() {
    let root = std::env::temp_dir().join(format!("boss-plan-groups-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            Ok(())
        })
        .unwrap();
    let draft = add_plan(&service, test_plan("plans/draft.md"));
    let approved = test_plan("plans/approved.md");
    let approved_id = add_plan(&service, approved);
    service
        .finalize_plan(
            "plans/approved.md",
            None,
            10,
            &test_review(&service, "plans/approved.md"),
        )
        .unwrap();
    let abandoned = test_plan("plans/dead.md");
    let abandoned_id = add_plan(&service, abandoned);
    service
        .finalize_plan(
            "plans/dead.md",
            None,
            5,
            &test_review(&service, "plans/dead.md"),
        )
        .unwrap();
    service
        .set_plan_outcome(Some(boss), "plans/dead.md", PlanOutcome::Abandoned)
        .unwrap();
    // No employees yet: the approved plan earns a row, the untagged
    // draft does not, and the abandoned plan has left for Finished.
    let groups = service.document();
    let groups = groups.plan_groups();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].plan.id, approved_id);
    // One employee tagged to the draft — work earns it a row.
    let employee = {
        let mut employee = service
            .prepare_employee(
                boss,
                Some(service.document().personas[0].id),
                "Job".into(),
                None,
                false,
                EmployeeGoal::Errand,
                None,
            )
            .unwrap();
        employee.plan_id = Some(draft);
        employee.created_at = Some(50);
        employee
    };
    service
        .update(|state| {
            state.employees.push(employee);
            Ok(())
        })
        .unwrap();
    let groups = service.document();
    let groups = groups.plan_groups();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].plan.id, draft, "fresher child activity leads");
    assert_eq!(groups[0].unallocated.len(), 1);
    assert_eq!(groups[1].plan.id, approved_id);
    // A second employee on the older plan out-ranks it once active.
    let employee = {
        let mut employee = service
            .prepare_employee(
                boss,
                Some(service.document().personas[0].id),
                "Other".into(),
                None,
                false,
                EmployeeGoal::Errand,
                None,
            )
            .unwrap();
        employee.plan_id = Some(approved_id);
        employee.created_at = Some(60);
        employee
    };
    service
        .update(|state| {
            state.employees.push(employee);
            Ok(())
        })
        .unwrap();
    let groups = service.document();
    let groups = groups.plan_groups();
    assert_eq!(groups[0].plan.id, approved_id);
    let _ = abandoned_id;
    fs::remove_dir_all(root).unwrap();
}
