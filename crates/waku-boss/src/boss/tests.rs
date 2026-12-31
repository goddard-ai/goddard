use super::test_support::test_ticket;
use super::*;
use std::fs;
use std::path::PathBuf;
use uuid::Uuid;
use waku_protocol::boss::{
    Assignment, BossIdentity, BossOperation, BossPersona, BossPlan, BossResult, BossState,
    EmployeeGoal, EmployeeLifecycle, OutcomeState, PermissionOverrides, PersonaDefaultRole,
    PersonaPermissions, shipped_persona_default,
};

#[test]
fn browse_urls_allow_http_and_https_only() {
    assert!(validate_browse_url("http://example.com").is_ok());
    assert!(validate_browse_url("https://example.com/path?q=1").is_ok());
    for url in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "ftp://example.com",
        "https://",
    ] {
        assert!(validate_browse_url(url).is_err(), "accepted {url}");
    }
}
use waku_protocol::boss::BossEmployee;
use waku_protocol::custom_commands::CustomCommandIcon;

#[test]
fn disabled_service_does_not_read_or_create_boss_storage() {
    let root = std::env::temp_dir().join(format!("boss-disabled-{}", Uuid::new_v4()));
    let service = BossService::disabled(root.clone());
    assert!(service.document().session_id.is_none());
    assert!(service.document().identity.id.is_nil());
    assert!(!root.exists());
}

