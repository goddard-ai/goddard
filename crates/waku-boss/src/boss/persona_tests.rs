use super::test_support::{admit, outcome_fixture};
use super::*;
use std::collections::HashSet;
use std::fs;
use uuid::Uuid;
use waku_protocol::boss::PersonaInstructionLayer;
use waku_protocol::boss::{
    BossOperation, BossPersona, BossResult, EmployeeGoal, PersonaDefaultAction, PersonaDefaultRole,
    PersonaPermissions, SummonTicket, shipped_persona_default, shipped_persona_revisions,
};
use waku_protocol::model::ProviderKind;

/// Fresh state seeds the shipped revision labels and the canonical
/// identities for every role — the Employee base plus all four
/// shipped specialists — with nothing pending.
#[test]
fn persona_names_are_unique_and_canonical_edits_keep_identity() {
    let root = std::env::temp_dir().join(format!("boss-persona-names-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let state = service.document();
    let id = state.specialist_persona_ids[&PersonaDefaultRole::Researcher];
    let original = state
        .personas
        .iter()
        .find(|persona| persona.id == id)
        .unwrap();
    let mut duplicate = BossPersonaUpsert::from(original.clone());
    duplicate.id = Uuid::nil();
    duplicate.name = format!("  {}  ", original.name.to_uppercase());
    duplicate.markdown = "Custom researcher instructions".into();
    let error = service
        .handle(
            None,
            BossOperation::UpsertPersona {
                persona: duplicate.clone(),
            },
        )
        .unwrap_err();
    assert!(error.to_string().contains(&id.to_string()));
    duplicate.id = id;
    service
        .handle(None, BossOperation::UpsertPersona { persona: duplicate })
        .unwrap();
    let edited = service.document();
    assert_eq!(edited.personas.len(), state.personas.len());
    assert_eq!(
        edited.specialist_persona_ids[&PersonaDefaultRole::Researcher],
        id
    );
    assert_eq!(
        edited
            .personas
            .iter()
            .find(|persona| persona.id == id)
            .unwrap()
            .markdown,
        format!(
            "{}\n\nCustom researcher instructions",
            shipped_persona_default(PersonaDefaultRole::Researcher).markdown
        )
    );
    let mut collision = BossPersonaUpsert::from(edited.personas[0].clone());
    collision.name = original.name.clone();
    assert!(
        service
            .handle(None, BossOperation::UpsertPersona { persona: collision })
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persona_delete_protects_defaults_and_assignment_references() {
    let root = std::env::temp_dir().join(format!("boss-persona-delete-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            Ok(())
        })
        .unwrap();
    for role in PersonaDefaultRole::ALL {
        let persona_id = service.document().default_persona_id(*role).unwrap();
        assert!(
            service
                .handle(None, BossOperation::DeletePersona { persona_id })
                .is_err()
        );
    }
    let mut custom = BossPersonaUpsert::from(service.document().personas[0].clone());
    custom.id = Uuid::new_v4();
    custom.name = "Temporary role".into();
    let persona_id = custom.id;
    service
        .handle(Some(boss), BossOperation::UpsertPersona { persona: custom })
        .unwrap();
    assert!(
        service
            .handle(
                Some(Uuid::new_v4()),
                BossOperation::DeletePersona { persona_id }
            )
            .is_err()
    );
    let employee = service
        .prepare_employee(
            boss,
            Some(persona_id),
            "Use role".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    service.add_employee(employee).unwrap();
    assert!(
        service
            .handle(Some(boss), BossOperation::DeletePersona { persona_id })
            .is_err()
    );
    service
        .update(|state| {
            let employee = state.employees.remove(0);
            std::sync::Arc::make_mut(&mut state.retired_employees).push(employee);
            Ok(())
        })
        .unwrap();
    assert!(
        service
            .handle(None, BossOperation::DeletePersona { persona_id })
            .is_err()
    );
    // A separate unused role can be removed by either owner interface.
    for caller in [None, Some(boss)] {
        let mut custom = BossPersonaUpsert::from(service.document().personas[0].clone());
        custom.id = Uuid::new_v4();
        custom.name = "Unused role".into();
        let persona_id = custom.id;
        service
            .handle(caller, BossOperation::UpsertPersona { persona: custom })
            .unwrap();
        service
            .handle(caller, BossOperation::DeletePersona { persona_id })
            .unwrap();
        assert!(
            !service
                .document()
                .personas
                .iter()
                .any(|persona| persona.id == persona_id)
        );
        assert!(
            service
                .handle(caller, BossOperation::DeletePersona { persona_id })
                .is_err()
        );
        assert!(
            !BossService::open(root.clone())
                .unwrap()
                .document()
                .personas
                .iter()
                .any(|persona| persona.id == persona_id)
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persona_reconciliation_adopts_lost_specialists_and_preserves_custom_content() {
    let root = std::env::temp_dir().join(format!("boss-persona-reconcile-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let original = service.document().specialist_persona_ids;
    let custom_id = Uuid::new_v4();
    service
        .update(|state| {
            for role in PersonaDefaultRole::SPECIALISTS {
                state.personas.push(seeded_persona(Uuid::new_v4(), *role));
            }
            let mut custom = seeded_persona(custom_id, PersonaDefaultRole::Researcher);
            custom.markdown = "Distinct custom instructions".into();
            state.personas.push(custom);
            state.personas[0].markdown = "Customized Boss".into();
            state
                .persona_defaults
                .get_mut(PersonaDefaultRole::Boss)
                .seen_revision = 0;
            Ok(())
        })
        .unwrap();
    drop(service);
    for _ in 0..2 {
        let path = root.join("boss.json");
        let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        doc.as_object_mut().unwrap().remove("specialistPersonaIds");
        fs::write(path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
        let restored = BossService::open(root.clone()).unwrap();
        let state = restored.document();
        assert_eq!(state.specialist_persona_ids, original);
        assert_eq!(state.personas.len(), PersonaDefaultRole::ALL.len() + 1);
        let custom = state
            .personas
            .iter()
            .find(|persona| persona.id == custom_id)
            .unwrap();
        assert_eq!(custom.markdown, "Distinct custom instructions");
        assert_ne!(custom.name, PersonaDefaultRole::Researcher.label());
        assert_eq!(
            state
                .persona_defaults
                .get(PersonaDefaultRole::Boss)
                .seen_revision,
            shipped_persona_default(PersonaDefaultRole::Boss).revision
        );
        let names: HashSet<_> = state
            .personas
            .iter()
            .map(|persona| persona.name.trim().to_lowercase())
            .collect();
        assert_eq!(names.len(), state.personas.len());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persona_reconciliation_preserves_referenced_seeds_and_custom_settings() {
    let root = std::env::temp_dir().join(format!("boss-persona-reference-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let referenced = Uuid::new_v4();
    let customized = Uuid::new_v4();
    let old_default = Uuid::new_v4();
    let boss = Uuid::new_v4();
    service
        .update(|state| {
            state.session_id = Some(boss);
            state
                .personas
                .push(seeded_persona(referenced, PersonaDefaultRole::Researcher));
            let mut custom = seeded_persona(customized, PersonaDefaultRole::Verifier);
            custom.permissions.computer_use = true;
            state.personas.push(custom);
            state.personas.push(seeded_persona(
                old_default,
                PersonaDefaultRole::BugInvestigator,
            ));
            let canonical = state.specialist_persona_ids[&PersonaDefaultRole::BugInvestigator];
            state
                .personas
                .iter_mut()
                .find(|persona| persona.id == canonical)
                .unwrap()
                .markdown = "Customized investigator".into();
            Ok(())
        })
        .unwrap();
    let employee = service
        .prepare_employee(
            boss,
            Some(referenced),
            "Research".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    service.add_employee(employee).unwrap();
    drop(service);
    let restored = BossService::open(root.clone()).unwrap();
    let state = restored.document();
    assert_eq!(state.employees[0].persona_id, referenced);
    assert!(
        state
            .personas
            .iter()
            .any(|persona| persona.id == old_default)
    );
    assert!(
        state
            .personas
            .iter()
            .any(|persona| persona.id == referenced)
    );
    assert!(
        state
            .personas
            .iter()
            .find(|persona| persona.id == customized)
            .unwrap()
            .permissions
            .computer_use
    );
    assert_ne!(
        state
            .personas
            .iter()
            .find(|persona| persona.id == referenced)
            .unwrap()
            .name,
        PersonaDefaultRole::Researcher.label()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persona_defaults_seed_the_shipped_revision() {
    let root = std::env::temp_dir().join(format!("boss-defaults-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let state = service.document();
    assert_eq!(state.employee_persona_id, Some(state.personas[0].id));
    for &role in PersonaDefaultRole::ALL {
        let shipped = shipped_persona_default(role);
        let defaults = state.persona_defaults.get(role);
        assert_eq!(defaults.seen_revision, shipped.revision);
        assert_eq!(defaults.starting_revision, Some(shipped.revision));
        assert_eq!(defaults.reviewed_revision, Some(shipped.revision));
        let id = state
            .default_persona_id(role)
            .unwrap_or_else(|| panic!("{} has no canonical record", role.label()));
        let persona = state
            .personas
            .iter()
            .find(|persona| persona.id == id)
            .unwrap();
        assert_eq!(persona.name, role.label());
        assert_eq!(persona.markdown, shipped.markdown);
        assert_eq!(persona.icon, role.default_icon());
    }
    assert_eq!(
        state.specialist_persona_ids.len(),
        PersonaDefaultRole::SPECIALISTS.len()
    );
    assert!(state.persona_default_notice.is_none());
    fs::remove_dir_all(root).unwrap();
}

/// An install that predates the shipped specialists gains them as
/// canonical records on load — existing custom personas, even ones
/// sharing a role's name, keep their identity and text, and seeding
/// reports no update notice.
#[test]
fn specialist_personas_seed_on_upgrade_without_touching_custom_roles() {
    let root = std::env::temp_dir().join(format!("boss-defaults-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    // Add a user's own role named after a shipped specialist, then
    // rewrite the document the way a pre-specialist build left it —
    // no specialist ids, records, or provenance.
    service
        .update(|state| {
            state.personas.push(BossPersona {
                default_purpose: None,
                id: Uuid::new_v4(),
                name: "Researcher".into(),
                markdown: "User's own researcher policy.".into(),
                pinned_files: Vec::new(),
                permissions: PersonaPermissions::default(),
                icon: None,
            });
            Ok(())
        })
        .unwrap();
    let path = root.join("boss.json");
    let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let object = doc.as_object_mut().unwrap();
    object.remove("specialistPersonaIds");
    let defaults = object
        .get_mut("personaDefaults")
        .and_then(serde_json::Value::as_object_mut)
        .unwrap();
    for key in [
        "researcher",
        "featureDeveloper",
        "bugInvestigator",
        "verifier",
    ] {
        defaults.remove(key);
    }
    let specialist_ids: Vec<Uuid> = service
        .document()
        .specialist_persona_ids
        .values()
        .copied()
        .collect();
    let personas = object
        .get_mut("personas")
        .and_then(serde_json::Value::as_array_mut)
        .unwrap();
    personas.retain(|persona| {
        !specialist_ids.contains(&Uuid::parse_str(persona["id"].as_str().unwrap()).unwrap())
    });
    fs::write(&path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    drop(service);

    let restored = BossService::open(root.clone()).unwrap();
    let state = restored.document();
    for &role in PersonaDefaultRole::SPECIALISTS {
        let id = state
            .specialist_persona_ids
            .get(&role)
            .copied()
            .unwrap_or_else(|| panic!("{} was not seeded", role.label()));
        let persona = state
            .personas
            .iter()
            .find(|persona| persona.id == id)
            .unwrap();
        assert_eq!(persona.markdown, shipped_persona_default(role).markdown);
        let defaults = state.persona_defaults.get(role);
        assert_eq!(
            defaults.seen_revision,
            shipped_persona_default(role).revision
        );
    }
    // The user's own researcher keeps its separate identity and text,
    // with a unique name alongside the canonical shipped role.
    let custom = state
        .personas
        .iter()
        .find(|persona| persona.markdown == "User's own researcher policy.")
        .unwrap();
    assert_eq!(custom.name, "Researcher (2)");
    assert_eq!(state.persona_default_role(custom.id), None);
    assert_eq!(
        state
            .personas
            .iter()
            .filter(|p| p.name == "Researcher")
            .count(),
        1
    );
    // Seeding is not an update — nothing for the boss to report.
    assert!(state.persona_default_notice.is_none());
    fs::remove_dir_all(root).unwrap();
}

/// Customized specialist text survives reloads — the appended
/// customization rides beneath the shipped base so later shipped
/// revisions still flow in, and a reset clears the customization.
#[test]
fn specialist_persona_customization_is_preserved_and_resettable() {
    let root = std::env::temp_dir().join(format!("boss-defaults-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let researcher_id = service.document().specialist_persona_ids[&PersonaDefaultRole::Researcher];
    service
        .update(|state| {
            state
                .personas
                .iter_mut()
                .find(|persona| persona.id == researcher_id)
                .unwrap()
                .markdown = "Custom researcher policy.".into();
            Ok(())
        })
        .unwrap();
    let restored = BossService::open(root.clone()).unwrap();
    let state = restored.document();
    let persona = state
        .personas
        .iter()
        .find(|persona| persona.id == researcher_id)
        .unwrap();
    assert_eq!(
        persona.markdown,
        format!(
            "{}\n\nCustom researcher policy.",
            shipped_persona_default(PersonaDefaultRole::Researcher).markdown
        )
    );
    assert_eq!(
        state
            .persona_defaults
            .get(PersonaDefaultRole::Researcher)
            .starting_revision,
        Some(shipped_persona_default(PersonaDefaultRole::Researcher).revision)
    );
    // Recomposing under the shipped base is reported once — the
    // user's text moved, nothing awaits review.
    let notice = state.persona_default_notice.as_ref().unwrap();
    assert_eq!(notice.updates.len(), 1);
    assert!(notice.updates[0].adopted);
    assert!(notice.updates[0].customized);
    // Reset reaches the specialist the same way it reaches a base.
    restored
        .handle(
            None,
            BossOperation::PersonaDefault {
                action: PersonaDefaultAction::Reset {
                    role: PersonaDefaultRole::Researcher,
                },
            },
        )
        .unwrap();
    let state = restored.document();
    assert_eq!(
        state
            .personas
            .iter()
            .find(|persona| persona.id == researcher_id)
            .unwrap()
            .markdown,
        shipped_persona_default(PersonaDefaultRole::Researcher).markdown
    );
    fs::remove_dir_all(root).unwrap();
}

/// A specialist role composes over the canonical Employee base when
/// summoned — the shared instructions once, then the role layer.
#[test]
fn employee_prompt_composes_specialist_role_over_base() {
    let root = std::env::temp_dir().join(format!("boss-compose-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let researcher_id = service.document().specialist_persona_ids[&PersonaDefaultRole::Researcher];
    let employee = service
        .prepare_employee(
            boss,
            Some(researcher_id),
            "Researcher".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    service
        .update(|state| {
            state.employees.push(employee.clone());
            Ok(())
        })
        .unwrap();
    let prompt = service.prompt_with_context(employee.session_id, "start".into());
    let base_text = shipped_persona_default(PersonaDefaultRole::Employee)
        .markdown
        .lines()
        .next()
        .unwrap();
    assert_eq!(prompt.matches(base_text).count(), 1);
    assert!(prompt.contains("Additional role — Researcher:"));
    assert!(prompt.contains(shipped_persona_default(PersonaDefaultRole::Researcher).markdown));
    fs::remove_dir_all(root).unwrap();
}

/// Every employee composes the canonical Employee base exactly once,
/// then its optional custom role — an omitted selection, an explicit
/// Employee selection, and a custom role all resolve correctly, and
/// a renamed base keeps composing because identity is the id.
#[test]
fn employee_prompt_composes_base_once_and_optional_custom_role() {
    let root = std::env::temp_dir().join(format!("boss-compose-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let base_id = service.document().employee_persona_id.unwrap();
    let base_text = shipped_persona_default(PersonaDefaultRole::Employee)
        .markdown
        .lines()
        .next()
        .unwrap()
        .to_owned();
    let custom = {
        let persona = BossPersona {
            default_purpose: None,
            id: Uuid::new_v4(),
            // Deliberately collides with the base's display name —
            // identity, not the name, decides composition.
            name: "Employee".into(),
            markdown: "AUDIT boundary: report only verified facts.".into(),
            pinned_files: Vec::new(),
            permissions: PersonaPermissions::default(),
            icon: None,
        };
        service
            .update(|state| {
                state.personas.push(persona.clone());
                Ok(())
            })
            .unwrap();
        persona.id
    };
    let base_only = service
        .prepare_employee(
            boss,
            None,
            "Worker".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let explicit_base = service
        .prepare_employee(
            boss,
            Some(base_id),
            "Worker".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let custom_role = service
        .prepare_employee(
            boss,
            Some(custom),
            "Reviewer".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    assert_eq!(base_only.persona_id, base_id);
    assert_eq!(explicit_base.persona_id, base_id);
    assert_eq!(custom_role.persona_id, custom);
    service
        .update(|state| {
            state.employees.extend([
                base_only.clone(),
                explicit_base.clone(),
                custom_role.clone(),
            ]);
            Ok(())
        })
        .unwrap();
    for employee in [&base_only, &explicit_base] {
        let prompt = service.prompt_with_context(employee.session_id, "start".into());
        assert_eq!(prompt.matches(&base_text).count(), 1);
        assert!(!prompt.contains("Additional role"));
    }
    let prompt = service.prompt_with_context(custom_role.session_id, "start".into());
    assert_eq!(prompt.matches(&base_text).count(), 1);
    assert_eq!(prompt.matches("AUDIT boundary").count(), 1);
    let base_at = prompt.find(&base_text).unwrap();
    let role_at = prompt.find("Additional role — Employee").unwrap();
    assert!(
        base_at < role_at,
        "the base composes before the custom role"
    );
    // A renamed base still composes — the id, not the name, is canonical.
    service
        .update(|state| {
            let index = state
                .personas
                .iter()
                .position(|persona| persona.id == base_id)
                .unwrap();
            state.personas[index].name = "Teammate".into();
            Ok(())
        })
        .unwrap();
    service.reset_context(custom_role.session_id);
    let prompt = service.prompt_with_context(custom_role.session_id, "again".into());
    assert_eq!(prompt.matches("AUDIT boundary").count(), 1);
    fs::remove_dir_all(root).unwrap();
}

/// Instruction edits reach the next turn: a base markdown change
/// re-injects on the next composed prompt without touching the
/// employee's grants, pins, or icon snapshot.
#[test]
fn employee_prompt_refresh_keeps_assignment_snapshot() {
    let root = std::env::temp_dir().join(format!("boss-refresh-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let employee = admit(&service, boss, "Worker", None);
    let before = service.prompt_with_context(employee.session_id, "one".into());
    assert!(before.contains("canonical Employee base"));
    service
        .update(|state| {
            let index = state
                .personas
                .iter()
                .position(|persona| Some(persona.id) == state.employee_persona_id)
                .unwrap();
            state.personas[index].markdown = "REVISED base instructions.".into();
            Ok(())
        })
        .unwrap();
    // A running turn keeps its text — injection is once per context;
    // the daemon clears the mark between turns.
    let stale = service.prompt_with_context(employee.session_id, "two".into());
    assert!(!stale.contains("REVISED"));
    service.reset_context(employee.session_id);
    let fresh = service.prompt_with_context(employee.session_id, "three".into());
    assert!(fresh.contains("REVISED base instructions."));
    fs::remove_dir_all(root).unwrap();
}

/// The Boss persona can never be an employee role, an unknown persona
/// is a summon error, and a missing canonical base blocks dispatch
/// rather than silently composing nothing.
#[test]
fn summon_validates_the_role_selection() {
    let root = std::env::temp_dir().join(format!("boss-roles-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let state = service.document();
    let boss_persona = state.persona_id;
    for rejected in [Some(boss_persona), Some(Uuid::new_v4())] {
        assert!(
            service
                .prepare_employee(
                    boss,
                    rejected,
                    "Worker".into(),
                    None,
                    false,
                    EmployeeGoal::Errand,
                    None,
                )
                .is_err()
        );
    }
    // An employee whose custom role was deleted refuses a quiet resume:
    // the error names the replacement path instead of composing the
    // base as if nothing was missing.
    let mut employee = admit(&service, boss, "Worker", None);
    employee.persona_id = Uuid::new_v4();
    service
        .update(|state| {
            state
                .employees
                .retain(|e| e.session_id != employee.session_id);
            state.employees.push(employee.clone());
            Ok(())
        })
        .unwrap();
    let prompt = service.prompt_with_context(employee.session_id, "start".into());
    assert!(prompt.contains("custom role"));
    assert!(prompt.contains("is unavailable"));
    let ticket = || SummonTicket {
        local_write_approved: None,
        checks: Vec::new(),
        sequence: 0,
        generation: 0,
        provider: ProviderKind::Codex,
        model: "gpt-5.5".into(),
        reasoning_effort: None,
        service_tier: None,
        prompt: "work".into(),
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
        outcome_id: None,
        reservation: None,
        pending_resources: None,
        pending_reservation: None,
        blocked_by: Vec::new(),
        dispatch_event: None,
        interruptions: Vec::new(),
        resume_count: 0,
        last_resumed_cause: None,
    };
    assert!(
        service
            .requeue_employee(employee.session_id, ticket(), |_| {})
            .is_err()
    );
    // The deliberate fix — drop to the base alone — unblocks the resume.
    service
        .set_employee_persona(employee.session_id, None)
        .unwrap();
    service
        .requeue_employee(employee.session_id, ticket(), |_| {})
        .unwrap();
    assert!(
        service
            .set_employee_persona(employee.session_id, Some(boss_persona))
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

/// A canonical marker pointing at a deleted record is restored under
/// the same id on load, so employees still referencing it compose
/// the base instead of dangling.
#[test]
fn reconcile_restores_the_canonical_employee_record() {
    let root = std::env::temp_dir().join(format!("boss-restore-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let employee = admit(&service, boss, "Worker", None);
    let base_id = service.document().employee_persona_id.unwrap();
    // Corrupt the document: the canonical record is gone while the
    // marker and the employee's assignment still name it.
    service
        .update(|state| {
            state.personas.retain(|persona| persona.id != base_id);
            Ok(())
        })
        .unwrap();
    drop(service);
    let reopened = BossService::open(root.clone()).unwrap();
    let state = reopened.document();
    assert_eq!(state.employee_persona_id, Some(base_id));
    assert!(state.personas.iter().any(|persona| persona.id == base_id));
    let prompt = reopened.prompt_with_context(employee.session_id, "start".into());
    assert!(
        prompt.contains(
            shipped_persona_default(PersonaDefaultRole::Employee)
                .markdown
                .lines()
                .next()
                .unwrap()
        )
    );
    fs::remove_dir_all(root).unwrap();
}

/// Strip the canonical Employee marker the way a document written
/// before stable identification stored it.
fn strip_employee_marker(root: &std::path::Path) {
    let path = root.join("boss.json");
    let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    doc.as_object_mut().unwrap().remove("employeePersonaId");
    fs::write(&path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
}

/// One surviving non-Boss record is the unambiguous legacy Employee —
/// a rename or custom text carries no doubt because there is nothing
/// else the marker could have meant.
#[test]
fn reconcile_keeps_the_unique_legacy_employee_candidate() {
    let root = std::env::temp_dir().join(format!("boss-unique-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let candidate = service.document().personas[0].id;
    service
        .update(|state| {
            state.personas[0].name = "Teammate".into();
            state.personas[0].markdown = "Custom employee policy.".into();
            Ok(())
        })
        .unwrap();
    strip_employee_marker(&root);
    drop(service);
    let service = BossService::open(root.clone()).unwrap();
    let state = service.document();
    assert_eq!(state.employee_persona_id, Some(candidate));
    assert_eq!(state.personas[0].name, "Teammate");
    assert_eq!(
        state.personas[0].markdown,
        format!(
            "{}\n\nCustom employee policy.",
            shipped_persona_default(PersonaDefaultRole::Employee).markdown
        )
    );
    fs::remove_dir_all(root).unwrap();
}

/// Among several legacy candidates the one carrying provably
/// untouched shipped text is identifiable on its own evidence — the
/// marker lands on it even when another record sits first in the
/// list, never on position or name.
#[test]
fn reconcile_identifies_the_employee_base_by_shipped_text() {
    let root = std::env::temp_dir().join(format!("boss-identify-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let untouched = shipped_persona_revisions(PersonaDefaultRole::Employee)[0].markdown;
    let identifiable = Uuid::new_v4();
    service
        .update(|state| {
            // The seeded record came first but its text is custom —
            // the later record is the untouched shipped default.
            state.personas[0].name = "Helper".into();
            state.personas[0].markdown = "Custom helper policy.".into();
            state.personas.push(BossPersona {
                default_purpose: None,
                id: identifiable,
                name: "Employee".into(),
                markdown: untouched.to_owned(),
                pinned_files: Vec::new(),
                permissions: PersonaPermissions::default(),
                icon: None,
            });
            Ok(())
        })
        .unwrap();
    strip_employee_marker(&root);
    drop(service);
    let service = BossService::open(root.clone()).unwrap();
    let state = service.document();
    assert_eq!(state.employee_persona_id, Some(identifiable));
    fs::remove_dir_all(root).unwrap();
}

/// A legacy document whose candidates the content cannot tell apart
/// keeps every record intact and leaves the canonical marker unset —
/// summon, queued dispatch, and resume fail closed until the human
/// records the pick, and the pick alone moves the marker.
#[test]
fn ambiguous_legacy_employee_base_waits_for_the_humans_choice() {
    let root = std::env::temp_dir().join(format!("boss-ambiguous-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let employee = admit(&service, boss, "Worker", None);
    let first = service.document().personas[0].id;
    let second = Uuid::new_v4();
    service
        .update(|state| {
            // Two candidates, neither identifiable: a renamed record
            // with custom text beside a custom role.
            state.personas[0].name = "Helper".into();
            state.personas[0].markdown = "Custom helper policy.".into();
            state.personas.push(BossPersona {
                default_purpose: None,
                id: second,
                name: "Employee".into(),
                markdown: "Reviewer scope only.".into(),
                pinned_files: Vec::new(),
                permissions: PersonaPermissions::default(),
                icon: None,
            });
            Ok(())
        })
        .unwrap();
    strip_employee_marker(&root);
    drop(service);
    let service = BossService::open(root.clone()).unwrap();
    let state = service.document();
    // Every candidate survives untouched; nothing was chosen —
    // canonical specialists are never candidates.
    assert_eq!(state.employee_persona_id, None);
    let non_boss: Vec<_> = state
        .personas
        .iter()
        .filter(|persona| {
            persona.id != state.persona_id && state.persona_default_role(persona.id).is_none()
        })
        .collect();
    assert_eq!(non_boss.len(), 2);
    assert_eq!(
        non_boss
            .iter()
            .find(|persona| persona.id == first)
            .map(|persona| persona.markdown.as_str()),
        Some("Custom helper policy.")
    );
    assert_eq!(
        non_boss
            .iter()
            .find(|persona| persona.id == second)
            .map(|persona| persona.markdown.as_str()),
        Some("Reviewer scope only.")
    );
    // Dispatch and resume fail closed with the human-facing cause.
    let error = service
        .prepare_employee(
            boss,
            None,
            "Worker".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("unresolved"), "{error:#}");
    let error = service
        .ensure_employee_role(employee.session_id)
        .unwrap_err();
    assert!(format!("{error:#}").contains("cannot resume"), "{error:#}");
    // Neither the boss nor an unknown or Boss record can settle it.
    let choose = |id: Uuid| BossOperation::PersonaDefault {
        action: PersonaDefaultAction::ChooseEmployeeBase { persona_id: id },
    };
    assert!(service.handle(Some(boss), choose(second)).is_err());
    assert!(service.handle(None, choose(state.persona_id)).is_err());
    assert!(service.handle(None, choose(Uuid::new_v4())).is_err());
    // The human's pick records the marker; the chosen record keeps
    // its text whole, recomposed beneath the shipped base.
    service.handle(None, choose(second)).unwrap();
    let state = service.document();
    assert_eq!(state.employee_persona_id, Some(second));
    assert_eq!(
        state
            .personas
            .iter()
            .find(|persona| persona.id == second)
            .map(|persona| persona.markdown.as_str()),
        Some(
            format!(
                "{}\n\nReviewer scope only.",
                shipped_persona_default(PersonaDefaultRole::Employee).markdown
            )
            .as_str()
        )
    );
    service
        .prepare_employee(
            boss,
            None,
            "Worker".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    service.ensure_employee_role(employee.session_id).unwrap();
    // The chosen record composes as the base; the employee's own
    // assignment layers on it.
    let prompt = service.prompt_with_context(employee.session_id, "start".into());
    assert!(prompt.contains("Reviewer scope only."));
    assert!(prompt.contains("Custom helper policy."));
    fs::remove_dir_all(root).unwrap();
}

/// A document written before revision tracking composes provenance
/// on first load: text matching a previous shipped revision adopts
/// the latest automatically and reports once; customized text moves
/// beneath the shipped base with every byte preserved.
#[test]
fn persona_default_upgrade_classifies_and_consolidates() {
    let root = std::env::temp_dir().join(format!("boss-defaults-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let older_employee = shipped_persona_revisions(PersonaDefaultRole::Employee)[0]
        .markdown
        .to_owned();
    service
        .update(|state| {
            // Employee carries an untouched older shipped text; Boss
            // carries customized instructions.
            state.personas[0].markdown = older_employee;
            let boss_index = state
                .personas
                .iter()
                .position(|persona| persona.id == state.persona_id)
                .unwrap();
            state.personas[boss_index].markdown = "Custom boss policy.".into();
            Ok(())
        })
        .unwrap();
    // Rewrite the document the way a pre-tracking build left it.
    let path = root.join("boss.json");
    let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let object = doc.as_object_mut().unwrap();
    object.remove("personaDefaults");
    object.remove("employeePersonaId");
    object.remove("personaDefaultNotice");
    fs::write(&path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    drop(service);

    let restored = BossService::open(root.clone()).unwrap();
    let state = restored.document();
    let employee = PersonaDefaultRole::Employee;
    assert_eq!(
        state.personas[0].markdown,
        shipped_persona_default(employee).markdown
    );
    assert_eq!(
        state.persona_defaults.employee.starting_revision,
        Some(shipped_persona_default(employee).revision)
    );
    // The customized Boss text survived whole — recomposed beneath
    // the latest shipped base.
    let boss_index = state
        .personas
        .iter()
        .position(|persona| persona.id == state.persona_id)
        .unwrap();
    assert_eq!(
        state.personas[boss_index].markdown,
        format!(
            "{}\n\nCustom boss policy.",
            shipped_persona_default(PersonaDefaultRole::Boss).markdown
        )
    );
    assert_eq!(
        state.persona_defaults.boss.starting_revision,
        Some(shipped_persona_default(PersonaDefaultRole::Boss).revision)
    );
    // One consolidated notice reports both adoptions — the
    // untouched Employee text and the customized Boss text whose
    // appended policy was preserved.
    let notice = state.persona_default_notice.as_ref().unwrap();
    assert!(!notice.delivered);
    assert_eq!(notice.updates.len(), 2);
    let entry = |role: PersonaDefaultRole| {
        notice
            .updates
            .iter()
            .find(|update| update.role == role)
            .unwrap_or_else(|| panic!("{} has no notice entry", role.label()))
    };
    assert!(entry(employee).adopted);
    assert!(!entry(employee).customized);
    assert!(entry(PersonaDefaultRole::Boss).adopted);
    assert!(entry(PersonaDefaultRole::Boss).customized);

    // The notice lands once, in the boss's next natural turn, and
    // never reaches an employee prompt.
    let prompt = restored.prompt_with_context(boss, "hello".into());
    assert!(prompt.contains("shipped revision"));
    assert!(prompt.contains("adopted"));
    let next = restored.prompt_with_context(boss, "again".into());
    assert!(!next.contains("shipped revision"));
    // A fully adopted update clears at delivery — nothing left to
    // review.
    assert!(restored.document().persona_default_notice.is_none());
    fs::remove_dir_all(root).unwrap();
}

/// An upgrade event on customized text: the new shipped base lands
/// automatically and the appended customization rides along verbatim
/// — the notice reports the adoption once and no review gate opens.
#[test]
fn persona_default_upgrade_flows_into_customized_text() {
    let root = std::env::temp_dir().join(format!("boss-defaults-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    // Pretend this install last saw revision 1 with customized text —
    // the running build ships a newer revision, so load is an upgrade.
    service
        .update(|state| {
            let employee = state.employee_persona_id.unwrap();
            state
                .personas
                .iter_mut()
                .find(|persona| persona.id == employee)
                .unwrap()
                .markdown = "Custom employee policy.".into();
            let defaults = &mut state.persona_defaults.employee;
            defaults.seen_revision = 1;
            defaults.starting_revision = Some(1);
            defaults.reviewed_revision = None;
            Ok(())
        })
        .unwrap();
    let shipped = shipped_persona_default(PersonaDefaultRole::Employee);
    let restored = BossService::open(root.clone()).unwrap();
    let state = restored.document();
    let employee_id = state.employee_persona_id.unwrap();
    let persona = state
        .personas
        .iter()
        .find(|persona| persona.id == employee_id)
        .unwrap();
    // The shipped base is the current revision and the user's text
    // survives whole beneath it.
    assert_eq!(
        persona.markdown,
        format!("{}\n\nCustom employee policy.", shipped.markdown)
    );
    let notice = state.persona_default_notice.as_ref().unwrap();
    assert_eq!(notice.updates.len(), 1);
    assert!(notice.updates[0].adopted);
    assert!(notice.updates[0].customized);
    assert_eq!(notice.updates[0].revision, shipped.revision);
    let prompt = restored.prompt_with_context(boss, "hello".into());
    assert!(prompt.contains("adopted"));
    assert!(prompt.contains("preserved"));
    // A fully adopted update clears at delivery — nothing to review.
    assert!(restored.document().persona_default_notice.is_none());
    // A restart neither re-arms the notice nor rewrites the text.
    drop(restored);
    let reloaded = BossService::open(root.clone()).unwrap();
    let next = reloaded.prompt_with_context(boss, "once more".into());
    assert!(!next.contains("shipped revision"));
    let state = reloaded.document();
    assert!(state.persona_default_notice.is_none());
    let persona = state
        .personas
        .iter()
        .find(|persona| persona.id == employee_id)
        .unwrap();
    assert_eq!(
        persona.markdown,
        format!("{}\n\nCustom employee policy.", shipped.markdown)
    );
    fs::remove_dir_all(root).unwrap();
}

/// A customization appended beneath an older shipped base rides
/// forward on upgrade — the saved text swaps to the latest base and
/// the appended section survives byte-for-byte. Loading again is a
/// no-op: composed text is already canonical.
#[test]
fn persona_default_upgrade_carries_the_appended_customization() {
    let root = std::env::temp_dir().join(format!("boss-defaults-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let employee_id = service.document().employee_persona_id.unwrap();
    let older = &shipped_persona_revisions(PersonaDefaultRole::Employee)[0];
    let customization = "Always cite the exact file path.";
    service
        .update(|state| {
            let persona = state
                .personas
                .iter_mut()
                .find(|persona| persona.id == employee_id)
                .unwrap();
            persona.markdown = format!("{}\n\n{customization}", older.markdown);
            let defaults = &mut state.persona_defaults.employee;
            defaults.seen_revision = older.revision;
            defaults.starting_revision = Some(older.revision);
            Ok(())
        })
        .unwrap();
    let shipped = shipped_persona_default(PersonaDefaultRole::Employee);
    let expected = format!("{}\n\n{customization}", shipped.markdown);
    let restored = BossService::open(root.clone()).unwrap();
    let state = restored.document();
    let persona = state
        .personas
        .iter()
        .find(|persona| persona.id == employee_id)
        .unwrap();
    assert_eq!(persona.markdown, expected);
    let entry = state
        .persona_default_notice
        .as_ref()
        .unwrap()
        .updates
        .iter()
        .find(|update| update.role == PersonaDefaultRole::Employee)
        .unwrap();
    assert!(entry.adopted && entry.customized);
    drop(restored);
    // Idempotent: a second load rewrites nothing and adds nothing —
    // the still-undelivered entry is the same one, not a re-arm.
    let reloaded = BossService::open(root.clone()).unwrap();
    let state = reloaded.document();
    let persona = state
        .personas
        .iter()
        .find(|persona| persona.id == employee_id)
        .unwrap();
    assert_eq!(persona.markdown, expected);
    assert_eq!(
        state
            .persona_default_notice
            .as_ref()
            .map(|notice| notice.updates.len()),
        Some(1)
    );
    fs::remove_dir_all(root).unwrap();
}

/// Reset replaces instructions only and leaves a recoverable undo;
/// undo refuses to overwrite intervening edits.
#[test]
fn persona_default_reset_undo_and_stale_protection() {
    let root = std::env::temp_dir().join(format!("boss-defaults-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let employee = service.document().personas[0].id;
    let shipped = shipped_persona_default(PersonaDefaultRole::Employee);
    service
        .update(|state| {
            let persona = state
                .personas
                .iter_mut()
                .find(|p| p.id == employee)
                .unwrap();
            persona.name = "Renamed Role".into();
            persona.markdown = "Custom role text.".into();
            persona.pinned_files = vec!["plans/notes.md".into()];
            Ok(())
        })
        .unwrap();

    // Reset is instruction-only: name, documents, and identity stay.
    service
        .handle(
            None,
            BossOperation::PersonaDefault {
                action: PersonaDefaultAction::Reset {
                    role: PersonaDefaultRole::Employee,
                },
            },
        )
        .unwrap();
    let state = service.document();
    let persona = state.personas.iter().find(|p| p.id == employee).unwrap();
    assert_eq!(persona.markdown, shipped.markdown);
    assert_eq!(persona.name, "Renamed Role");
    assert_eq!(persona.pinned_files, vec!["plans/notes.md".to_string()]);

    // Already at the latest default: the reset reports it, changes
    // nothing.
    assert!(
        service
            .handle(
                None,
                BossOperation::PersonaDefault {
                    action: PersonaDefaultAction::Reset {
                        role: PersonaDefaultRole::Employee,
                    },
                },
            )
            .is_err()
    );

    // Undo restores the previous instructions — recomposed under the
    // current shipped base like every canonical write.
    service
        .handle(
            None,
            BossOperation::PersonaDefault {
                action: PersonaDefaultAction::Undo {
                    role: PersonaDefaultRole::Employee,
                },
            },
        )
        .unwrap();
    assert_eq!(
        service
            .document()
            .personas
            .iter()
            .find(|p| p.id == employee)
            .unwrap()
            .markdown,
        format!("{}\n\nCustom role text.", shipped.markdown)
    );

    // A later edit blocks undo: the restore previews instead of
    // overwriting.
    service
        .handle(
            None,
            BossOperation::PersonaDefault {
                action: PersonaDefaultAction::Reset {
                    role: PersonaDefaultRole::Employee,
                },
            },
        )
        .unwrap();
    let updated = BossPersonaUpsert {
        default_purpose: None,
        id: employee,
        name: "Renamed Role".into(),
        markdown: "Edited after reset.".into(),
        pinned_files: vec!["plans/notes.md".into()],
        permissions: PersonaPermissions::default(),
        icon: Some(None),
    };
    service
        .handle(None, BossOperation::UpsertPersona { persona: updated })
        .unwrap();
    assert!(
        service
            .handle(
                None,
                BossOperation::PersonaDefault {
                    action: PersonaDefaultAction::Undo {
                        role: PersonaDefaultRole::Employee,
                    },
                },
            )
            .is_err()
    );
    assert_eq!(
        service
            .document()
            .personas
            .iter()
            .find(|p| p.id == employee)
            .unwrap()
            .markdown,
        format!("{}\n\nEdited after reset.", shipped.markdown)
    );
    fs::remove_dir_all(root).unwrap();
}

/// The review loop: the boss drafts a proposal, the human approves
/// it, and only the human decides — `keep`/`adopt` reject the boss
/// caller outright.
#[test]
fn persona_default_review_requires_the_human() {
    let root = std::env::temp_dir().join(format!("boss-defaults-{}", Uuid::new_v4()));
    let (service, boss) = outcome_fixture(&root);
    let role = PersonaDefaultRole::Employee;
    // The boss inspects and drafts; the human's approval is the only
    // path to changing customized text.
    let inspect = service
        .handle(
            Some(boss),
            BossOperation::PersonaDefault {
                action: PersonaDefaultAction::Inspect,
            },
        )
        .unwrap();
    let BossResult::PersonaDefaults { defaults } = inspect else {
        panic!("inspect returns the defaults report");
    };
    assert_eq!(defaults.len(), PersonaDefaultRole::ALL.len());
    assert!(defaults.iter().all(|info| info.using_latest));

    service
        .handle(
            Some(boss),
            BossOperation::PersonaDefault {
                action: PersonaDefaultAction::Propose {
                    role,
                    markdown: "Merged instructions.".into(),
                },
            },
        )
        .unwrap();
    assert!(
        service
            .document()
            .persona_defaults
            .employee
            .proposal
            .is_some()
    );

    let caller_is_boss =
        |action| service.handle(Some(boss), BossOperation::PersonaDefault { action });
    assert!(
        caller_is_boss(PersonaDefaultAction::Keep { role }).is_err(),
        "the boss cannot acknowledge a revision for the human"
    );
    assert!(
        caller_is_boss(PersonaDefaultAction::Adopt {
            role,
            markdown: "Merged instructions.".into(),
            expected_saved: None,
        })
        .is_err(),
        "the boss cannot approve its own proposal"
    );

    // A stale baseline refuses the write rather than overwriting the
    // intervening edit.
    let service_employee = service.document().personas[0].id;
    service
        .update(|state| {
            state
                .personas
                .iter_mut()
                .find(|p| p.id == service_employee)
                .unwrap()
                .markdown = "Hand-edited meanwhile.".into();
            Ok(())
        })
        .unwrap();
    assert!(
        service
            .handle(
                None,
                BossOperation::PersonaDefault {
                    action: PersonaDefaultAction::Adopt {
                        role,
                        markdown: "Merged instructions.".into(),
                        expected_saved: None,
                    },
                },
            )
            .is_err()
    );

    // The human keeps the current text — the revision is reviewed and
    // the proposal clears.
    service
        .handle(
            None,
            BossOperation::PersonaDefault {
                action: PersonaDefaultAction::Keep { role },
            },
        )
        .unwrap();
    let state = service.document();
    assert_eq!(
        state.persona_defaults.employee.reviewed_revision,
        Some(shipped_persona_default(role).revision)
    );
    assert!(state.persona_defaults.employee.proposal.is_none());
    assert_eq!(
        state
            .personas
            .iter()
            .find(|p| p.id == service_employee)
            .unwrap()
            .markdown,
        "Hand-edited meanwhile."
    );

    // Employees never touch persona defaults at all.
    let employee = admit(&service, boss, "Worker", None);
    assert!(
        service
            .handle(
                Some(employee.session_id),
                BossOperation::PersonaDefault {
                    action: PersonaDefaultAction::Inspect,
                },
            )
            .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

/// The layered read model a settings surface renders: a customized
/// shipped specialist decomposes into the inherited Employee base,
/// the role's shipped default, and the appended customization — the
/// same sequence the employee's composed prompt carries.
#[test]
fn persona_instruction_layers_match_the_composed_prompt_order() {
    let root = std::env::temp_dir().join(format!("boss-layers-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let boss = Uuid::new_v4();
    service.set_session_id(boss).unwrap();
    let researcher = service.document().specialist_persona_ids[&PersonaDefaultRole::Researcher];
    service
        .update(|state| {
            let record = state
                .personas
                .iter_mut()
                .find(|persona| persona.id == researcher)
                .unwrap();
            record.markdown = format!("{}\n\nAlways cite the exact file path.", record.markdown);
            Ok(())
        })
        .unwrap();
    let state = service.document();
    let base_id = state.employee_persona_id.unwrap();
    let base = state
        .personas
        .iter()
        .find(|persona| persona.id == base_id)
        .unwrap();
    let record = state
        .personas
        .iter()
        .find(|persona| persona.id == researcher)
        .unwrap();
    let layers = state.persona_instruction_layers(researcher);
    assert_eq!(
        layers,
        vec![
            PersonaInstructionLayer::Inherited {
                persona_id: base_id,
                name: base.name.clone(),
                markdown: base.markdown.clone(),
            },
            PersonaInstructionLayer::Shipped {
                role: PersonaDefaultRole::Researcher,
                markdown: shipped_persona_default(PersonaDefaultRole::Researcher)
                    .markdown
                    .to_owned(),
            },
            PersonaInstructionLayer::Custom {
                markdown: "Always cite the exact file path.".into(),
            },
        ]
    );
    // The composed prompt carries the same sequence — the base, then
    // the role block holding shipped text before the customization.
    let employee = service
        .prepare_employee(
            boss,
            Some(researcher),
            "Cite".into(),
            None,
            false,
            EmployeeGoal::Errand,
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
    let prompt = service.prompt_with_context(session, "Go".into());
    let base_at = prompt.find(base.markdown.as_str()).unwrap();
    let role_at = prompt
        .find(&format!("Additional role — {}:", record.name))
        .unwrap();
    let custom_at = prompt.find("Always cite the exact file path.").unwrap();
    assert!(base_at < role_at && role_at < custom_at);
    fs::remove_dir_all(root).unwrap();
}

/// Each persona kind contributes the layers its role implies: an
/// unmodified shipped role is inherited + shipped only, a custom
/// role is inherited + custom, and the base itself carries no
/// inherited layer — nor does the Boss persona.
#[test]
fn persona_instruction_layers_cover_each_persona_kind() {
    let root = std::env::temp_dir().join(format!("boss-layers-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let custom_id = Uuid::new_v4();
    service
        .update(|state| {
            state.personas.push(BossPersona {
                default_purpose: None,
                id: custom_id,
                name: "Reviewer".into(),
                markdown: "Review the diff before touching code.".into(),
                pinned_files: Vec::new(),
                permissions: PersonaPermissions::default(),
                icon: None,
            });
            Ok(())
        })
        .unwrap();
    let state = service.document();
    let base_id = state.employee_persona_id.unwrap();
    let researcher = state.specialist_persona_ids[&PersonaDefaultRole::Researcher];
    // An untouched shipped role: the base and the default, nothing custom.
    let layers = state.persona_instruction_layers(researcher);
    assert!(matches!(
        layers.as_slice(),
        [
            PersonaInstructionLayer::Inherited { persona_id, .. },
            PersonaInstructionLayer::Shipped { role, .. },
        ] if *persona_id == base_id && *role == PersonaDefaultRole::Researcher
    ));
    // A custom role: the base, then its whole text as the custom layer.
    let layers = state.persona_instruction_layers(custom_id);
    assert_eq!(layers.len(), 2);
    assert!(matches!(
        &layers[0],
        PersonaInstructionLayer::Inherited { persona_id, .. } if *persona_id == base_id
    ));
    assert_eq!(
        layers[1],
        PersonaInstructionLayer::Custom {
            markdown: "Review the diff before touching code.".into(),
        }
    );
    // The Employee base is the root — its own text splits shipped +
    // custom with nothing inherited.
    let layers = state.persona_instruction_layers(base_id);
    assert_eq!(
        layers,
        vec![PersonaInstructionLayer::Shipped {
            role: PersonaDefaultRole::Employee,
            markdown: shipped_persona_default(PersonaDefaultRole::Employee)
                .markdown
                .to_owned(),
        }]
    );
    // The Boss persona never inherits the employee base.
    let layers = state.persona_instruction_layers(state.persona_id);
    assert_eq!(
        layers,
        vec![PersonaInstructionLayer::Shipped {
            role: PersonaDefaultRole::Boss,
            markdown: shipped_persona_default(PersonaDefaultRole::Boss)
                .markdown
                .to_owned(),
        }]
    );
    // While the base is unresolved nothing inherits it — the human's
    // choose-base card owns that state instead.
    let state = {
        service
            .update(|state| {
                state.employee_persona_id = None;
                Ok(())
            })
            .unwrap();
        service.document()
    };
    let layers = state.persona_instruction_layers(researcher);
    assert!(matches!(
        layers.as_slice(),
        [PersonaInstructionLayer::Shipped { role, .. }]
            if *role == PersonaDefaultRole::Researcher
    ));
    fs::remove_dir_all(root).unwrap();
}

/// Saving a customization through the normal upsert path lands the
/// edit in the custom layer — the shipped base stays the shipped
/// layer rather than merging into the user's text.
#[test]
fn persona_upsert_customization_lands_in_the_custom_layer() {
    let root = std::env::temp_dir().join(format!("boss-layers-{}", Uuid::new_v4()));
    let service = BossService::open(root.clone()).unwrap();
    let researcher = service.document().specialist_persona_ids[&PersonaDefaultRole::Researcher];
    service
        .handle(
            None,
            BossOperation::UpsertPersona {
                persona: BossPersonaUpsert {
                    default_purpose: None,
                    id: researcher,
                    name: "Researcher".into(),
                    markdown: "Prefer primary sources.".into(),
                    pinned_files: Vec::new(),
                    permissions: PersonaPermissions::default(),
                    icon: None,
                },
            },
        )
        .unwrap();
    let layers = service.document().persona_instruction_layers(researcher);
    assert!(matches!(
        layers.as_slice(),
        [
            PersonaInstructionLayer::Inherited { .. },
            PersonaInstructionLayer::Shipped { role, .. },
            PersonaInstructionLayer::Custom { markdown },
        ] if *role == PersonaDefaultRole::Researcher && markdown == "Prefer primary sources."
    ));
    fs::remove_dir_all(root).unwrap();
}