#[test]
fn employee_names_reserve_leadership_names_across_restart_and_rename() {
    let root = std::env::temp_dir().join(format!("boss-names-{}", Uuid::new_v4()));
    let database = root.join("app.db");
    let service = BossService::open_database(root.clone(), database.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let mut employee = service
        .prepare_employee(
            boss,
            None,
            "Release checks".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    employee.identity.name = " atlas ".into();
    let mut unrelated = employee.clone();
    unrelated.session_id = Uuid::new_v4();
    unrelated.identity.id = unrelated.session_id;
    unrelated.identity.name = "Unrelated".into();
    let counsel_id = Uuid::new_v4();
    service
        .update(|state| {
            state.identity.name = "Atlas".into();
            state.counsel.identity = Some(BossIdentity {
                id: counsel_id,
                name: "ATLAS".into(),
                avatar_seed: "keep".into(),
                avatar_style: Default::default(),
            });
            state.employees.push(unrelated.clone());
            std::sync::Arc::make_mut(&mut state.retired_employees).push(employee.clone());
            Ok(())
        })
        .unwrap();
    drop(service);

    let service = BossService::disabled_database(root.clone(), database.clone());
    service.activate().unwrap();
    let document = service.document();
    let counsel = document.counsel.identity.as_ref().unwrap();
    let retired = &document.retired_employees[0];
    assert_eq!(document.identity.name, "Atlas");
    assert_eq!(counsel.id, counsel_id);
    assert_eq!(counsel.avatar_seed, "keep");
    assert_eq!(document.employees[0].identity, unrelated.identity);
    assert_eq!(retired.identity.id, employee.identity.id);
    assert!(validate_employee_name(&document, &retired.identity.name).is_ok());
    assert!(!same_identity_name(&counsel.name, "Atlas"));

    for name in [&counsel.name, &retired.identity.name] {
        assert!(
            service
                .handle(
                    None,
                    BossOperation::Rename {
                        name: format!(" {} ", name.to_uppercase()),
                    }
                )
                .is_err()
        );
    }
    assert!(
        service
            .handle(
                None,
                BossOperation::RenameEmployee {
                    session_id: unrelated.session_id,
                    name: counsel.name.to_uppercase(),
                }
            )
            .is_err()
    );
    let mut renamed = document.counsel.clone();
    renamed.identity.as_mut().unwrap().name = " atlas ".into();
    assert!(
        service
            .save_counsel(renamed.revision, renamed, None)
            .is_err()
    );
    assert_eq!(service.document().revision, document.revision);
    drop(service);

    let reopened = BossService::open_database(root.clone(), database)
        .unwrap()
        .document();
    assert_eq!(reopened.counsel.identity.as_ref(), Some(counsel));
    assert_eq!(reopened.retired_employees[0].identity, retired.identity);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn default_leadership_names_are_reserved_from_each_other_and_employees() {
    for name in BOSS_NAMES {
        assert!(!COUNSEL_NAMES.contains(&name));
        assert!(!EMPLOYEE_NAMES.contains(&name));
    }
    for name in COUNSEL_NAMES {
        assert!(!EMPLOYEE_NAMES.contains(&name));
    }
}

#[test]
fn employee_names_are_distinct_until_the_pool_is_held() {
    let mut cursor = 0;
    let mut held = Vec::new();
    for _ in EMPLOYEE_NAMES {
        let name = employee_human_name(held.iter().map(String::as_str), &mut cursor);
        assert!(EMPLOYEE_NAMES.contains(&name.as_str()));
        assert!(!held.contains(&name));
        held.push(name);
    }
    let suffixed = employee_human_name(held.iter().map(String::as_str), &mut cursor);
    assert!(!held.contains(&suffixed));
    assert!(suffixed.ends_with('.'));
}

#[test]
fn employee_names_prefer_unused_initials_until_the_alphabet_is_held() {
    let mut cursor = 0;
    let mut held = Vec::new();
    let mut initials = std::collections::HashSet::new();
    let initial_capacity = EMPLOYEE_NAMES
        .iter()
        .filter_map(|name| name.as_bytes().first().copied())
        .collect::<std::collections::HashSet<_>>()
        .len()
        .min(26);

    for _ in 0..initial_capacity {
        let name = employee_human_name(held.iter().map(String::as_str), &mut cursor);
        let initial = name.as_bytes()[0].to_ascii_uppercase();
        assert!(
            initials.insert(initial),
            "duplicate initial in {held:?} + {name}"
        );
        held.push(name);
    }

    let repeated = employee_human_name(held.iter().map(String::as_str), &mut cursor);
    assert!(initials.contains(&repeated.as_bytes()[0].to_ascii_uppercase()));
}

#[test]
fn employee_names_reuse_the_only_free_name_and_skip_held_suffixes() {
    let mut cursor = 0;
    let free = EMPLOYEE_NAMES[0];
    assert_eq!(
        employee_human_name(EMPLOYEE_NAMES.iter().copied().skip(1), &mut cursor),
        free
    );
    let mut held: Vec<String> = EMPLOYEE_NAMES.iter().map(|name| name.to_string()).collect();
    for base in EMPLOYEE_NAMES {
        for initial in 'A'..='Z' {
            held.push(format!("{base} {initial}."));
        }
    }
    let name = employee_human_name(held.iter().map(String::as_str), &mut cursor);
    assert!(!held.contains(&name));
    assert!(name.ends_with(" AA."));
}

#[test]
fn employee_summon_batch_names_are_distinct_across_a_restart() {
    let root = std::env::temp_dir().join(format!("boss-name-rotation-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            Ok(())
        })
        .unwrap();
    let persona = service.document().personas[0].id;
    let first = service
        .prepare_employee(
            boss,
            Some(persona),
            "One".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    service.add_employee(first.clone()).unwrap();
    drop(service);

    let reopened = BossService::open(root.clone()).unwrap();
    let second = reopened
        .prepare_employee(
            boss,
            Some(persona),
            "Two".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    assert_ne!(first.identity.name, second.identity.name);
    reopened.add_employee(second).unwrap();
    let mut batch = Vec::new();
    for index in 0..32 {
        let employee = reopened
            .prepare_employee(
                boss,
                Some(persona),
                format!("Job {index}"),
                None,
                false,
                EmployeeGoal::Actor,
                None,
            )
            .unwrap();
        batch.push(employee);
    }
    for employee in batch {
        reopened.add_employee(employee).unwrap();
    }
    let state = reopened.document();
    let names: std::collections::HashSet<_> = state
        .employees
        .iter()
        .map(|employee| employee.identity.name.as_str())
        .collect();
    assert_eq!(names.len(), state.employees.len());
    assert!(names.iter().all(|name| EMPLOYEE_NAMES.contains(name)));
    fs::remove_dir_all(root).unwrap();
}

/// The Goals page stamps `goals_viewed_at` when it opens — the sidebar
/// row's unread dot compares goal finishes against it, so only an owner
/// may stamp.
#[test]
fn mark_tasks_viewed_stamps_the_clock_and_is_owner_only() {
    let root = std::env::temp_dir().join(format!("boss-viewed-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    assert_eq!(service.document().goals_viewed_at, None);
    assert!(
        service
            .handle(Some(Uuid::new_v4()), BossOperation::MarkGoalsViewed)
            .is_err()
    );
    service
        .handle(None, BossOperation::MarkGoalsViewed)
        .unwrap();
    let stamped = service.document().goals_viewed_at;
    assert!(stamped.is_some());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn default_boss_persona_prioritizes_delegation_and_commit_verification() {
    let state = fresh_state();
    let boss = state
        .personas
        .iter()
        .find(|persona| persona.id == state.persona_id)
        .unwrap();

    assert!(boss.markdown.contains("promptly assign execution"));
    assert!(boss.markdown.contains("Keep ownership and outcomes clear"));
    assert!(
        boss.markdown
            .contains("Tag an assignment as finishes only when")
    );
    assert!(
        boss.markdown
            .contains("Actively create and refine reusable personas")
    );
    assert!(boss.markdown.contains("An outcome is complete only when"));
    assert!(
        boss.markdown
            .contains("grant it to employees only when their work requires")
    );
}

#[test]
fn boss_can_set_and_clear_employee_icon_override() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let session_id = Uuid::new_v4();
    service
        .update(|state| {
            state.employees.push(BossEmployee {
                number: None,
                controller_id: None,
                purpose: None,
                assignment_kind: Default::default(),
                plan_binding: None,
                plan_readiness: None,
                plan_blockers: Vec::new(),
                session_id,
                supervisor_id: state.identity.id,
                identity: BossIdentity {
                    id: session_id,
                    name: "Nova".into(),
                    avatar_seed: session_id.to_string(),
                    avatar_style: Default::default(),
                },
                job_title: "Research".into(),
                persona_id: state.personas[0].id,
                work_goal: EmployeeGoal::Actor,
                created_at: None,
                icon: None,
                permissions: PersonaPermissions::default(),
                boss_authority: false,
                pinned_files: Vec::new(),
                workspace_transition: false,
                expired_at: None,
                retired_at: None,
                needs_attention: false,
                attention_viewed_at: None,
                blocker: None,
                blocker_event_id: None,
                cancelled: false,
                expiry: None,
                state: EmployeeLifecycle::Working.into(),
                ticket: None,
                queued_at: None,
                request_id: None,
                request_fingerprint: None,
                plan_id: None,
                item_id: None,
                assignment: None,
            });
            Ok(())
        })
        .unwrap();
    service
        .handle(
            None,
            BossOperation::SetEmployeeIcon {
                session_id,
                icon: Some(CustomCommandIcon::Star),
            },
        )
        .unwrap();
    assert_eq!(
        service.document().employees[0].icon,
        Some(CustomCommandIcon::Star)
    );
    service
        .handle(
            None,
            BossOperation::SetEmployeeIcon {
                session_id,
                icon: None,
            },
        )
        .unwrap();
    assert_eq!(service.document().employees[0].icon, None);
    assert!(
        service
            .handle(
                None,
                BossOperation::SetEmployeeIcon {
                    session_id,
                    icon: Some(CustomCommandIcon::Bot),
                },
            )
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn personas_reject_icons_outside_the_employee_set() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let mut persona = service.document().personas[0].clone();
    persona.icon = Some(CustomCommandIcon::Bot);
    assert!(
        service
            .handle(
                None,
                BossOperation::UpsertPersona {
                    persona: persona.clone().into()
                },
            )
            .is_err()
    );
    persona.icon = Some(CustomCommandIcon::Search);
    assert!(
        service
            .handle(
                None,
                BossOperation::UpsertPersona {
                    persona: persona.into()
                }
            )
            .is_ok()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn updates_that_change_nothing_skip_the_persona_write_set() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let revision = service.document().revision;
    // A change that lands nothing bumps no revision and writes nothing.
    service.update(|_| Ok(())).unwrap();
    assert_eq!(service.document().revision, revision);
    // A real update rewrites boss.json but leaves a persona file whose
    // content already matches the state untouched.
    let state = service.document();
    let persona_file = root.join(format!(
        "files/personas/{}/PERSONA.md",
        state.personas[0].id
    ));
    fs::write(&persona_file, b"locally edited").unwrap();
    service.set_session_id(Uuid::new_v4()).unwrap();
    assert_eq!(fs::read_to_string(&persona_file).unwrap(), "locally edited");
    // A persona change still reaches disk.
    let mut upsert = BossPersonaUpsert::from(service.document().personas[0].clone());
    upsert.markdown = "revised persona".into();
    service
        .handle(None, BossOperation::UpsertPersona { persona: upsert })
        .unwrap();
    assert_eq!(
        fs::read_to_string(&persona_file).unwrap(),
        format!(
            "{}\n\nrevised persona",
            shipped_persona_default(PersonaDefaultRole::Employee).markdown
        )
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn file_writes_bump_the_revision_and_notify() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let notifications = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let count = notifications.clone();
    service.set_task_notifier(std::sync::Arc::new(move || {
        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }));
    // File and folder writes land outside BossState, so `update`'s
    // change detection sees nothing — they still owe subscribers the
    // revision bump that re-arms cached document reads.
    let revision = service.document().revision;
    service
        .handle(
            None,
            BossOperation::WriteFile {
                path: "plans/auth.md".into(),
                content: "draft".into(),
            },
        )
        .unwrap();
    assert_eq!(service.document().revision, revision + 1);
    assert_eq!(notifications.load(std::sync::atomic::Ordering::Relaxed), 1);
    service
        .handle(
            None,
            BossOperation::CreateFolder {
                path: "guides".into(),
            },
        )
        .unwrap();
    assert_eq!(service.document().revision, revision + 2);
    assert_eq!(notifications.load(std::sync::atomic::Ordering::Relaxed), 2);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persona_icon_updates_distinguish_omission_from_null() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let mut upsert = BossPersonaUpsert::from(service.document().personas[0].clone());
    upsert.icon = Some(Some(CustomCommandIcon::Eye));
    service
        .handle(None, BossOperation::UpsertPersona { persona: upsert })
        .unwrap();
    assert_eq!(
        service.document().personas[0].icon,
        Some(CustomCommandIcon::Eye)
    );
    // An omitted field preserves the stored default.
    let mut upsert = BossPersonaUpsert::from(service.document().personas[0].clone());
    upsert.markdown = "revised".into();
    upsert.icon = None;
    service
        .handle(None, BossOperation::UpsertPersona { persona: upsert })
        .unwrap();
    assert_eq!(
        service.document().personas[0].icon,
        Some(CustomCommandIcon::Eye)
    );
    // Null clears it.
    let mut upsert = BossPersonaUpsert::from(service.document().personas[0].clone());
    upsert.icon = Some(None);
    service
        .handle(None, BossOperation::UpsertPersona { persona: upsert })
        .unwrap();
    assert_eq!(service.document().personas[0].icon, None);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn summon_icon_snapshots_the_resolved_explicit_choice() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            Ok(())
        })
        .unwrap();
    let persona = service.document().personas[0].id;
    // Neither a summon icon nor a persona default — the explicit field
    // stays unset so the title heuristic owns the render.
    let plain = service
        .prepare_employee(
            boss,
            Some(persona),
            "Research".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    assert_eq!(plain.icon, None);
    // A summon override wins over the persona default and lands as a
    // snapshot on the employee record.
    let overridden = service
        .prepare_employee(
            boss,
            Some(persona),
            "Research".into(),
            None,
            false,
            EmployeeGoal::Actor,
            Some(CustomCommandIcon::FolderSearch),
        )
        .unwrap();
    assert_eq!(overridden.icon, Some(CustomCommandIcon::FolderSearch));
    // A configured persona default snapshots onto new summons.
    let mut upsert = BossPersonaUpsert::from(service.document().personas[0].clone());
    upsert.icon = Some(Some(CustomCommandIcon::Eye));
    service
        .handle(None, BossOperation::UpsertPersona { persona: upsert })
        .unwrap();
    let inherited = service
        .prepare_employee(
            boss,
            Some(persona),
            "Research".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    assert_eq!(inherited.icon, Some(CustomCommandIcon::Eye));
    // Later persona edits do not reach the earlier snapshot.
    let mut upsert = BossPersonaUpsert::from(service.document().personas[0].clone());
    upsert.icon = Some(Some(CustomCommandIcon::Lock));
    service
        .handle(None, BossOperation::UpsertPersona { persona: upsert })
        .unwrap();
    assert_eq!(inherited.icon, Some(CustomCommandIcon::Eye));
    // An identifier outside the employee set fails before any record.
    assert!(
        service
            .prepare_employee(
                boss,
                Some(persona),
                "Research".into(),
                None,
                false,
                EmployeeGoal::Actor,
                Some(CustomCommandIcon::Bot),
            )
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn identity_personas_and_files_survive_restart() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let state = service.document();
    service
        .handle(
            None,
            BossOperation::WriteFile {
                path: "memory/work/notes.md".into(),
                content: "Remember the release deadline".into(),
            },
        )
        .unwrap();
    drop(service);
    let restored = BossService::open(root.clone()).unwrap();
    assert_eq!(restored.document().identity.id, state.identity.id);
    assert_eq!(
        restored.document().identity.avatar_seed,
        state.identity.avatar_seed
    );
    assert!(
        root.join(format!("files/personas/{}/PERSONA.md", state.persona_id))
            .is_file()
    );
    assert!(
        matches!(restored.handle(None, BossOperation::ReadFile { path: "memory/work/notes.md".into() }).unwrap(), BossResult::File { content, .. } if content == "Remember the release deadline")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn deliverable_policy_reaches_existing_personas_and_supervisor_reports_stay_internal() {
    let root = std::env::temp_dir().join(format!("boss-deliverable-policy-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let state = service.document();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let persona = state.personas[0].id;
    // A custom/reusable persona still receives the current audience policy.
    service
        .update(|state| {
            state.personas[0].markdown = "Investigate implementation details.".into();
            Ok(())
        })
        .unwrap();
    let employee = service
        .prepare_employee(
            boss,
            Some(persona),
            "Investigator".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    let session = employee.session_id;
    service
        .update(|state| {
            state.employees.push(employee);
            Ok(())
        })
        .unwrap();
    let prompt = service.prompt_with_context(session, "Audit the implementation".into());
    assert!(prompt.contains("the canonical Employee base"));
    assert!(prompt.contains("Publish a requested user-facing artifact"));
    assert!(prompt.contains("Put substantial reports and text artifacts in your transcript"));
    assert!(prompt.contains("plain language with a descriptive title"));
    assert!(service.authorize_transcript(Some(boss), session).is_ok());
    assert!(service.document().deliverables.is_empty());
    let boss_prompt = service.prompt_with_context(boss, "Coordinate".into());
    assert!(
        boss_prompt.contains("Do not publish internal research merely because it could be useful")
    );
    assert!(!boss_prompt.contains("Publish useful employee outputs"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn employees_can_read_only_pinned_documents_and_cannot_mutate_personas() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let state = service.document();
    let session_id = Uuid::new_v4();
    service
        .update(|state| {
            state.employees.push(BossEmployee {
                number: None,
                controller_id: None,
                purpose: None,
                assignment_kind: Default::default(),
                plan_binding: None,
                plan_readiness: None,
                plan_blockers: Vec::new(),
                session_id,
                supervisor_id: Uuid::new_v4(),
                identity: BossIdentity {
                    id: session_id,
                    name: "Release".into(),
                    avatar_seed: session_id.to_string(),
                    avatar_style: Default::default(),
                },
                job_title: "Release".into(),
                persona_id: state.personas[0].id,
                work_goal: EmployeeGoal::Actor,
                created_at: None,
                icon: None,
                permissions: PersonaPermissions {
                    ..Default::default()
                },
                boss_authority: false,
                pinned_files: vec!["docs/release.md".into(), "memory/work/old.md".into()],
                workspace_transition: false,
                expired_at: None,
                retired_at: None,
                needs_attention: false,
                attention_viewed_at: None,
                blocker: None,
                blocker_event_id: None,
                cancelled: false,
                expiry: None,
                state: EmployeeLifecycle::Working.into(),
                ticket: None,
                queued_at: None,
                request_id: None,
                request_fingerprint: None,
                plan_id: None,
                item_id: None,
                assignment: None,
            });
            Ok(())
        })
        .unwrap();
    for (path, content) in [
        ("docs/release.md", "public"),
        ("docs/private.md", "private"),
        ("memory/work/old.md", "legacy memory"),
    ] {
        service
            .handle(
                None,
                BossOperation::WriteFile {
                    path: path.into(),
                    content: content.into(),
                },
            )
            .unwrap();
    }
    assert!(
        service
            .handle(
                Some(session_id),
                BossOperation::ReadFile {
                    path: "docs/release.md".into()
                }
            )
            .is_ok()
    );
    for path in [
        "docs/private.md",
        "memory/work/old.md",
        "docs/../private.md",
        "../boss.json",
        "/etc/passwd",
    ] {
        assert!(
            service
                .handle(
                    Some(session_id),
                    BossOperation::ReadFile { path: path.into() }
                )
                .is_err()
        );
    }
    assert!(
        service
            .handle(
                Some(session_id),
                BossOperation::UpsertPersona {
                    persona: state.personas[0].clone().into()
                }
            )
            .is_err()
    );
    assert!(
        service
            .handle(
                Some(session_id),
                BossOperation::WriteFile {
                    path: "docs/release.md".into(),
                    content: "changed".into()
                }
            )
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn every_employee_reads_plans_regardless_of_persona() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    for (path, content) in [
        ("plans/auth.md", "auth plan"),
        ("plans/deep/draft.md", "nested plan"),
        ("docs/private.md", "private"),
        ("memory/work/secret.md", "secret"),
    ] {
        service
            .handle(
                None,
                BossOperation::WriteFile {
                    path: path.into(),
                    content: content.into(),
                },
            )
            .unwrap();
    }
    // A custom persona with no pins — the grant cannot come from the
    // persona or the employee record.
    let mut custom = BossPersonaUpsert::from(service.document().personas[0].clone());
    custom.id = Uuid::nil();
    custom.name = "Auditor".into();
    service
        .handle(None, BossOperation::UpsertPersona { persona: custom })
        .unwrap();
    let boss_persona = service.document().persona_id;
    let default_persona = service.document().employee_persona_id.unwrap();
    let custom_persona = service
        .document()
        .personas
        .iter()
        .find(|persona| persona.name == "Auditor")
        .unwrap()
        .id;
    let mut employees = Vec::new();
    for persona_id in [default_persona, custom_persona] {
        let session_id = Uuid::new_v4();
        service
            .update(|state| {
                state.employees.push(BossEmployee {
                    number: None,
                    controller_id: None,
                    purpose: None,
                    assignment_kind: Default::default(),
                    plan_binding: None,
                    plan_readiness: None,
                    plan_blockers: Vec::new(),
                    session_id,
                    supervisor_id: Uuid::new_v4(),
                    identity: BossIdentity {
                        id: session_id,
                        name: "Employee".into(),
                        avatar_seed: session_id.to_string(),
                        avatar_style: Default::default(),
                    },
                    job_title: "Employee".into(),
                    persona_id,
                    work_goal: EmployeeGoal::Actor,
                    created_at: None,
                    icon: None,
                    permissions: PersonaPermissions::default(),
                    boss_authority: false,
                    pinned_files: Vec::new(),
                    workspace_transition: false,
                    expired_at: None,
                    retired_at: None,
                    needs_attention: false,
                    attention_viewed_at: None,
                    blocker: None,
                    blocker_event_id: None,
                    cancelled: false,
                    expiry: None,
                    state: EmployeeLifecycle::Working.into(),
                    ticket: None,
                    queued_at: None,
                    request_id: None,
                    request_fingerprint: None,
                    plan_id: None,
                    item_id: None,
                    assignment: None,
                });
                Ok(())
            })
            .unwrap();
        employees.push(session_id);
    }
    for session_id in &employees {
        let caller = Some(*session_id);
        // plans/ opens for every persona, including nested documents
        // and the legacy memory/plans spelling.
        for path in [
            "plans/auth.md",
            "plans/deep/draft.md",
            "memory/plans/auth.md",
        ] {
            assert!(
                matches!(
                    service.handle(caller, BossOperation::ReadFile { path: path.into() }),
                    Ok(BossResult::File { .. })
                ),
                "{path} should be readable"
            );
        }
        let BossResult::Files { files } = service
            .handle(
                caller,
                BossOperation::ListFiles {
                    path: "plans".into(),
                },
            )
            .unwrap()
        else {
            panic!("listing plans should succeed")
        };
        assert!(files.iter().any(|file| file.path == "plans/auth.md"));
        let BossResult::Files { files } = service
            .handle(
                caller,
                BossOperation::ListFiles {
                    path: String::new(),
                },
            )
            .unwrap()
        else {
            panic!("listing the root should succeed")
        };
        assert!(
            files
                .iter()
                .any(|file| file.path == "plans" && file.directory)
        );
        // Nothing outside plans/ opens: unpinned documents, memory,
        // other personas' files, and writes all stay denied.
        for path in [
            "docs/private.md",
            "memory/work/secret.md",
            "boss.json",
            &format!("personas/{boss_persona}/PERSONA.md"),
        ] {
            assert!(
                service
                    .handle(caller, BossOperation::ReadFile { path: path.into() })
                    .is_err(),
                "{path} should be denied"
            );
        }
        assert!(
            service
                .handle(
                    caller,
                    BossOperation::WriteFile {
                        path: "plans/auth.md".into(),
                        content: "changed".into()
                    }
                )
                .is_err()
        );
    }
    // A session outside the roster still cannot read plans.
    assert!(
        service
            .handle(
                Some(Uuid::new_v4()),
                BossOperation::ReadFile {
                    path: "plans/auth.md".into()
                }
            )
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinks_cannot_escape_the_files_root() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    std::os::unix::fs::symlink(std::env::temp_dir(), root.join("files/outside")).unwrap();
    assert!(
        service
            .handle(
                None,
                BossOperation::WriteFile {
                    path: "outside/escape.md".into(),
                    content: "no".into()
                }
            )
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn delegation_cannot_expand_grants_and_expired_employees_cannot_delegate() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    let persona = service.document().personas[0].id;
    service
        .update(|state| {
            state.session_id = Some(boss);
            let persona = state
                .personas
                .iter_mut()
                .find(|entry| entry.id == persona)
                .unwrap();
            persona.permissions.summon_employees = true;
            Ok(())
        })
        .unwrap();
    let parent = service
        .prepare_employee(
            boss,
            Some(persona),
            "Release".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    let parent_id = parent.session_id;
    service
        .update(|state| {
            state.employees.push(parent);
            Ok(())
        })
        .unwrap();
    service
        .update(|state| {
            let persona = state
                .personas
                .iter_mut()
                .find(|entry| entry.id == persona)
                .unwrap();
            persona.permissions.computer_use = true;
            persona.permissions.integration_ids.push("linear".into());
            Ok(())
        })
        .unwrap();
    let child = service
        .prepare_employee(
            parent_id,
            Some(persona),
            "Child".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    assert!(!child.permissions.computer_use);
    assert!(child.permissions.integration_ids.is_empty());
    let child_id = child.session_id;
    service
        .update(|state| {
            state.employees.push(child);
            Ok(())
        })
        .unwrap();
    assert!(
        service
            .authorize_transcript(Some(parent_id), child_id)
            .is_ok()
    );
    assert!(service.authorize_transcript(Some(child_id), boss).is_err());
    assert!(
        service
            .authorize_transcript(Some(Uuid::new_v4()), child_id)
            .is_err()
    );
    let restarted = BossService::open(root.clone()).unwrap();
    assert!(
        restarted.require_active(child_id).is_err(),
        "interrupted employees cannot resume before cleanup"
    );
    drop(restarted);
    assert!(service.expire(parent_id).unwrap().is_some());
    assert!(service.expire(parent_id).unwrap().is_none());
    assert!(
        service
            .prepare_employee(
                parent_id,
                Some(persona),
                "Again".into(),
                None,
                false,
                EmployeeGoal::Actor,
                None
            )
            .is_err()
    );
    assert!(service.require_active(parent_id).is_err());
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn summon_overrides_replace_persona_grants_and_stay_clamped_for_employees() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    let persona = service.document().personas[0].id;
    service
        .update(|state| {
            state.session_id = Some(boss);
            let persona = state
                .personas
                .iter_mut()
                .find(|entry| entry.id == persona)
                .unwrap();
            persona.permissions.summon_employees = true;
            persona.permissions.integration_ids = vec!["linear".into()];
            Ok(())
        })
        .unwrap();
    // Each `Some` replaces the persona grant; omitted fields inherit.
    let employee = service
        .prepare_employee(
            boss,
            Some(persona),
            "Release".into(),
            Some(PermissionOverrides {
                computer_use: Some(true),
                ..Default::default()
            }),
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    assert!(employee.permissions.computer_use);
    assert!(employee.permissions.summon_employees);
    assert_eq!(employee.permissions.integration_ids, vec!["linear"]);
    let parent_id = employee.session_id;
    service
        .update(|state| {
            state.employees.push(employee);
            Ok(())
        })
        .unwrap();
    // An employee summoner's overrides cannot widen past its own grants.
    let child = service
        .prepare_employee(
            parent_id,
            Some(persona),
            "Child".into(),
            Some(PermissionOverrides {
                computer_use: Some(true),
                summon_employees: Some(false),
                ..Default::default()
            }),
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    assert!(child.permissions.computer_use);
    assert!(!child.permissions.summon_employees);
    // The boss rewrites a live employee's grants field by field.
    service
        .set_employee_permissions(
            Some(boss),
            parent_id,
            PermissionOverrides {
                computer_use: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
    let updated = service.employee(parent_id).unwrap();
    assert!(!updated.permissions.computer_use);
    assert!(updated.permissions.summon_employees);
    // The same edit from an employee supervisor clamps to its grants.
    let child_id = child.session_id;
    service
        .update(|state| {
            state.employees.push(child);
            Ok(())
        })
        .unwrap();
    service
        .set_employee_permissions(
            Some(parent_id),
            child_id,
            PermissionOverrides {
                integration_ids: Some(vec!["github".into()]),
                computer_use: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    let child = service.employee(child_id).unwrap();
    assert!(child.permissions.integration_ids.is_empty());
    assert!(!child.permissions.computer_use);
    fs::remove_dir_all(root).unwrap();
}

/// The summon-time Boss grant: only the boss or a human issues it, it
/// unlocks owner-level surfaces for the live admission, and it dies
/// with that admission — expiry suspends it and re-admission clears it.
#[test]
fn boss_authority_is_summon_scoped_unclamped_and_nonpersistent() {
    let root = std::env::temp_dir().join(format!("boss-auth-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    let persona = service.document().personas[0].id;
    let researcher = service.document().specialist_persona_ids[&PersonaDefaultRole::Researcher];
    service
        .update(|state| {
            state.session_id = Some(boss);
            let persona = state
                .personas
                .iter_mut()
                .find(|entry| entry.id == persona)
                .unwrap();
            persona.permissions.summon_employees = true;
            persona.permissions.integration_ids = vec!["linear".into()];
            Ok(())
        })
        .unwrap();
    // A plain summon leaves the record ungranted and the employee
    // confined to its supervisor's reach.
    let plain = service
        .prepare_employee(
            boss,
            Some(persona),
            "Plain".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    assert!(!plain.boss_authority);
    let plain_id = plain.session_id;
    service
        .update(|state| {
            state.employees.push(plain);
            Ok(())
        })
        .unwrap();
    assert!(!service.has_boss_authority(plain_id));
    assert!(service.authorize_transcript(Some(plain_id), boss).is_err());
    assert!(
        service
            .set_resource_policy(Some(plain_id), 0, Vec::new(), None)
            .is_err()
    );
    // An employee caller — even one that may summon — cannot mint it.
    assert!(
        service
            .prepare_employee(
                plain_id,
                Some(persona),
                "Claim".into(),
                None,
                true,
                EmployeeGoal::Actor,
                None,
            )
            .is_err()
    );
    // The boss's summon carries it onto the record; deliberately deny
    // the deputy the delegate grant so its reach is authority alone.
    let deputy = service
        .prepare_employee(
            boss,
            Some(persona),
            "Deputy".into(),
            Some(PermissionOverrides {
                summon_employees: Some(false),
                ..Default::default()
            }),
            true,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    assert!(deputy.boss_authority);
    assert!(!deputy.permissions.summon_employees);
    let deputy_id = deputy.session_id;
    service
        .update(|state| {
            state.employees.push(deputy);
            Ok(())
        })
        .unwrap();
    assert!(service.has_boss_authority(deputy_id));
    assert!(
        service
            .authorize_transcript(Some(deputy_id), plain_id)
            .is_ok()
    );
    assert!(
        service
            .set_resource_policy(Some(deputy_id), 0, Vec::new(), None)
            .is_ok()
    );
    // A deputy summons like the boss — any persona, unclamped grants —
    // but cannot mint the grant for a new employee.
    let child = service
        .prepare_employee(
            deputy_id,
            Some(researcher),
            "Child".into(),
            Some(PermissionOverrides {
                integration_ids: Some(vec!["github".into()]),
                ..Default::default()
            }),
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    assert_eq!(child.persona_id, researcher);
    assert_eq!(child.permissions.integration_ids, vec!["github"]);
    assert!(!child.boss_authority);
    assert!(
        service
            .prepare_employee(
                deputy_id,
                Some(persona),
                "Heir".into(),
                None,
                true,
                EmployeeGoal::Actor,
                None,
            )
            .is_err()
    );
    // Grant editing cannot touch the flag — the override surface has
    // no field for it, and an edit leaves the summon-fixed value.
    service
        .set_employee_permissions(
            Some(boss),
            deputy_id,
            PermissionOverrides {
                computer_use: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(service.employee(deputy_id).unwrap().boss_authority);
    assert!(
        service
            .employee(deputy_id)
            .unwrap()
            .permissions
            .computer_use
    );
    // Expiry suspends the grant in place; re-admission clears it, so
    // the revived employee runs its next assignment without it.
    service.expire(deputy_id).unwrap();
    assert!(!service.has_boss_authority(deputy_id));
    service
        .requeue_employee(deputy_id, test_ticket(None), |_| {})
        .unwrap();
    let revived = service.employee(deputy_id).unwrap();
    assert!(!revived.boss_authority);
    assert!(!service.has_boss_authority(deputy_id));
    assert!(
        service
            .authorize_transcript(Some(deputy_id), plain_id)
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

/// A granted employee hears its authority in its composed prompt.
#[test]
fn boss_authority_summon_reaches_the_employee_prompt() {
    let root = std::env::temp_dir().join(format!("boss-auth-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let deputy = service
        .prepare_employee(
            boss,
            None,
            "Deputy".into(),
            None,
            true,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    let plain = service
        .prepare_employee(
            boss,
            None,
            "Plain".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    let plain_id = plain.session_id;
    let deputy_id = deputy.session_id;
    service
        .update(|state| {
            state.employees.extend([plain, deputy]);
            Ok(())
        })
        .unwrap();
    let granted = service.prompt_with_context(deputy_id, "start".into());
    assert!(granted.contains("also granted Boss authority"));
    let ungranted = service.prompt_with_context(plain_id, "start".into());
    assert!(!ungranted.contains("Boss authority"));
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn employee_job_titles_and_human_names_survive_legacy_migration() {
    let root = std::env::temp_dir().join(format!("boss-names-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let supervisor = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(supervisor);
            Ok(())
        })
        .unwrap();
    let persona = service.document().personas[0].id;
    let employee = service
        .prepare_employee(
            supervisor,
            Some(persona),
            "Release engineer".into(),
            None,
            false,
            EmployeeGoal::Actor,
            None,
        )
        .unwrap();
    assert_eq!(employee.job_title, "Release engineer");
    assert_ne!(employee.identity.name, employee.job_title);
    let human_name = employee.identity.name.clone();
    service
        .update(|state| {
            state.employees.push(employee);
            Ok(())
        })
        .unwrap();
    drop(service);
    let restored = BossService::open(root.clone()).unwrap();
    assert_eq!(restored.document().employees[0].identity.name, human_name);
    assert_eq!(
        restored.document().employees[0].job_title,
        "Release engineer"
    );
    drop(restored);
    let path = root.join("boss.json");
    let mut legacy: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    legacy["employees"][0]
        .as_object_mut()
        .unwrap()
        .remove("jobTitle");
    legacy["employees"][0]["identity"]["name"] = "Release engineer".into();
    fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let migrated = BossService::open(root.clone()).unwrap();
    assert_eq!(
        migrated.document().employees[0].job_title,
        "Release engineer"
    );
    let migrated_name = migrated.document().employees[0].identity.name.clone();
    assert!(
        EMPLOYEE_NAMES.contains(&migrated_name.as_str()),
        "migration draws a fresh name from the rotation: {migrated_name}"
    );
    let operation: BossOperation = serde_json::from_value(serde_json::json!({
        "type": "summon", "workGoal": "actor", "personaId": persona, "name": "Release engineer",
        "prompt": "Check release", "project": "/project"
    }))
    .unwrap();
    assert!(
        matches!(operation, BossOperation::Summon { job_title, .. } if job_title == "Release engineer")
    );
    drop(migrated);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn speak_parts_authorizes_and_bounds_fragments() {
    let root = std::env::temp_dir().join(format!("boss-speak-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            Ok(())
        })
        .unwrap();
    // Humans and the boss session may speak; other callers may not.
    assert!(service.speak_parts(None, vec!["Heads up".into()]).is_ok());
    assert!(
        service
            .speak_parts(Some(boss), vec!["Heads up".into()])
            .is_ok()
    );
    assert!(
        service
            .speak_parts(Some(Uuid::new_v4()), vec!["Heads up".into()])
            .is_err()
    );
    // Trimming normalizes; empties, oversize parts, and totals are refused.
    assert_eq!(
        service
            .speak_parts(None, vec![" a ".into(), "b".into()])
            .unwrap(),
        vec!["a".to_owned(), "b".to_owned()]
    );
    assert!(service.speak_parts(None, vec![]).is_err());
    assert!(service.speak_parts(None, vec![" ".into()]).is_err());
    assert!(
        service
            .speak_parts(None, vec!["x".repeat(MAX_SPEECH_PART_CHARS + 1)])
            .is_err()
    );
    assert!(
        service
            .speak_parts(None, vec!["ok".into(); MAX_SPEECH_PARTS + 1])
            .is_err()
    );
    assert!(
        service
            .speak_parts(
                None,
                vec!["x".repeat(100); (MAX_SPEECH_TOTAL_CHARS / 100) + 1],
            )
            .is_err()
    );
    // `speak` is a runtime operation — the plain handler refuses it.
    assert!(
        service
            .handle(
                None,
                BossOperation::Speak {
                    parts: vec!["hi".into()],
                },
            )
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn deliverables_publish_dismiss_and_survive_restart() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let output = std::env::temp_dir().join(format!("boss-deliverable-{}", Uuid::new_v4()));
    fs::create_dir_all(&output).unwrap();
    let file = output.join("report.md");
    fs::write(&file, "report").unwrap();
    let file_path = file.to_string_lossy().into_owned();
    let dir_path = output.to_string_lossy().into_owned();
    let service = BossService::open(root.clone()).unwrap();

    let outcome = service
        .create_outcome(None, "Publish the report", "The report is available")
        .unwrap();

    // Only the boss or a human manages deliverables — an employee is refused.
    let employee_id = Uuid::new_v4();
    service
        .update(|state| {
            state.employees.push(BossEmployee {
                number: None,
                controller_id: None,
                purpose: None,
                assignment_kind: Default::default(),
                plan_binding: None,
                plan_readiness: None,
                plan_blockers: Vec::new(),
                session_id: employee_id,
                supervisor_id: Uuid::new_v4(),
                identity: BossIdentity {
                    id: employee_id,
                    name: "Release".into(),
                    avatar_seed: employee_id.to_string(),
                    avatar_style: Default::default(),
                },
                job_title: "Release".into(),
                persona_id: state.personas[0].id,
                work_goal: EmployeeGoal::Actor,
                created_at: None,
                icon: None,
                permissions: PersonaPermissions::default(),
                boss_authority: false,
                pinned_files: Vec::new(),
                workspace_transition: false,
                expired_at: None,
                retired_at: None,
                needs_attention: false,
                attention_viewed_at: None,
                blocker: None,
                blocker_event_id: None,
                cancelled: false,
                expiry: None,
                state: EmployeeLifecycle::Working.into(),
                ticket: None,
                queued_at: None,
                request_id: None,
                request_fingerprint: None,
                plan_id: None,
                item_id: None,
                assignment: Some(Assignment {
                    outcome_id: outcome.id,
                    delivery: None,
                    after_success: String::new(),
                    finishes_outcome: true,
                    prerequisites: Vec::new(),
                }),
            });
            state.outcomes[0].finishing_assignment = Some(employee_id);
            Ok(())
        })
        .unwrap();
    let chat_id = Uuid::new_v4();
    let prompt_id = Uuid::new_v4();
    service.set_session_id(chat_id).unwrap();
    service
        .seed_chat_request(
            waku_protocol::boss_chat::Prompt {
                id: prompt_id,
                text: "Publish the report".into(),
                submitted_at: 1,
                project_id: None,
                reply_to: None,
                reply_appearance: None,
                reply_excerpt: None,
                routing: waku_protocol::boss_chat::Routing::Pending,
            },
            chat_id,
        )
        .unwrap();
    service
        .update(|state| {
            let employee = state
                .employees
                .iter()
                .find(|entry| entry.session_id == employee_id)
                .unwrap()
                .clone();
            crate::boss_chat::attach_employee(state, Some(prompt_id), &employee, None);
            Ok(())
        })
        .unwrap();
    // Sidebar affordances stay owner-gated for employees; publish is
    // refused too until the employee has an assigned workspace.
    for op in [
        BossOperation::PublishDeliverable {
            path: file_path.clone(),
            name: None,
            reference: false,
        },
        BossOperation::DismissDeliverable { id: Uuid::nil() },
        BossOperation::PinDeliverable {
            id: Uuid::nil(),
            pinned: true,
        },
        BossOperation::SweepDeliverable {
            id: Uuid::nil(),
            dormant: true,
        },
        BossOperation::ArchiveDeliverable {
            id: Uuid::nil(),
            archived: true,
        },
        BossOperation::MarkDeliverableViewed { id: Uuid::nil() },
    ] {
        assert!(service.handle(Some(employee_id), op).is_err());
    }
    // With an assigned workspace the employee publishes its own outputs —
    // paths outside it are still refused.
    service.set_project_context(employee_id, output.clone());
    let outside = std::env::temp_dir().join(format!("boss-foreign-{}", Uuid::new_v4()));
    fs::create_dir_all(&outside).unwrap();
    let foreign = outside.join("foreign.md");
    fs::write(&foreign, "not mine").unwrap();
    assert!(
        service
            .handle(
                Some(employee_id),
                BossOperation::PublishDeliverable {
                    path: foreign.to_string_lossy().into_owned(),
                    name: None,
                    reference: false,
                },
            )
            .is_err()
    );
    let result = service
        .handle(
            Some(employee_id),
            BossOperation::PublishDeliverable {
                path: file_path.clone(),
                name: Some("Employee Report".into()),
                reference: false,
            },
        )
        .unwrap();
    // Publish reports the stored record and the exact `deliverable:<id>`
    // reference form handoffs accept — the publisher could not otherwise
    // cite its artifact.
    let BossResult::DeliverablePublished {
        deliverable,
        reference,
    } = result
    else {
        panic!("publish must return the stored deliverable record");
    };
    let chat = service.document();
    assert_eq!(chat.chat_events.len(), 1);
    assert_eq!(chat.chat_events[0].request_id, prompt_id);
    assert_eq!(chat.chat_events[0].task_id, Some(employee_id));
    assert_eq!(
        chat.chat_events[0].content,
        waku_protocol::boss_chat::EventContent::Deliverable {
            deliverable_id: deliverable.id
        },
    );
    assert_eq!(deliverable.name, "Employee Report");
    assert_eq!(deliverable.source_path.as_deref(), Some(file_path.as_str()));
    assert!(!deliverable.directory);
    assert_eq!(reference, format!("deliverable:{}", deliverable.id));
    service
        .set_outcome_state(
            None,
            outcome.id,
            OutcomeState::Completed,
            Some("Published".into()),
        )
        .unwrap();
    let artifact_event = chat.chat_events[0].id;
    let completion = Uuid::new_v4();
    assert!(
        !service
            .record_chat_outcome(employee_id, completion, Some(2), outcome.id, "Checks passed".into())
            .unwrap()
    );
    let combined = service.document();
    assert_eq!(combined.chat_appearances, chat.chat_appearances);
    assert_eq!(combined.chat_events[1].parent_id, Some(artifact_event));

    use waku_protocol::boss_chat::{ChatReadPosition, ChatViewport};
    service
        .set_chat_viewport(
            None,
            Some(ChatViewport {
                first: artifact_event,
                last: artifact_event,
                at_tail: false,
                read_position: Some(ChatReadPosition { first_unread: None }),
            }),
            None,
        )
        .unwrap();
    assert!(
        !service
            .record_chat_outcome(employee_id, completion, Some(2), outcome.id, "Checks passed".into())
            .unwrap()
    );
    let later_completion = Uuid::new_v4();
    assert!(
        service
            .record_chat_outcome(employee_id, later_completion, Some(3), outcome.id, "Checks passed".into())
            .unwrap()
    );
    assert_eq!(
        service.document().chat_appearances.last().unwrap().id,
        later_completion
    );
    // Publishing is the only deliverable door that opens — the sidebar
    // affordances still refuse the employee.
    assert!(
        service
            .handle(
                Some(employee_id),
                BossOperation::PinDeliverable {
                    id: Uuid::nil(),
                    pinned: true,
                },
            )
            .is_err()
    );
    // Deliverables carry absolute paths to real outputs — relative paths and
    // missing files are both refused.
    assert!(
        service
            .handle(
                None,
                BossOperation::PublishDeliverable {
                    path: "outputs/report.md".into(),
                    name: None,
                    reference: false,
                },
            )
            .is_err()
    );
    assert!(
        service
            .handle(
                None,
                BossOperation::PublishDeliverable {
                    path: "/definitely/missing".into(),
                    name: None,
                    reference: false,
                },
            )
            .is_err()
    );

    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: file_path.clone(),
                name: None,
                reference: false,
            },
        )
        .unwrap();
    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: dir_path.clone(),
                name: Some("Deliverables".into()),
                reference: false,
            },
        )
        .unwrap();
    let state = service.document();
    assert_eq!(state.deliverables.len(), 2);
    let file_deliverable = state
        .deliverables
        .iter()
        .find(|deliverable| deliverable.source_path.as_deref() == Some(file_path.as_str()))
        .unwrap();
    assert_eq!(file_deliverable.name, "report.md");
    assert!(!file_deliverable.directory);
    let dir_deliverable = state
        .deliverables
        .iter()
        .find(|deliverable| deliverable.source_path.as_deref() == Some(dir_path.as_str()))
        .unwrap();
    assert_eq!(dir_deliverable.name, "Deliverables");
    assert!(dir_deliverable.directory);
    let file_id = file_deliverable.id;
    let file_created = file_deliverable.created_at;

    // Re-publishing refreshes the same deliverable rather than stacking rows.
    let result = service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: file_path.clone(),
                name: Some("Report".into()),
                reference: false,
            },
        )
        .unwrap();
    let BossResult::DeliverablePublished {
        deliverable: republished_result,
        reference: republished_reference,
    } = result
    else {
        panic!("publish must return the stored deliverable record");
    };
    assert_eq!(republished_result.id, file_id);
    assert_eq!(republished_reference, format!("deliverable:{file_id}"));
    let state = service.document();
    assert_eq!(state.deliverables.len(), 2);
    let republished = state
        .deliverables
        .iter()
        .find(|deliverable| deliverable.source_path.as_deref() == Some(file_path.as_str()))
        .unwrap();
    assert_eq!(republished.id, file_id);
    assert_eq!(republished.name, "Report");
    assert_eq!(republished.created_at, file_created);
    assert!(republished.updated_at >= file_created);

    // Sidebar affordances ride the same owner gate: pin, sweep, and
    // archive mutate the deliverable in place and refuse unknown ids.
    for op in [
        BossOperation::PinDeliverable {
            id: Uuid::new_v4(),
            pinned: true,
        },
        BossOperation::SweepDeliverable {
            id: Uuid::new_v4(),
            dormant: true,
        },
        BossOperation::ArchiveDeliverable {
            id: Uuid::new_v4(),
            archived: true,
        },
        BossOperation::MarkDeliverableViewed { id: Uuid::new_v4() },
    ] {
        assert!(service.handle(None, op).is_err());
    }
    service
        .handle(
            None,
            BossOperation::PinDeliverable {
                id: file_id,
                pinned: true,
            },
        )
        .unwrap();
    service
        .handle(
            None,
            BossOperation::SweepDeliverable {
                id: file_id,
                dormant: true,
            },
        )
        .unwrap();
    service
        .handle(
            None,
            BossOperation::ArchiveDeliverable {
                id: file_id,
                archived: true,
            },
        )
        .unwrap();
    let deliverable = service.document().deliverables[0].clone();
    assert_eq!(deliverable.id, file_id);
    assert!(deliverable.pinned_at.is_some());
    assert!(deliverable.dormant_at.is_some());
    assert!(deliverable.archived_at.is_some());
    // The same operations clear their flags — and unarchiving keeps the
    // row's other state.
    service
        .handle(
            None,
            BossOperation::ArchiveDeliverable {
                id: file_id,
                archived: false,
            },
        )
        .unwrap();
    service
        .handle(
            None,
            BossOperation::SweepDeliverable {
                id: file_id,
                dormant: false,
            },
        )
        .unwrap();
    let deliverable = service.document().deliverables[0].clone();
    assert_eq!(deliverable.archived_at, None);
    assert_eq!(deliverable.dormant_at, None);
    assert!(deliverable.pinned_at.is_some());

    // A fresh deliverable is unread until the owner opens it; re-publishing
    // refreshed content makes it unread again by leaving `viewed_at`
    // behind `updated_at`.
    assert_eq!(deliverable.viewed_at, None);
    service
        .handle(None, BossOperation::MarkDeliverableViewed { id: file_id })
        .unwrap();
    let deliverable = service.document().deliverables[0].clone();
    let viewed = deliverable.viewed_at.expect("opening stamps viewed_at");
    assert!(viewed >= deliverable.updated_at);
    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: file_path.clone(),
                name: None,
                reference: false,
            },
        )
        .unwrap();
    let deliverable = service.document().deliverables[0].clone();
    assert_eq!(deliverable.viewed_at, Some(viewed));
    assert!(deliverable.updated_at >= viewed);

    drop(service);
    let restored = BossService::open(root.clone()).unwrap();
    assert_eq!(restored.document().deliverables.len(), 2);
    assert!(
        restored
            .handle(
                None,
                BossOperation::DismissDeliverable { id: Uuid::new_v4() }
            )
            .is_err()
    );
    restored
        .handle(None, BossOperation::DismissDeliverable { id: file_id })
        .unwrap();
    assert_eq!(restored.document().deliverables.len(), 1);
    drop(restored);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(output).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn published_deliverables_survive_their_source_workspace() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    // A worktree-like source: a directory employee cleanup deletes with
    // the chat that produced it.
    let worktree = std::env::temp_dir().join(format!("boss-worktree-{}", Uuid::new_v4()));
    fs::create_dir_all(&worktree).unwrap();
    let report_path = worktree.join("report.md");
    fs::write(&report_path, "first draft").unwrap();
    let report = report_path.to_string_lossy().into_owned();
    let service = BossService::open(root.clone()).unwrap();

    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: report.clone(),
                name: None,
                reference: false,
            },
        )
        .unwrap();
    let state = service.document();
    let deliverable = state
        .deliverables
        .iter()
        .find(|deliverable| deliverable.source_path.as_deref() == Some(report.as_str()))
        .unwrap();
    // The record points at the daemon's copy, not the workspace file —
    // and remembers the source for provenance and re-publish.
    let stored_path = PathBuf::from(&deliverable.path);
    assert!(stored_path.starts_with(root.join("deliverables")));
    assert_eq!(deliverable.source_path.as_deref(), Some(report.as_str()));
    assert_eq!(fs::read_to_string(&stored_path).unwrap(), "first draft");

    // Re-publishing the same source refreshes the snapshot in place.
    fs::write(&report_path, "final draft").unwrap();
    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: report.clone(),
                name: None,
                reference: false,
            },
        )
        .unwrap();
    let state = service.document();
    assert_eq!(state.deliverables.len(), 1);
    assert_eq!(state.deliverables[0].id, deliverable.id);
    assert_eq!(fs::read_to_string(&stored_path).unwrap(), "final draft");

    // Archiving the employee's chat removes its worktree — the
    // deliverable still reads, across a daemon restart too.
    fs::remove_dir_all(&worktree).unwrap();
    assert_eq!(fs::read_to_string(&stored_path).unwrap(), "final draft");
    drop(service);
    let restored = BossService::open(root.clone()).unwrap();
    assert_eq!(fs::read_to_string(&stored_path).unwrap(), "final draft");
    assert_eq!(
        restored.document().deliverables[0].path,
        stored_path.to_string_lossy()
    );

    // Dismissing the record removes its snapshot with it.
    restored
        .handle(
            None,
            BossOperation::DismissDeliverable { id: deliverable.id },
        )
        .unwrap();
    assert!(!stored_path.exists());
    drop(restored);
    fs::remove_dir_all(root).unwrap();
}

/// A published plan document belongs to its planning flow, so the
/// daemon tags the record's `plan_id` and the deliverables listings
/// skip it. The tag keys on the registered `BossPlan` — an unrelated
/// `plans/` file or ordinary Markdown publishes untagged.
#[test]
fn publishing_a_registered_plan_document_tags_its_deliverable() {
    let root = std::env::temp_dir().join(format!("boss-plan-deliverable-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let copied_plan = Uuid::new_v4();
    let referenced_plan = Uuid::new_v4();
    service
        .update(|state| {
            for (id, plan_file) in [
                (copied_plan, "plans/auth.md"),
                (referenced_plan, "plans/billing.md"),
            ] {
                state.planning.push(BossPlan {
                    approved_revisions: Vec::new(),
                    id,
                    session_id: Uuid::new_v4(),
                    plan_file: plan_file.into(),
                    idea: "Plan".into(),
                    finalized_at: None,
                    items: Vec::new(),
                    outcome: None,
                    history: Vec::new(),
                });
            }
            Ok(())
        })
        .unwrap();
    for plan_file in ["plans/auth.md", "plans/billing.md", "plans/draft.md"] {
        let document = service.plan_document_path(plan_file).unwrap();
        fs::create_dir_all(document.parent().unwrap()).unwrap();
        fs::write(&document, format!("# {plan_file}")).unwrap();
    }
    let report = root.join("report.md");
    fs::write(&report, "report").unwrap();
    let report = report.to_string_lossy().into_owned();

    // Ordinary Markdown publishes untagged.
    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: report,
                name: None,
                reference: false,
            },
        )
        .unwrap();
    // `plans/draft.md` is a real document but no registered plan owns
    // it — a path under `plans/` alone does not tag.
    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: service
                    .plan_document_path("plans/draft.md")
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                name: None,
                reference: false,
            },
        )
        .unwrap();
    // Copy and reference publishes of registered plan documents both
    // tag the record with the owning plan.
    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: service
                    .plan_document_path("plans/auth.md")
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                name: None,
                reference: false,
            },
        )
        .unwrap();
    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: service
                    .plan_document_path("plans/billing.md")
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                name: None,
                reference: true,
            },
        )
        .unwrap();

    let deliverables = service.document().deliverables;
    assert_eq!(deliverables.len(), 4);
    let plan_tag = |name: &str| {
        deliverables
            .iter()
            .find(|deliverable| deliverable.name == name)
            .unwrap()
            .plan_id
    };
    assert_eq!(plan_tag("report.md"), None);
    assert_eq!(plan_tag("draft.md"), None);
    assert_eq!(plan_tag("auth.md"), Some(copied_plan));
    assert_eq!(plan_tag("billing.md"), Some(referenced_plan));
    drop(service);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn deliverable_copies_directories_while_reference_keeps_a_live_path() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let source = std::env::temp_dir().join(format!("boss-tree-{}", Uuid::new_v4()));
    fs::create_dir_all(source.join("nested")).unwrap();
    fs::write(source.join("nested/out.txt"), "nested output").unwrap();
    let dir = source.to_string_lossy().into_owned();
    let service = BossService::open(root.clone()).unwrap();

    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: dir.clone(),
                name: None,
                reference: false,
            },
        )
        .unwrap();
    let deliverable = service.document().deliverables[0].clone();
    assert!(deliverable.directory);
    let stored_dir = PathBuf::from(&deliverable.path);
    assert!(stored_dir.starts_with(root.join("deliverables")));
    fs::remove_dir_all(&source).unwrap();
    assert_eq!(
        fs::read_to_string(stored_dir.join("nested/out.txt")).unwrap(),
        "nested output"
    );

    // A symlinked tree is refused rather than followed out of the
    // publisher's workspace.
    #[cfg(unix)]
    {
        let linked = std::env::temp_dir().join(format!("boss-linked-{}", Uuid::new_v4()));
        fs::create_dir_all(&linked).unwrap();
        std::os::unix::fs::symlink(&stored_dir, linked.join("link")).unwrap();
        assert!(
            service
                .handle(
                    None,
                    BossOperation::PublishDeliverable {
                        path: linked.to_string_lossy().into_owned(),
                        name: None,
                        reference: false,
                    },
                )
                .is_err()
        );
        fs::remove_dir_all(&linked).unwrap();
    }

    // `reference` is the explicit opt-out: the record keeps the live
    // path and the daemon stores nothing.
    let live_dir = std::env::temp_dir().join(format!("boss-live-{}", Uuid::new_v4()));
    fs::create_dir_all(&live_dir).unwrap();
    let live_file = live_dir.join("live.md");
    fs::write(&live_file, "live").unwrap();
    let live = live_file.to_string_lossy().into_owned();
    service
        .handle(
            None,
            BossOperation::PublishDeliverable {
                path: live.clone(),
                name: None,
                reference: true,
            },
        )
        .unwrap();
    let referenced = service
        .document()
        .deliverables
        .iter()
        .find(|deliverable| deliverable.path == live)
        .unwrap()
        .clone();
    assert_eq!(referenced.source_path, None);
    assert!(!service.deliverable_dir(referenced.id).exists());

    drop(service);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(live_dir).unwrap();
}

#[test]
fn summon_accepts_an_optional_worktree_workspace() {
    let operation: BossOperation = serde_json::from_value(serde_json::json!({
        "type": "summon", "workGoal": "actor", "personaId": Uuid::nil(), "jobTitle": "Review",
        "prompt": "Check the diff", "project": "/project",
        "workspace": "worktree", "baseBranch": "main"
    }))
    .unwrap();
    assert!(
        matches!(operation, BossOperation::Summon { workspace: Some(waku_protocol::AgentWorkspace::Worktree), base_branch: Some(branch), .. } if branch == "main")
    );
    let operation: BossOperation = serde_json::from_value(serde_json::json!({
        "type": "summon", "workGoal": "actor", "personaId": Uuid::nil(), "jobTitle": "Review",
        "prompt": "Check the diff", "project": "/project"
    }))
    .unwrap();
    assert!(matches!(
        operation,
        BossOperation::Summon {
            workspace: None,
            base_branch: None,
            ..
        }
    ));
}

#[test]
fn summon_icon_field_parses_and_rejects_unknown_identifiers() {
    // Omitted and null both mean "no override" on the wire.
    for extra in [serde_json::json!({}), serde_json::json!({ "icon": null })] {
        let mut payload = serde_json::json!({
            "type": "summon", "workGoal": "actor", "personaId": Uuid::nil(), "jobTitle": "Review",
            "prompt": "Check the diff", "project": "/project"
        });
        payload
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let operation: BossOperation = serde_json::from_value(payload).unwrap();
        assert!(matches!(
            operation,
            BossOperation::Summon { icon: None, .. }
        ));
    }
    let operation: BossOperation = serde_json::from_value(serde_json::json!({
        "type": "summon", "workGoal": "actor", "personaId": Uuid::nil(), "jobTitle": "Review",
        "prompt": "Check the diff", "project": "/project", "icon": "eye"
    }))
    .unwrap();
    assert!(matches!(
        operation,
        BossOperation::Summon {
            icon: Some(CustomCommandIcon::Eye),
            ..
        }
    ));
    // An unknown identifier fails deserialization, so no summon runs.
    assert!(
        serde_json::from_value::<BossOperation>(serde_json::json!({
            "type": "summon", "workGoal": "actor", "personaId": Uuid::nil(), "jobTitle": "Review",
            "prompt": "Check the diff", "project": "/project", "icon": "banana"
        }))
        .is_err()
    );
}

#[test]
fn persona_purpose_migration_and_edits_preserve_assignment_intent() {
    use waku_protocol::boss::EmployeePurpose;
    let root = std::env::temp_dir().join(format!("persona-purpose-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let mut legacy = serde_json::to_value(service.document()).unwrap();
    legacy["personaDefaults"]
        .as_object_mut()
        .unwrap()
        .remove("purposesSeeded");
    for persona in legacy["personas"].as_array_mut().unwrap() {
        persona.as_object_mut().unwrap().remove("defaultPurpose");
    }
    let mut migrated: BossState = serde_json::from_value(legacy).unwrap();
    reconcile_persona_defaults(&mut migrated);
    assert!(migrated.persona_defaults.purposes_seeded);
    for role in PersonaDefaultRole::SPECIALISTS {
        let id = migrated.specialist_persona_ids[role];
        assert_eq!(
            migrated.employee_purpose(None, Some(id), None),
            role.default_purpose()
        );
        assert_eq!(
            migrated.employee_purpose(Some(EmployeePurpose::Helping), Some(id), None),
            Some(EmployeePurpose::Helping)
        );
    }
    assert_eq!(
        migrated.employee_purpose(None, Some(migrated.persona_id), None),
        None
    );
    assert_eq!(migrated.employee_purpose(None, None, None), None);
    let developer = migrated.specialist_persona_ids[&PersonaDefaultRole::FeatureDeveloper];
    assert_eq!(
        migrated.employee_purpose(
            None,
            Some(developer),
            Some(waku_protocol::boss::PlanAssignmentKind::Research)
        ),
        Some(EmployeePurpose::Building)
    );
    assert_eq!(
        migrated.employee_purpose(
            None,
            migrated.employee_persona_id,
            Some(waku_protocol::boss::PlanAssignmentKind::Research)
        ),
        Some(EmployeePurpose::Helping)
    );
    assert_eq!(
        migrated.employee_purpose(
            None,
            None,
            Some(waku_protocol::boss::PlanAssignmentKind::Research)
        ),
        Some(EmployeePurpose::Helping)
    );
    let id = migrated.specialist_persona_ids[&PersonaDefaultRole::FeatureDeveloper];
    migrated
        .personas
        .iter_mut()
        .find(|persona| persona.id == id)
        .unwrap()
        .default_purpose = None;
    reconcile_persona_defaults(&mut migrated);
    assert_eq!(migrated.employee_purpose(None, Some(id), None), None);

    let mut persona = serde_json::json!({"id": Uuid::nil(), "name":"Custom builder", "markdown":"Build", "permissions":{}, "defaultPurpose":"building"});
    let upsert = |value| BossOperation::UpsertPersona {
        persona: serde_json::from_value(value).unwrap(),
    };
    service.handle(None, upsert(persona.clone())).unwrap();
    let custom = service
        .document()
        .personas
        .into_iter()
        .find(|entry| entry.name == "Custom builder")
        .unwrap();
    persona["id"] = serde_json::json!(custom.id);
    persona.as_object_mut().unwrap().remove("defaultPurpose");
    service.handle(None, upsert(persona.clone())).unwrap();
    assert_eq!(
        service
            .document()
            .employee_purpose(None, Some(custom.id), None),
        Some(EmployeePurpose::Building)
    );
    drop(service);
    let service = BossService::open(root.clone()).unwrap();
    assert_eq!(
        service
            .document()
            .employee_purpose(None, Some(custom.id), None),
        Some(EmployeePurpose::Building)
    );
    persona["defaultPurpose"] = serde_json::Value::Null;
    service.handle(None, upsert(persona)).unwrap();
    drop(service);
    let service = BossService::open(root.clone()).unwrap();
    assert_eq!(
        service
            .document()
            .employee_purpose(None, Some(custom.id), None),
        None
    );
    drop(service);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persona_icon_wire_contract() {
    // Records written before the field existed still load.
    let record: BossPersona = serde_json::from_value(serde_json::json!({
        "id": Uuid::nil(), "name": "Review", "markdown": "m", "permissions": {}
    }))
    .unwrap();
    assert_eq!(record.icon, None);
    // The upsert input is tri-state: absent preserves, null clears, an
    // identifier replaces.
    let upsert = |extra: serde_json::Value| {
        let mut persona = serde_json::json!({
            "id": Uuid::nil(), "name": "Review", "markdown": "m", "permissions": {}
        });
        persona
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let BossOperation::UpsertPersona { persona } = serde_json::from_value::<BossOperation>(
            serde_json::json!({ "type": "upsertPersona", "persona": persona }),
        )
        .unwrap() else {
            panic!("expected upsertPersona");
        };
        persona.icon
    };
    assert_eq!(upsert(serde_json::json!({})), None);
    assert_eq!(upsert(serde_json::json!({ "icon": null })), Some(None));
    assert_eq!(
        upsert(serde_json::json!({ "icon": "eye" })),
        Some(Some(CustomCommandIcon::Eye))
    );
    // New identifiers round-trip snake_case.
    for (icon, wire) in [
        (CustomCommandIcon::Bug, "bug"),
        (CustomCommandIcon::Languages, "languages"),
        (CustomCommandIcon::Database, "database"),
        (CustomCommandIcon::CircleCheck, "circle_check"),
        (CustomCommandIcon::Beaker, "beaker"),
        (CustomCommandIcon::GitMerge, "git_merge"),
        (CustomCommandIcon::Eye, "eye"),
        (CustomCommandIcon::Pencil, "pencil"),
        (CustomCommandIcon::FolderSearch, "folder_search"),
        (CustomCommandIcon::FileText, "file_text"),
        (CustomCommandIcon::Lock, "lock"),
        (CustomCommandIcon::Fork, "fork"),
        (CustomCommandIcon::Brain, "brain"),
    ] {
        assert_eq!(serde_json::to_value(icon).unwrap(), serde_json::json!(wire));
        assert_eq!(
            serde_json::from_value::<CustomCommandIcon>(serde_json::json!(wire)).unwrap(),
            icon
        );
        assert!(icon.is_employee_icon());
    }
}

#[test]
fn employee_rename_and_avatar_regeneration_are_owner_only() {
    let root = std::env::temp_dir().join(format!("boss-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let session_id = Uuid::new_v4();
    service
        .update(|state| {
            state.employees.push(BossEmployee {
                number: None,
                controller_id: None,
                purpose: None,
                assignment_kind: Default::default(),
                plan_binding: None,
                plan_readiness: None,
                plan_blockers: Vec::new(),
                session_id,
                supervisor_id: Uuid::new_v4(),
                identity: BossIdentity {
                    id: session_id,
                    name: "Quinn".into(),
                    avatar_seed: session_id.to_string(),
                    avatar_style: Default::default(),
                },
                job_title: "Release engineer".into(),
                persona_id: state.personas[0].id,
                work_goal: EmployeeGoal::Actor,
                created_at: None,
                icon: None,
                permissions: PersonaPermissions::default(),
                boss_authority: false,
                pinned_files: Vec::new(),
                workspace_transition: false,
                expired_at: None,
                retired_at: None,
                needs_attention: false,
                attention_viewed_at: None,
                blocker: None,
                blocker_event_id: None,
                cancelled: false,
                expiry: None,
                state: EmployeeLifecycle::Working.into(),
                ticket: None,
                queued_at: None,
                request_id: None,
                request_fingerprint: None,
                plan_id: None,
                item_id: None,
                assignment: None,
            });
            Ok(())
        })
        .unwrap();
    // Employees cannot rename themselves or re-roll their own face.
    for operation in [
        BossOperation::RenameEmployee {
            session_id,
            name: "Rogue".into(),
        },
        BossOperation::RegenerateAvatar {
            session_id: Some(session_id),
        },
        BossOperation::SetAvatarStyle {
            session_id: Some(session_id),
            avatar_style: waku_protocol::boss::AvatarStyle::LineFace,
        },
    ] {
        assert!(service.handle(Some(session_id), operation).is_err());
    }
    let BossResult::State { state } = service
        .handle(
            None,
            BossOperation::RenameEmployee {
                session_id,
                name: "Scout".into(),
            },
        )
        .unwrap()
    else {
        panic!("employee rename returns the updated state");
    };
    assert_eq!(state.employees[0].identity.name, "Scout");
    let seed = state.employees[0].identity.avatar_seed.clone();
    service
        .handle(
            None,
            BossOperation::SetAvatarStyle {
                session_id: Some(session_id),
                avatar_style: waku_protocol::boss::AvatarStyle::LineFace,
            },
        )
        .unwrap();
    assert_eq!(service.document().employees[0].identity.avatar_seed, seed);
    let restored = BossService::open(root.clone()).unwrap();
    assert_eq!(
        restored.document().employees[0].identity.avatar_style,
        waku_protocol::boss::AvatarStyle::LineFace
    );
    let BossResult::State { state } = service
        .handle(
            None,
            BossOperation::RegenerateAvatar {
                session_id: Some(session_id),
            },
        )
        .unwrap()
    else {
        panic!("avatar regeneration returns the updated state");
    };
    assert_ne!(state.employees[0].identity.avatar_seed, seed);
    assert_eq!(
        state.employees[0].identity.avatar_style,
        waku_protocol::boss::AvatarStyle::LineFace
    );
    // The style is one global setting: setting it anywhere rewrites
    // every managed identity — boss, live employees, and retirees —
    // while seeds stay per-identity. Agents cannot change it.
    let boss_session = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss_session);
            Ok(())
        })
        .unwrap();
    let style_op = BossOperation::SetAvatarStyle {
        session_id: Some(boss_session),
        avatar_style: waku_protocol::boss::AvatarStyle::AgentAvatars,
    };
    assert!(
        service
            .handle(Some(boss_session), style_op.clone())
            .is_err()
    );
    service.handle(None, style_op).unwrap();
    let document = service.document();
    assert_eq!(
        document.identity.avatar_style,
        waku_protocol::boss::AvatarStyle::AgentAvatars
    );
    assert_eq!(document.identity.avatar_seed, state.identity.avatar_seed);
    assert_eq!(
        document.employees[0].identity.avatar_style,
        waku_protocol::boss::AvatarStyle::AgentAvatars,
        "a global style applies to every employee"
    );
    let restored = BossService::open(root.clone()).unwrap().document();
    assert_eq!(
        restored.identity.avatar_style,
        waku_protocol::boss::AvatarStyle::AgentAvatars,
        "the global Boss style survives restart"
    );
    assert_eq!(
        restored.employees[0].identity.avatar_style,
        waku_protocol::boss::AvatarStyle::AgentAvatars,
        "the shared style is restored for employees"
    );
    // A missing target — or the boss's own session — re-rolls the boss.
    let boss_seed = state.identity.avatar_seed;
    let BossResult::State { state } = service
        .handle(None, BossOperation::RegenerateAvatar { session_id: None })
        .unwrap()
    else {
        panic!("avatar regeneration returns the updated state");
    };
    assert_ne!(state.identity.avatar_seed, boss_seed);
    assert_eq!(
        state.identity.avatar_style,
        waku_protocol::boss::AvatarStyle::AgentAvatars
    );
    fs::remove_dir_all(root).unwrap();
}
