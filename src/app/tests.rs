use super::autocomplete::{
    is_boss_reference_candidate, project_reference_target, rank_file_mentions,
    rank_reference_mentions, recent_project_targets_in_messages, session_mention_candidate,
};
use super::close_dialog::busy_local_owned_session_count;
use super::composer::{
    ComposerAtomKind, ComposerInlineAtom, ComposerRef, ComposerSubmitAction, ContinueState,
    atom_display_content, atom_payload_content, composer_submit_action, continue_state,
    dropped_file_mention, merged_submission, pasted_text_preview, project_picker_order,
    queued_message_is_continue, remap_marker_seats, splice_inline_atoms, visible_branch_entries,
    workspace_subject_for,
};
use super::model_picker::{
    PickerRow, PolicyRowId, next_picker_highlight, picker_rows, supports_reasoning_default_reset,
};
use super::plan_approval::session_plan_approval_sent;
use super::routing;
use super::runtime::{
    DeferredSteer, append_queued_steer_preview, expired_employee_operation,
    merge_remote_project_catalog, merge_remote_session_catalog, session_accepts_immediate_steer,
    session_has_active_provider_turn, take_ready_deferred_steers,
};
use super::sessions::{
    UnreadTarget, dormant_session_ids, next_attention_target, next_idle_session,
    next_non_busy_session, next_unread_completion, session_archivable,
};
use super::settings::{filter_archived_sessions, visible_settings_pages};
use super::sidebar::SidebarRow;
use super::streaming::{apply_compact_task_view_snapshot, session_accepts_steer_result};
use super::transcript_view::changed_files_diff_file_lines;
use super::{
    CONTINUE_PROMPT, ComposerSubmission, ESCAPE_STOP_CONFIRMATION_TIMEOUT, EscapeStopConfirmation,
    EscapeStopPress, EscapeStopTarget, NAVIGATION_RAIL_TICK_HEIGHT, NAVIGATION_RAIL_TURN_HEIGHT,
    NavigationLocation, PendingUserInput, QueuedCardFade, SessionNavigation, SettingsHistoryEntry,
    SettingsNavigation, StreamDeltaKind, TranscriptLanding, TranscriptRowKind::*,
    TranscriptScrollPosition, WORKING_INDICATOR_FADE_OUT, WorkingIndicatorFade,
    active_navigation_turn_index, activity_group_is_live, activity_header_title,
    append_text_delta_to_session, assistant_response_footer, assistant_response_footer_index,
    assistant_response_footer_time, boss_trigger_burst_label, boss_trigger_entry_label,
    boss_trigger_entry_tooltip, boss_trigger_group, compact_driver_error,
    fenced_code, fitted_file_tree_width, fitted_panel_widths, folded_transcript_row_kinds,
    folded_transcript_rows_with_visibility, format_worked_duration, format_working_elapsed,
    maintain_transcript_anchor, message_opens_turn,
    message_starts_followup_turn, navigation_preview_snippet, navigation_rail_fade_visibility,
    navigation_rail_height, navigation_rail_scale, next_navigation_turn_index,
    paused_toast_duration, pop_stream_batch, previous_navigation_turn_index, prompt_answer_index,
    push_reasoning_delta, push_transcript_activity, response_footer_message_index,
    response_row_turn_id, retain_fading_queued_card, retain_fading_working_indicator,
    row_starts_followup_turn, send_holds_transcript_position, session_accepts_turn_output,
    session_is_reapable, settle_stream_segment, should_refresh_branch_after_activity,
    should_show_navigation_rail, should_show_scroll_to_bottom, sidebar_slide_right_panel_widths,
    still_archived_sessions, tail_rejoin_follows_anchor, task_notification_target,
    task_notification_tag, transcript_anchor_end_space, transcript_navigation_turns,
    transcript_position_landing, transcript_rests_at_tail, transcript_row_kinds,
    transcript_row_splice, transcript_rows_fingerprint, update_transcript_activity,
    widened_panel_width_for_file_editor, widened_panel_width_for_review,
};

use crate::git_branch::BranchEntry;
use crate::model::{
    ActivityItem, ActivityKind, AgentSession, AtomRefKind, Checkpoint, CheckpointFile,
    CheckpointStatus, ConfigActivation, DriverEvent, Message, MessageAttachment, MessageRole,
    Project, ProviderKind, QueuedMessage, ReasoningBlock, RuntimeEventCursor, RuntimeMode,
    SessionStatus, SessionWorkspace, TranscriptBlock, TranscriptNotice, TranscriptNoticeStatus,
    TurnStatus, UserInputOption, UserInputQuestion, unix_time,
};

#[test]
fn offline_remote_recovery_preserves_human_text_and_payloads() {
    use crate::persistence::{ComposerDraft, ComposerDraftAnnotation};
    let mut submission =
        ComposerSubmission::plain("generated annotation header and provider prompt".into());
    submission.human_content = Some(format!(
        "Please inspect {}",
        crate::input::INLINE_ATOM_MARKER
    ));
    submission.atoms.push(ComposerInlineAtom {
        marker: "Please inspect ".len(),
        kind: ComposerAtomKind::PastedText("pasted\npayload".into()),
        revision: Uuid::new_v4(),
        paste_category: None,
    });
    submission
        .annotations
        .push(super::TranscriptAnnotation::from(ComposerDraftAnnotation {
            id: 1,
            message_id: Uuid::new_v4(),
            spans: Vec::new(),
            comment: "annotation comment".into(),
            file: None,
            history: None,
        }));
    submission
        .attachments
        .push(crate::model::MessageAttachment {
            path: "/remote/image.png".into(),
            mention: "image.png".into(),
            name: "image.png".into(),
            is_dir: false,
            is_image: true,
            blob_reference: Some("blob:fixture".into()),
            pasted_text_preview: None,
            session_id: None,
        });
    let recovered: ComposerDraft =
        serde_json::from_slice(&serde_json::to_vec(&submission.recovery_draft()).unwrap()).unwrap();
    assert_eq!(recovered.text, "Please inspect pasted\npayload");
    assert_eq!(recovered.annotations[0].comment, "annotation comment");
    assert_eq!(
        recovered.attachments,
        submission.recovery_draft().attachments
    );
}

#[test]
fn structured_user_input_preserves_question_order_and_custom_answer_precedence() {
    let questions = vec![
        UserInputQuestion {
            id: "environment".into(),
            header: "Environment".into(),
            question: "Where should this deploy?".into(),
            options: vec![UserInputOption {
                label: "Preview".into(),
                description: None,
            }],
            multi_select: false,
        },
        UserInputQuestion {
            id: "notes".into(),
            header: "Notes".into(),
            question: "Anything else?".into(),
            options: Vec::new(),
            multi_select: false,
        },
    ];
    let mut pending = PendingUserInput::new("request-1".into(), questions);
    pending
        .selections
        .insert("environment".into(), vec!["Preview".into()]);
    pending
        .selections
        .insert("notes".into(), vec!["stale choice".into()]);
    pending
        .custom_answers
        .insert("notes".into(), "Use the EU region".into());

    let answers = pending.answers();
    assert_eq!(answers[0].question_id, "environment");
    assert_eq!(answers[0].answers, ["Preview"]);
    assert_eq!(answers[1].question_id, "notes");
    assert_eq!(answers[1].answers, ["Use the EU region"]);
}
use gpui::{ListAlignment, ListOffset, ListState, Pixels, px};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};
use uuid::Uuid;

fn attach_changed_files(session: &mut AgentSession, files: Vec<CheckpointFile>) {
    let turn = session.turns.last_mut().expect("the test has a turn");
    turn.checkpoint = Some(Checkpoint {
        turn_count: turn.turn_count,
        git_ref: format!("refs/waku/test-turn-{}", turn.turn_count),
        status: CheckpointStatus::Ready,
        files,
        additions: 0,
        deletions: 0,
        created_at: 1,
    });
    turn.checkpoint
        .as_mut()
        .expect("checkpoint was just attached")
        .refresh_totals();
}

#[test]
fn catalog_refresh_preserves_a_first_hidden_turn_during_preparation() {
    let mut qa = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    qa.begin_hidden_turn("Review this commit");
    let id = qa.id;
    let mut sessions = vec![qa];
    let preparing = HashSet::from([id]);
    // A startup snapshot predates the first provider registration. It must
    // leave the selected QA session (and its workspace) available.
    for fresh in [true, false] {
        let removed = merge_remote_session_catalog(
            &mut sessions,
            Vec::new(),
            |_| true,
            |_| false,
            fresh,
            &preparing,
        );
        assert!(removed.is_empty());
        assert_eq!(sessions[0].id, id);
        assert!(sessions[0].active_turn_id().is_some());
    }
    // Once registered, normal catalog ownership and deletion resume.
    let removed = merge_remote_session_catalog(
        &mut sessions,
        Vec::new(),
        |_| true,
        |_| false,
        false,
        &HashSet::new(),
    );
    assert_eq!(removed, vec![id]);
    assert!(sessions.is_empty());
}

#[test]
fn catalog_refresh_keeps_first_prompt_connecting_until_preparation_finishes() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let id = session.id;
    let mut registered = session.list_projection();
    registered.status = SessionStatus::Idle;
    registered.title = "Registered task".into();

    let turn_id = session.begin_turn("First prompt");
    session.status = SessionStatus::Connecting;
    let mut sessions = vec![session];

    // Registration can publish an idle row before preparation returns
    // the driver to the desktop and the first prompt can be dispatched.
    merge_remote_session_catalog(
        &mut sessions,
        vec![registered.clone()],
        |_| true,
        |_| false,
        false,
        &HashSet::from([id]),
    );
    assert_eq!(sessions[0].status, SessionStatus::Connecting);
    assert_eq!(sessions[0].active_turn_id(), Some(turn_id));
    assert_eq!(sessions[0].title, registered.title);

    merge_remote_session_catalog(
        &mut sessions,
        vec![registered],
        |_| true,
        |_| false,
        false,
        &HashSet::new(),
    );
    assert_eq!(sessions[0].status, SessionStatus::Idle);
}

#[test]
fn remote_catalog_claims_include_client_drafts_only_for_its_projects() {
    let project = Project::from_path(std::path::PathBuf::from("/remote/project"));
    let draft = AgentSession::new(project.id, ProviderKind::Codex);
    let local_draft = AgentSession::new(Uuid::new_v4(), ProviderKind::Pi);
    let mut catalog = super::RemoteTaskStateSnapshot {
        projects: vec![project],
        sessions: Vec::new(),
    };
    let mut sessions = vec![draft.clone(), local_draft];
    // Startup's cached snapshot and a subsequent empty live snapshot both
    // need to route the standing draft's picker and first prompt remotely.
    for _ in 0..2 {
        assert_eq!(
            super::remote_catalog_session_ids(&catalog.projects, &catalog.sessions, &sessions),
            vec![draft.id]
        );
        merge_remote_session_catalog(
            &mut sessions,
            Vec::new(),
            |_| true,
            |_| false,
            true,
            &HashSet::new(),
        );
    }
    let reported = AgentSession::new(catalog.projects[0].id, ProviderKind::Claude);
    catalog.sessions.push(reported.clone());
    let claims = super::remote_catalog_session_ids(&catalog.projects, &catalog.sessions, &sessions);
    assert_eq!(claims.len(), 2);
    assert!(claims.contains(&draft.id));
    assert!(claims.contains(&reported.id));
}

#[test]
fn remote_catalog_hides_boss_managed_sessions_without_the_experiment() {
    let mut employee = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    employee.boss_managed = true;
    let task = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    assert!(super::remote_session_visible(&task, false));
    assert!(super::remote_session_visible(&employee, true));
    assert!(!super::remote_session_visible(&employee, false));
}

#[test]
fn remote_task_catalog_adds_web_tasks_without_replacing_hydrated_detail() {
    let project_id = Uuid::new_v4();
    let mut local = AgentSession::new(project_id, ProviderKind::Codex);
    local.title = "Local title".into();
    local
        .messages
        .push(Message::new(MessageRole::User, "keep this transcript"));
    let local_id = local.id;

    let mut local_projection = local.list_projection();
    local_projection.title = "Renamed elsewhere".into();
    local_projection.status = SessionStatus::Waiting;
    local_projection.updated_at += 10;

    let mut web_task = AgentSession::new(project_id, ProviderKind::Claude).list_projection();
    web_task.title = "Created in Web".into();
    let web_task_id = web_task.id;

    let mut catalog = vec![local];
    let removed = merge_remote_session_catalog(
        &mut catalog,
        vec![local_projection, web_task],
        |_| false,
        |_| false,
        false,
        &HashSet::new(),
    );

    assert!(removed.is_empty());
    assert_eq!(catalog.len(), 2);
    let merged_local = catalog
        .iter()
        .find(|session| session.id == local_id)
        .unwrap();
    assert_eq!(merged_local.title, "Renamed elsewhere");
    assert_eq!(merged_local.status, SessionStatus::Waiting);
    assert_eq!(merged_local.messages.len(), 1);
    assert_eq!(merged_local.messages[0].content, "keep this transcript");
    assert!(catalog.iter().any(|session| session.id == web_task_id));
}

#[test]
fn employee_catalog_selection_updates_hydrated_live_and_reconnected_clients() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Devin);
    session.boss_managed = true;
    session.begin_turn("Keep the employee transcript");
    let mut client = vec![session.clone()];
    session.provider = ProviderKind::Codex;
    session.model = Some("gpt-6-luna".into());
    session.reasoning_effort = Some("max".into());
    for (fresh, live, effort) in [(false, true, Some("max")), (true, false, None)] {
        session.reasoning_effort = effort.map(str::to_owned);
        merge_remote_session_catalog(
            &mut client,
            vec![session.list_projection()],
            |_| true,
            |_| live,
            fresh,
            &HashSet::new(),
        );
        let reflected = &client[0];
        assert_eq!(reflected.provider, session.provider);
        assert_eq!(reflected.model, session.model);
        assert_eq!(reflected.reasoning_effort, session.reasoning_effort);
        assert!(reflected.detail_loaded);
        assert_eq!(reflected.messages.len(), session.messages.len());
        assert_eq!(reflected.messages[0].content, session.messages[0].content);
    }
}

#[test]
fn catalog_merge_carries_the_confirmed_activation_mark_forward() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.model = Some("gpt-6".into());
    session.reasoning_effort = Some("low".into());
    session.metadata_revision = 3;
    session.config_activation = Some(ConfigActivation {
        generation: 1,
        revision: 5,
    });
    let mut client = vec![session.clone()];

    // A snapshot built before the activation owns no effective fields and
    // cannot lower the mark — the stale redeliveries it would unlock stay
    // rejected.
    let mut stale_projection = session.list_projection();
    stale_projection.model = Some("gpt-5.5".into());
    stale_projection.reasoning_effort = Some("high".into());
    stale_projection.metadata_revision = 2;
    stale_projection.config_activation = Some(ConfigActivation {
        generation: 1,
        revision: 2,
    });
    merge_remote_session_catalog(
        &mut client,
        vec![stale_projection],
        |_| true,
        |_| false,
        true,
        &HashSet::new(),
    );
    assert_eq!(client[0].model.as_deref(), Some("gpt-6"));
    assert_eq!(client[0].reasoning_effort.as_deref(), Some("low"));
    assert_eq!(
        client[0].config_activation,
        Some(ConfigActivation {
            generation: 1,
            revision: 5
        })
    );

    // A newer metadata choice updates the selected values; the independent
    // activation mark merges forward alongside it.
    let mut newer = session.clone();
    newer.model = Some("gpt-6.1".into());
    newer.reasoning_effort = Some("high".into());
    newer.metadata_revision = 4;
    newer.config_activation = Some(ConfigActivation {
        generation: 1,
        revision: 6,
    });
    merge_remote_session_catalog(
        &mut client,
        vec![newer.list_projection()],
        |_| true,
        |_| false,
        true,
        &HashSet::new(),
    );
    assert_eq!(client[0].model.as_deref(), Some("gpt-6.1"));
    assert_eq!(client[0].reasoning_effort.as_deref(), Some("high"));
    assert_eq!(
        client[0].config_activation,
        Some(ConfigActivation {
            generation: 1,
            revision: 6
        })
    );
}

#[test]
fn remote_task_catalog_adopts_workspace_for_skeletons_only() {
    let project_id = Uuid::new_v4();
    let worktree = SessionWorkspace::Worktree {
        path: std::path::PathBuf::from("/tmp/worktrees/task"),
        name: "task".into(),
        branch: Some("waku/task".into()),
        base_branch: None,
        adopted_by: None,
        borrowed: false,
    };

    // A skeleton row has no workspace of its own beyond what the daemon
    // stored — the projection's column is authoritative for it.
    let skeleton = AgentSession::new(project_id, ProviderKind::Codex).list_projection();
    assert_eq!(skeleton.workspace, SessionWorkspace::Local);
    let skeleton_id = skeleton.id;
    let mut remote = skeleton.clone();
    remote.workspace = worktree.clone();

    // A hydrated session may hold an unsaved move; the projection must not
    // clobber it.
    let mut hydrated = AgentSession::new(project_id, ProviderKind::Codex);
    hydrated.workspace = worktree.clone();
    let hydrated_id = hydrated.id;
    let mut stale_remote = hydrated.list_projection();
    stale_remote.workspace = SessionWorkspace::Local;

    let mut catalog = vec![skeleton, hydrated];
    merge_remote_session_catalog(
        &mut catalog,
        vec![remote, stale_remote],
        |_| false,
        |_| false,
        false,
        &HashSet::new(),
    );

    assert_eq!(
        catalog
            .iter()
            .find(|session| session.id == skeleton_id)
            .map(|session| &session.workspace),
        Some(&worktree)
    );
    assert_eq!(
        catalog
            .iter()
            .find(|session| session.id == hydrated_id)
            .map(|session| &session.workspace),
        Some(&worktree)
    );
}

#[test]
fn fresh_catalog_keeps_incognito_sessions_but_still_removes_ordinary_ones() {
    let project_id = Uuid::new_v4();
    // A daemon restart: the fresh catalog knows only what the store held,
    // so both of these rows are absent from it.
    let mut incognito = AgentSession::new(project_id, ProviderKind::Codex);
    incognito.incognito = true;
    incognito.detail_loaded = true;
    incognito.begin_turn("off the record");
    let incognito_id = incognito.id;

    let mut ordinary = AgentSession::new(project_id, ProviderKind::Codex);
    ordinary.detail_loaded = true;
    ordinary.begin_turn("on the record");
    let ordinary_id = ordinary.id;

    // The incognito skeleton another client learned about is not kept — it
    // lacks the transcript a re-push needs and returns with its owner's.
    let mut skeleton = incognito.list_projection();
    skeleton.id = Uuid::new_v4();
    let skeleton_id = skeleton.id;

    let mut catalog = vec![incognito, ordinary, skeleton];
    let removed = merge_remote_session_catalog(
        &mut catalog,
        Vec::new(),
        |_| true,
        |_| false,
        true,
        &HashSet::new(),
    );

    assert_eq!(removed, vec![ordinary_id, skeleton_id]);
    assert_eq!(catalog.len(), 1);
    assert!(catalog.iter().any(|session| session.id == incognito_id));
}

#[test]
fn non_fresh_catalog_removes_incognito_sessions_like_any_other() {
    let project_id = Uuid::new_v4();
    // Same-daemon revision: a deleted incognito task stays deleted — the
    // restart survival is not a resurrection.
    let mut incognito = AgentSession::new(project_id, ProviderKind::Codex);
    incognito.incognito = true;
    incognito.detail_loaded = true;
    incognito.begin_turn("off the record");
    let incognito_id = incognito.id;

    let mut catalog = vec![incognito];
    let removed = merge_remote_session_catalog(
        &mut catalog,
        Vec::new(),
        |_| true,
        |_| false,
        false,
        &HashSet::new(),
    );

    assert_eq!(removed, vec![incognito_id]);
    assert!(catalog.is_empty());
}

#[test]
fn remote_project_catalog_reconciles_by_id_instead_of_doubling() {
    let mut owned = Project::from_path(std::path::PathBuf::from("/work/owned"));
    owned.starred = true;
    let owned_id = owned.id;
    // A row claims were lost on mid-edit: unclaimed until the snapshot
    // reports it again. Merging must update it, never append a twin.
    let ghost = Project::from_path(std::path::PathBuf::from("/work/ghost"));
    let ghost_id = ghost.id;
    let other_daemon = Project::from_path(std::path::PathBuf::from("/work/foreign"));
    let other_id = other_daemon.id;

    let mut catalog = vec![owned.clone(), ghost, other_daemon];
    let mut incoming = Project::from_path(std::path::PathBuf::from("/work/owned"));
    incoming.id = owned_id;
    incoming.starred = false;
    let mut ghost_refresh = Project::from_path(std::path::PathBuf::from("/work/ghost"));
    ghost_refresh.id = ghost_id;
    let added = Project::from_path(std::path::PathBuf::from("/work/added"));
    let added_id = added.id;

    merge_remote_project_catalog(
        &mut catalog,
        vec![incoming, ghost_refresh, added],
        // Only `owned` routes to the merging daemon — `foreign` belongs to
        // another and `ghost` is unclaimed.
        |id| id == owned_id,
    );

    assert_eq!(catalog.len(), 4);
    assert_eq!(
        catalog
            .iter()
            .filter(|project| project.id == ghost_id)
            .count(),
        1,
        "the re-reported unclaimed row must not double",
    );
    assert!(!catalog.iter().find(|p| p.id == owned_id).unwrap().starred);
    assert!(catalog.iter().any(|project| project.id == other_id));
    assert!(catalog.iter().any(|project| project.id == added_id));
}

#[test]
fn remote_project_catalog_removes_only_rows_the_merging_daemon_owns() {
    let owned = Project::from_path(std::path::PathBuf::from("/work/owned"));
    let foreign = Project::from_path(std::path::PathBuf::from("/work/foreign"));
    let foreign_id = foreign.id;
    let mut catalog = vec![owned, foreign];

    // An empty snapshot deletes what the daemon dropped but must never touch
    // rows claimed to another daemon.
    merge_remote_project_catalog(&mut catalog, Vec::new(), |id| id != foreign_id);
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].id, foreign_id);
}

#[test]
fn composer_only_offers_stop_after_submission_preparation() {
    let mut idle = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    idle.status = SessionStatus::Idle;
    assert_eq!(
        composer_submit_action(Some(&idle), false, false),
        ComposerSubmitAction::Send
    );

    let mut connecting = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    connecting.status = SessionStatus::Connecting;
    assert_eq!(
        composer_submit_action(Some(&connecting), true, false),
        ComposerSubmitAction::Preparing
    );
    assert_eq!(
        composer_submit_action(Some(&connecting), false, false),
        ComposerSubmitAction::Stop
    );

    let mut working = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    working.status = SessionStatus::Working;
    assert_eq!(
        composer_submit_action(Some(&working), false, false),
        ComposerSubmitAction::Stop
    );

    let mut failed = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    failed.status = SessionStatus::Failed;
    assert_eq!(
        composer_submit_action(Some(&failed), false, false),
        ComposerSubmitAction::Send
    );
}

#[test]
fn composer_offers_continue_only_for_an_empty_composer_on_a_stopped_turn() {
    let mut stopped = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    stopped.begin_turn("do the thing");
    stopped.finish_active_turn(TurnStatus::Interrupted);
    stopped.status = SessionStatus::Idle;

    // Stopped via Stop, an app quit, or an orphaned runtime — all land on
    // Idle with the last turn Interrupted, and all offer Continue.
    assert_eq!(
        composer_submit_action(Some(&stopped), false, false),
        ComposerSubmitAction::Continue
    );
    // A draft is a send, not a continue.
    assert_eq!(
        composer_submit_action(Some(&stopped), false, true),
        ComposerSubmitAction::Send
    );
    // Preparation still wins over everything.
    assert_eq!(
        composer_submit_action(Some(&stopped), true, false),
        ComposerSubmitAction::Preparing
    );

    // A failed last turn — a provider error, or the runtime dying with its
    // daemon — is equally resumable, so it offers Continue too.
    let mut failed_turn = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    failed_turn.begin_turn("do the thing");
    failed_turn.finish_active_turn(TurnStatus::Failed);
    failed_turn.status = SessionStatus::Failed;
    assert_eq!(
        composer_submit_action(Some(&failed_turn), false, false),
        ComposerSubmitAction::Continue
    );

    // A settled turn does not qualify — only an unsettled one.
    let mut finished = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    finished.begin_turn("done");
    finished.finish_active_turn(TurnStatus::Completed);
    finished.status = SessionStatus::Idle;
    assert_eq!(
        composer_submit_action(Some(&finished), false, false),
        ComposerSubmitAction::Send
    );

    // A running turn's interrupted predecessor does not qualify either.
    let mut running = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    running.begin_turn("first");
    running.finish_active_turn(TurnStatus::Interrupted);
    running.begin_turn("second");
    running.status = SessionStatus::Working;
    assert_eq!(
        composer_submit_action(Some(&running), false, false),
        ComposerSubmitAction::Stop
    );
}

#[test]
fn connecting_status_does_not_hide_a_started_provider_turn() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("inspect the project");
    session.mark_active_turn_provider_started();
    session.status = SessionStatus::Connecting;

    assert!(session_has_active_provider_turn(&session));
}

#[test]
fn foreground_output_recovers_a_missed_provider_turn_start() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("inspect the project");
    session.status = SessionStatus::Connecting;

    assert!(!session_has_active_provider_turn(&session));
    assert!(session_accepts_turn_output(&mut session));
    assert_eq!(session.status, SessionStatus::Working);
    assert!(session_has_active_provider_turn(&session));
}

#[test]
fn steer_waits_during_assistant_text_but_not_reasoning_or_tools() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("inspect the project");
    session.mark_active_turn_provider_started();

    session.status = SessionStatus::Working;
    assert!(session_accepts_immediate_steer(&session));

    session.push_message(MessageRole::Assistant, "Final reply");
    session.messages.last_mut().unwrap().streaming = true;
    assert!(!session_accepts_immediate_steer(&session));
    session.messages.last_mut().unwrap().streaming = false;
    assert!(session_accepts_immediate_steer(&session));

    session.status = SessionStatus::Waiting;
    assert!(session_accepts_immediate_steer(&session));

    session.status = SessionStatus::Connecting;
    assert!(!session_accepts_immediate_steer(&session));

    session.status = SessionStatus::Background;
    assert!(session_accepts_immediate_steer(&session));

    // A backgrounded status without a live provider turn is not steerable.
    session.turns.last_mut().unwrap().status = TurnStatus::Completed;
    assert!(!session_accepts_immediate_steer(&session));
}

#[test]
fn deferred_steers_deliver_once_in_order_when_text_yields_to_tools() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Devin);
    session.begin_turn("inspect the project");
    session.mark_active_turn_provider_started();
    session.status = SessionStatus::Working;
    session.push_message(MessageRole::Assistant, "I will inspect the tests.");
    session.messages.last_mut().unwrap().streaming = true;
    let first = QueuedMessage::new("focus on the failing test");
    let second = QueuedMessage::new("also check its callers");
    // Ordinary follow-ups and provider-rejected steers stay queued.
    let follow_up = QueuedMessage::new("a separate task");
    let rejected = QueuedMessage::new("provider rejected this steer");
    let turn_id = session.active_turn_id().unwrap();
    let mut deferred = std::collections::VecDeque::from([
        DeferredSteer {
            turn_id: Some(turn_id),
            queued_id: first.id,
        },
        DeferredSteer {
            turn_id: Some(turn_id),
            queued_id: second.id,
        },
    ]);
    let expected = vec![first.id, second.id];
    append_queued_steer_preview(&mut session, &first);
    append_queued_steer_preview(&mut session, &second);
    session.queued_messages = vec![follow_up, first, second, rejected];

    // Preview rows must not hide the still-streaming assistant message.
    assert!(!session_accepts_immediate_steer(&session));
    assert!(take_ready_deferred_steers(&session, &mut deferred, true).is_empty());

    // A new reasoning/tool step closes the text segment without ending the turn.
    session.messages[1].streaming = false;
    assert_eq!(
        take_ready_deferred_steers(&session, &mut deferred, true),
        expected
    );
    assert!(take_ready_deferred_steers(&session, &mut deferred, true).is_empty());
    assert_eq!(session.active_turn_id(), Some(turn_id));
}

#[test]
fn a_steer_requested_before_attachment_waits_for_the_driver_and_first_turn() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Devin);
    session.status = SessionStatus::Connecting;
    let queued = QueuedMessage::new("focus on the failing test");
    let queued_id = queued.id;
    session.queued_messages.push(queued);
    let mut deferred = VecDeque::from([DeferredSteer {
        turn_id: None,
        queued_id,
    }]);

    assert!(take_ready_deferred_steers(&session, &mut deferred, false).is_empty());
    session.begin_turn("inspect the project");
    session.mark_active_turn_provider_started();
    session.status = SessionStatus::Working;
    assert!(take_ready_deferred_steers(&session, &mut deferred, false).is_empty());
    assert_eq!(deferred[0].turn_id, session.active_turn_id());

    assert_eq!(
        take_ready_deferred_steers(&session, &mut deferred, true),
        [queued_id]
    );
    assert!(take_ready_deferred_steers(&session, &mut deferred, true).is_empty());
}

#[test]
fn deferred_steers_do_not_survive_queue_removal_or_a_new_turn() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Devin);
    session.begin_turn("inspect the project");
    session.mark_active_turn_provider_started();
    session.status = SessionStatus::Working;
    let queued = QueuedMessage::new("steer this turn");
    let turn_id = session.active_turn_id().unwrap();
    let mut deferred = std::collections::VecDeque::from([
        DeferredSteer {
            turn_id: Some(turn_id),
            queued_id: Uuid::new_v4(),
        },
        DeferredSteer {
            turn_id: Some(turn_id),
            queued_id: queued.id,
        },
    ]);
    session.queued_messages.push(queued);
    session.turns.last_mut().unwrap().status = TurnStatus::Interrupted;
    assert!(take_ready_deferred_steers(&session, &mut deferred, true).is_empty());
    assert!(deferred.is_empty());

    session.begin_turn("next task");
    session.mark_active_turn_provider_started();
    deferred.push_back(DeferredSteer {
        turn_id: Some(turn_id),
        queued_id: session.queued_messages[0].id,
    });
    assert!(take_ready_deferred_steers(&session, &mut deferred, true).is_empty());
    deferred.push_back(DeferredSteer {
        turn_id: session.active_turn_id(),
        queued_id: Uuid::new_v4(),
    });
    assert!(take_ready_deferred_steers(&session, &mut deferred, true).is_empty());
    assert!(deferred.is_empty());
}

#[test]
fn queued_steer_preview_follows_streaming_text_and_is_idempotent() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("inspect the project");
    session.push_message(MessageRole::Assistant, "still streaming");
    session.messages.last_mut().unwrap().streaming = true;
    let queued = QueuedMessage::new("follow up now");

    assert!(append_queued_steer_preview(&mut session, &queued));
    assert_eq!(session.messages.len(), 3);
    assert!(session.messages[1].streaming);
    assert_eq!(session.messages[2].id, queued.id);
    assert_eq!(session.messages[2].role, MessageRole::User);
    assert_eq!(session.messages[2].content, "follow up now");
    assert!(!append_queued_steer_preview(&mut session, &queued));
    assert_eq!(session.messages.len(), 3);
}

/// A steer parked while text streams leaves the message flow and the queue
/// card: its preview row trails the working indicator at the transcript's
/// end, stacking in park order. Clearing the parked entries returns the
/// previews to plain message rows, so queue membership is a fold input the
/// fingerprint must cover.
#[test]
fn parked_steer_previews_trail_the_working_indicator() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("inspect the project");
    session.status = SessionStatus::Working;
    session.push_message(MessageRole::Assistant, "still streaming");
    session.messages.last_mut().unwrap().streaming = true;

    let first = QueuedMessage::new("first steer");
    let second = QueuedMessage::new("second steer");
    assert!(append_queued_steer_preview(&mut session, &first));
    assert!(append_queued_steer_preview(&mut session, &second));
    session.queued_messages = vec![first, second];

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![
            Message(0),
            Message(1),
            WorkingIndicator,
            Message(2),
            Message(3)
        ]
    );

    let parked_fingerprint = transcript_rows_fingerprint(&session, &HashSet::new(), None);
    session.queued_messages.clear();
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![
            Message(0),
            Message(1),
            Message(2),
            Message(3),
            WorkingIndicator
        ]
    );
    assert_ne!(
        transcript_rows_fingerprint(&session, &HashSet::new(), None),
        parked_fingerprint,
        "dropping the parked steers moved the rows but not the fingerprint"
    );
}

#[test]
fn steer_results_are_only_accepted_into_a_running_turn() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Claude);
    assert!(!session_accepts_steer_result(&session));

    session.begin_turn("inspect the project");
    assert!(session_accepts_steer_result(&session));

    session.turns.last_mut().unwrap().status = TurnStatus::Interrupted;
    assert!(!session_accepts_steer_result(&session));

    session.begin_turn("follow up");
    assert!(session_accepts_steer_result(&session));
    session.turns.last_mut().unwrap().status = TurnStatus::Completed;
    assert!(!session_accepts_steer_result(&session));
}

#[test]
fn completed_mutating_activities_refresh_git_status() {
    assert!(should_refresh_branch_after_activity(
        ActivityKind::FileChange,
        true
    ));
    assert!(should_refresh_branch_after_activity(
        ActivityKind::Command,
        true
    ));
    assert!(!should_refresh_branch_after_activity(
        ActivityKind::FileChange,
        false
    ));
    assert!(!should_refresh_branch_after_activity(
        ActivityKind::FileRead,
        true
    ));
}

#[test]
fn escape_stop_requires_a_matching_second_press_and_expires() {
    let session_id = Uuid::new_v4();
    let target = EscapeStopTarget::Turn {
        session_id,
        turn_id: Some(Uuid::new_v4()),
    };
    let other_turn = EscapeStopTarget::Turn {
        session_id,
        turn_id: Some(Uuid::new_v4()),
    };
    let mut confirmation = EscapeStopConfirmation::default();
    let now = Instant::now();

    let first_arm = match confirmation.press(target, now) {
        EscapeStopPress::Arm(arm) => arm,
        EscapeStopPress::Stop => panic!("the first press must arm Stop"),
    };
    assert!(confirmation.is_armed_for(target, now + Duration::from_secs(2)));
    assert_eq!(
        confirmation.press(target, now + Duration::from_secs(2)),
        EscapeStopPress::Stop
    );
    assert!(!confirmation.is_armed_for(target, now + Duration::from_secs(2)));

    assert_eq!(ESCAPE_STOP_CONFIRMATION_TIMEOUT, Duration::from_secs(3));
    let second_arm = match confirmation.press(target, now) {
        EscapeStopPress::Arm(arm) => arm,
        EscapeStopPress::Stop => panic!("an unarmed confirmation must arm Stop"),
    };
    assert!(!confirmation.is_armed_for(target, now + Duration::from_secs(3)));
    let replacement_arm = match confirmation.press(other_turn, now + Duration::from_secs(3)) {
        EscapeStopPress::Arm(arm) => arm,
        EscapeStopPress::Stop => panic!("an expired or different target must arm Stop again"),
    };
    assert!(!confirmation.expire(first_arm));
    assert!(!confirmation.expire(second_arm));
    assert!(confirmation.expire(replacement_arm));
}

#[test]
fn toast_pause_preserves_time_with_a_readable_minimum() {
    assert_eq!(
        paused_toast_duration(Duration::from_secs(10), Duration::from_secs(3)),
        Duration::from_secs(7)
    );
    assert_eq!(
        paused_toast_duration(Duration::from_secs(1), Duration::from_secs(5)),
        Duration::from_millis(800)
    );
}

#[test]
fn dropped_files_mention_project_relative_paths() {
    let root = std::path::Path::new("/work/repo");
    assert_eq!(
        dropped_file_mention(
            Some(root),
            std::path::Path::new("/work/repo/src/main.rs"),
            false
        ),
        "src/main.rs"
    );
    assert_eq!(
        dropped_file_mention(Some(root), std::path::Path::new("/tmp/shot.png"), false),
        "/tmp/shot.png"
    );
    assert_eq!(
        dropped_file_mention(Some(root), std::path::Path::new("/work/repo/src"), true),
        "src/"
    );
    // The project root itself relativizes to nothing; keep it absolute.
    assert_eq!(
        dropped_file_mention(Some(root), std::path::Path::new("/work/repo"), true),
        "/work/repo/"
    );
    assert_eq!(
        dropped_file_mention(None, std::path::Path::new("/tmp/no project.png"), false),
        "/tmp/no project.png"
    );
}

fn file_attachment(mention: &str) -> MessageAttachment {
    MessageAttachment {
        path: std::path::PathBuf::from(mention),
        mention: mention.to_owned(),
        name: mention.to_owned(),
        is_dir: false,
        is_image: false,
        blob_reference: None,
        pasted_text_preview: None,
        session_id: None,
    }
}

#[test]
fn submissions_append_attachment_mentions_after_the_prompt() {
    let attachments = vec![file_attachment("src/a.rs"), file_attachment("shot.png")];
    assert_eq!(
        merged_submission("fix this", &attachments).as_deref(),
        Some("fix this @src/a.rs @shot.png")
    );
    // Attachments alone are a valid submission; blank text contributes
    // nothing but whitespace-trimming.
    assert_eq!(
        merged_submission("  ", &attachments).as_deref(),
        Some("@src/a.rs @shot.png")
    );
    assert_eq!(merged_submission(" plain ", &[]).as_deref(), Some("plain"));
    assert_eq!(merged_submission("   ", &[]), None);
}

#[test]
fn session_attachments_submit_as_task_references() {
    let session_id = Uuid::new_v4();
    let attachments = vec![MessageAttachment {
        session_id: Some(session_id),
        name: "Fix flake".to_owned(),
        ..file_attachment("unused")
    }];
    assert_eq!(
        merged_submission("ask it", &attachments).as_deref(),
        Some(format!("ask it [session \"Fix flake\" (task_id: {session_id})]").as_str())
    );
}

#[test]
fn pasted_text_preview_caps_at_two_hundred_characters() {
    let short = "  first line\nsecond line  ";
    assert_eq!(pasted_text_preview(short), "first line\nsecond line");
    let long = "x".repeat(300);
    let preview = pasted_text_preview(&long);
    assert_eq!(preview, format!("{}…", "x".repeat(200)));
    assert_eq!(pasted_text_preview("   "), "");
}

fn pasted_atom(marker: usize, text: &str) -> ComposerInlineAtom {
    ComposerInlineAtom {
        marker,
        revision: Uuid::new_v4(),
        paste_category: None,
        kind: ComposerAtomKind::PastedText(text.to_owned()),
    }
}

fn session_atom(marker: usize) -> ComposerInlineAtom {
    ComposerInlineAtom {
        marker,
        revision: Uuid::new_v4(),
        paste_category: None,
        kind: ComposerAtomKind::SessionRef {
            session_id: Uuid::nil(),
            title: "Big refactor".into(),
        },
    }
}

#[test]
fn reference_atoms_splice_their_token_and_chip() {
    use crate::input::INLINE_ATOM_MARKER as M;
    use waku_protocol::model::{
        AtomRefKind, MESSAGE_ATOM_END as END, MESSAGE_ATOM_OPEN as OPEN, MESSAGE_ATOM_REF as REF,
        atom_visible_text,
    };
    let atom = ComposerInlineAtom {
        marker: 0,
        revision: Uuid::new_v4(),
        paste_category: None,
        kind: ComposerAtomKind::Ref(ComposerRef {
            kind: AtomRefKind::Project,
            name: "Goddard".into(),
            target: "/abs/repo".into(),
            detail: "".into(),
        }),
    };
    assert_eq!(
        splice_inline_atoms(&format!("ship {M} first"), std::slice::from_ref(&atom)),
        "ship [project \"Goddard\" (path: /abs/repo)] first"
    );
    let display = atom_display_content(&format!("{M}"), &[atom]);
    assert_eq!(
        display,
        format!(
            "{OPEN}{REF}{kind}Goddard{END}",
            kind = AtomRefKind::Project.mark()
        )
    );
    assert_eq!(atom_visible_text(&display), "Goddard");
}

#[test]
fn skill_mentions_survive_draft_round_trip() {
    use super::composer::{composer_draft_content, restore_inline_atoms};
    use crate::input::INLINE_ATOM_MARKER as M;
    let atom = ComposerInlineAtom {
        marker: 4,
        revision: Uuid::new_v4(),
        paste_category: None,
        kind: ComposerAtomKind::Ref(ComposerRef {
            kind: AtomRefKind::Skill,
            name: "review".into(),
            target: "review".into(),
            detail: "".into(),
        }),
    };
    let content = format!("Use {M} here");
    let (body, saved) = composer_draft_content(&content, std::slice::from_ref(&atom));
    assert_eq!(body, "Use [skill \"review\" (name: review)] here");
    let (restored, atoms) = restore_inline_atoms(&body, &saved);
    assert_eq!(restored, content);
    assert_eq!(splice_inline_atoms(&restored, &atoms), body);
    assert_eq!(atoms[0].icon(), "icons/sparkle.svg");
}

#[test]
fn boss_prompt_project_reference_sets_response_context_only_for_one_project() {
    use super::transcript::single_project_prompt_context;

    let project = std::env::temp_dir().join("work/goddard");
    let other_project = std::env::temp_dir().join("work/other");
    let one = single_project_prompt_context(&format!(
        "inspect [project \"Goddard\" (path: {})] now",
        project.display()
    ))
    .unwrap();
    assert_eq!(one.project_root, project);
    assert_eq!(one.worktree, None);

    assert!(single_project_prompt_context("no project here").is_none());
    assert!(
        single_project_prompt_context(&format!(
            "[project \"A\" (path: {})] [project \"B\" (path: {})]",
            project.display(),
            other_project.display()
        ))
        .is_none()
    );
    assert!(
        single_project_prompt_context(&format!(
            "[project \"A\" (path: {})] [project \"B\" (path: {})]",
            project.display(),
            project.display()
        ))
        .is_some()
    );
}

#[test]
fn inline_atoms_splice_back_at_their_markers() {
    use crate::input::INLINE_ATOM_MARKER as M;
    // Each marker splices to its atom's payload in marker order — pasted
    // text verbatim, a session as its token — wherever the kinds interleave.
    let content = format!("fix this\n{M}\nand {M} then\n{M}");
    let atoms = vec![
        pasted_atom(0, "first\nblock"),
        session_atom(0),
        pasted_atom(0, " second\nblock "),
    ];
    assert_eq!(
        splice_inline_atoms(&content, &atoms),
        "fix this\nfirst\nblock\nand [session \"Big refactor\" (task_id: 00000000-0000-0000-0000-000000000000)] then\nsecond\nblock"
    );
    // A marker without an atom splices to nothing; an atom without a
    // marker folds onto the end, split off by a blank line.
    assert_eq!(
        splice_inline_atoms(&format!("fix this\n{M}"), &[pasted_atom(0, "  ")]),
        "fix this"
    );
    assert_eq!(
        splice_inline_atoms("fix this", &[pasted_atom(0, "a\nb"), session_atom(0)]),
        "fix this\n\na\nb\n\n[session \"Big refactor\" (task_id: 00000000-0000-0000-0000-000000000000)]"
    );
    assert_eq!(splice_inline_atoms("fix this", &[]), "fix this");
}

#[test]
fn atom_display_content_keeps_chips_and_payloads_round_trip() {
    use crate::input::INLINE_ATOM_MARKER as M;
    use waku_protocol::model::{
        MESSAGE_ATOM_END as END, MESSAGE_ATOM_OPEN as OPEN, atom_visible_text,
        encode_atom_session_id,
    };
    // What a send paints: the chip labels, not the provider payloads.
    let content = format!("fix {M} and {M} done");
    let atoms = vec![pasted_atom(0, "first\nblock"), session_atom(0)];
    let display = atom_display_content(&content, &atoms);
    let session_id = Uuid::nil();
    assert_eq!(
        display,
        format!(
            "fix {OPEN}Pasted text (2 lines){END} and {OPEN}{id}Big refactor{END} done",
            id = encode_atom_session_id(session_id),
        )
    );
    assert_eq!(
        atom_visible_text(&display),
        "fix Pasted text (2 lines) and Big refactor done"
    );

    // The wire atoms carry the payload an edit splices back inline.
    let wire: Vec<_> = atoms.iter().map(ComposerInlineAtom::message_atom).collect();
    assert_eq!(wire[0].label, "Pasted text (2 lines)");
    assert_eq!(wire[0].payload, "first\nblock");
    assert_eq!(wire[0].session_id, None);
    assert_eq!(wire[1].label, "Big refactor");
    assert_eq!(wire[1].session_id, Some(session_id));
    assert_eq!(
        atom_payload_content(&display, &wire),
        "fix first\nblock and [session \"Big refactor\" (task_id: 00000000-0000-0000-0000-000000000000)] done"
    );
}

#[test]
fn atom_display_content_escapes_markdown_in_labels() {
    use crate::input::INLINE_ATOM_MARKER as M;
    use waku_protocol::model::atom_visible_text;
    let mut atom = session_atom(0);
    atom.kind = ComposerAtomKind::SessionRef {
        session_id: Uuid::nil(),
        title: "use `x` *now*".into(),
    };
    let display = atom_display_content(&format!("{M}"), &[atom]);
    // The title's markdown-active characters stay literal inside the span.
    assert!(display.contains("use \\`x\\` \\*now\\*"));
    assert_eq!(atom_visible_text(&display), "use `x` *now*");
    // A paste category rides the label the composer showed.
    let mut bug = pasted_atom(0, "stack trace\nmore");
    bug.paste_category = Some("Bug report".to_owned());
    let display = atom_display_content(&format!("{M}"), &[bug]);
    assert!(display.contains("Bug report (2 lines)"));
}

#[test]
fn queued_preview_chips_annotations_and_atoms() {
    use super::composer::{QueuedPreviewPart, queued_message_preview_parts};
    use waku_protocol::model::{
        MESSAGE_ATOM_END as END, MESSAGE_ATOM_OPEN as OPEN, encode_atom_session_id,
    };

    // A parked follow-up carrying two annotations and a session atom —
    // the strings exactly as `submission_with_attachments` writes them.
    let content = concat!(
        "Annotation 1:\n> quoted agent text\n\nComment: fix this\n\n",
        "Annotation 2:\n> second passage\n> continues\n\nComment: \n\n",
        "When responding, refer to the annotations above by their label (e.g. \"Annotation 1\") when appropriate.\n\n",
        "now do it"
    );
    let display = format!(
        "> quoted agent text\n\nfix this\n\n> second passage\n> continues\n\nnow {OPEN}{id}Big refactor{END} do it",
        id = encode_atom_session_id(Uuid::nil())
    );
    let mut message = QueuedMessage::new(content);
    message.display_content = Some(display);
    assert_eq!(
        queued_message_preview_parts(&message),
        vec![
            QueuedPreviewPart::Chip {
                icon: Some("icons/compose.svg"),
                label: "fix this".into(),
            },
            QueuedPreviewPart::Chip {
                icon: Some("icons/compose.svg"),
                label: "second passage".into(),
            },
            QueuedPreviewPart::Text("now ".into()),
            QueuedPreviewPart::Chip {
                icon: Some("icons/chat.svg"),
                label: "Big refactor".into(),
            },
            QueuedPreviewPart::Text(" do it".into()),
        ]
    );
}

#[test]
fn voice_pad_appends_plain_composer_text_after_transcript() {
    use super::composer::append_composer_to_voice_pad;

    let submission = append_composer_to_voice_pad(
        ComposerSubmission::plain("spoken words".to_owned()),
        Some(ComposerSubmission::plain("typed draft".to_owned())),
    );

    assert_eq!(submission.prompt, "spoken words\n\ntyped draft");
    assert!(submission.display_content.is_none());
}

#[test]
fn voice_pad_appends_composer_annotations_atoms_and_attachments() {
    use super::composer::{append_composer_to_voice_pad, atom_display_content};
    use crate::md::selection::{CopySpec, Span, TextKey, TranscriptAnnotation};
    use std::rc::Rc;
    use waku_protocol::model::MessageAtom;

    let atom = session_atom("typed draft ".len());
    let quote: Rc<str> = Rc::from("quoted passage");
    let annotation = TranscriptAnnotation {
        id: 1,
        message_id: Uuid::nil(),
        spans: vec![Span {
            key: TextKey::new("message-0000", 0),
            range: 0..quote.len(),
            text: quote,
            block_break: false,
            copy: Rc::new(CopySpec::default()),
        }],
        comment: "annotation note".to_owned(),
        file: None,
        history: None,
        memory: None,
    };
    let composer_display = atom_display_content(
        &format!("typed draft {}", crate::input::INLINE_ATOM_MARKER),
        std::slice::from_ref(&atom),
    );
    let composer = ComposerSubmission {
        boss_reply: None,
        configuration: None,
        prompt: format!(
            "Annotation 1:\n> quoted passage\n\nComment: annotation note\n\nWhen responding, refer to the annotations above by their label (e.g. \"Annotation 1\") when appropriate.\n\ntyped draft {} @src/main.rs",
            atom.payload()
        ),
        display_content: Some(composer_display),
        human_content: Some("typed draft".to_owned()),
        attachments: vec![file_attachment("src/main.rs")],
        message_atoms: vec![MessageAtom {
            label: atom.label(),
            payload: atom.payload(),
            session_id: atom.session_id(),
        }],
        atoms: vec![atom],
        annotations: vec![annotation],
        queued_id: None,
        from_durable_queue: false,
        hidden: false,
    };

    let submission = append_composer_to_voice_pad(
        ComposerSubmission::plain("spoken words".to_owned()),
        Some(composer),
    );

    assert!(
        submission
            .prompt
            .starts_with("spoken words\n\nAnnotation 1:")
    );
    assert!(submission.prompt.contains("typed draft [session \"Big refactor\" (task_id: 00000000-0000-0000-0000-000000000000)] @src/main.rs"));
    assert!(
        submission
            .display_content
            .as_deref()
            .unwrap()
            .starts_with("spoken words\n\n")
    );
    assert!(
        submission
            .display_content
            .as_deref()
            .unwrap()
            .contains("Big refactor")
    );
    assert_eq!(
        submission.human_content.as_deref(),
        Some("spoken words\n\ntyped draft")
    );
    assert_eq!(submission.attachments.len(), 1);
    assert_eq!(submission.message_atoms.len(), 1);
    assert_eq!(submission.atoms.len(), 1);
    assert_eq!(submission.annotations.len(), 1);
}

#[test]
fn queued_preview_degrades_when_the_blocks_do_not_match() {
    use super::composer::{QueuedPreviewPart, queued_message_preview_parts};
    use waku_protocol::model::MESSAGE_ATOM_OPEN as OPEN;

    // Plain prompt: a single text run, nothing chip-shaped.
    let message = QueuedMessage::new("just a follow-up");
    assert_eq!(
        queued_message_preview_parts(&message),
        vec![QueuedPreviewPart::Text("just a follow-up".into())]
    );

    // A header claiming annotations whose quote blocks are missing from
    // the visible text falls back to that text untouched.
    let mut message = QueuedMessage::new(concat!(
        "Annotation 1:\n> quoted\n\nComment: note\n\n",
        "When responding, refer to the annotations above by their label (e.g. \"Annotation 1\") when appropriate.\n\n",
        "body"
    ));
    message.display_content = Some("no quote block here".to_owned());
    assert_eq!(
        queued_message_preview_parts(&message),
        vec![QueuedPreviewPart::Text("no quote block here".into())]
    );

    // An unterminated atom span keeps its label as text rather than
    // leaking the sentinel.
    let mut message = QueuedMessage::new("body");
    message.display_content = Some(format!("use {OPEN}loose label"));
    assert_eq!(
        queued_message_preview_parts(&message),
        vec![QueuedPreviewPart::Text("use loose label".into())]
    );
}

#[test]
fn queued_preview_items_turn_line_breaks_into_row_breaks() {
    use super::composer::{QueuedPreviewItem, QueuedPreviewPart, queued_preview_items};
    use QueuedPreviewItem::{Break, Chip, Word};

    let parts = vec![
        QueuedPreviewPart::Text("first line\n\nsecond".to_owned()),
        QueuedPreviewPart::Chip {
            icon: None,
            label: "chip".into(),
        },
        QueuedPreviewPart::Text(" tail\r\nend".to_owned()),
    ];
    assert_eq!(
        queued_preview_items(&parts),
        vec![
            Word("first ".into()),
            Word("line".into()),
            Break,
            // The blank line keeps a line-tall spacer so the break is
            // visible, not collapsed.
            Word(" ".into()),
            Break,
            Word("second".into()),
            Chip {
                icon: None,
                label: "chip".into()
            },
            // A leading space is its own separator item.
            Word(" ".into()),
            Word("tail".into()),
            Break,
            Word("end".into()),
        ]
    );
    // No text item may carry a line break — that is what centered the
    // flow's rows unevenly.
    for item in queued_preview_items(&parts) {
        if let Word(word) = item {
            assert!(
                !word.contains(['\n', '\r']),
                "word carries a break: {word:?}"
            );
        }
    }
}

#[test]
fn queued_edit_reseats_atom_spans_as_composer_chips() {
    use super::composer::atom_marker_content;
    use crate::input::INLINE_ATOM_MARKER as M;
    use waku_protocol::model::{AtomRefKind, MessageAtom};

    // A parked follow-up as `take_composer_submission` wrote it: three
    // chips — a paste, a session reference, a project — in order.
    let atoms = vec![
        ComposerInlineAtom {
            marker: 0,
            revision: Uuid::new_v4(),
            paste_category: Some("Pasted diff".to_owned()),
            kind: ComposerAtomKind::PastedText("pasted\nbody".to_owned()),
        },
        session_atom(0),
        ComposerInlineAtom {
            marker: 0,
            revision: Uuid::new_v4(),
            paste_category: None,
            kind: ComposerAtomKind::Ref(ComposerRef {
                kind: AtomRefKind::Project,
                name: "Goddard".into(),
                target: "/abs/repo".into(),
                detail: "".into(),
            }),
        },
    ];
    let typed = format!("fix {M} and {M} now {M}");
    let display = atom_display_content(&typed, &atoms);
    let wire: Vec<MessageAtom> = atoms.iter().map(ComposerInlineAtom::message_atom).collect();

    // Editing the parked prompt reseats each chip where its span stood —
    // the composer text carries markers, not spliced payloads.
    let (content, seated) = atom_marker_content(&display, &wire);
    assert_eq!(content, typed);
    assert_eq!(seated.len(), 3);
    let copied = waku_ui::clipboard::ChipContent::from_clipboard(
        &super::composer::message_clipboard_item(&display, &wire),
    ).unwrap();
    assert_eq!(copied.text, typed);
    assert_eq!(copied.atoms.len(), 3);
    assert!(matches!(&copied.atoms[0].1, waku_ui::clipboard::ClipboardAtom::PastedText { text, .. } if text == "pasted\nbody"));
    assert!(matches!(&copied.atoms[1].1, waku_ui::clipboard::ClipboardAtom::SessionRef { session_id, .. } if *session_id == Uuid::nil()));
    assert!(matches!(&copied.atoms[2].1, waku_ui::clipboard::ClipboardAtom::Reference { target, .. } if target == "/abs/repo"));

    // Chip identity and order survive: splicing the seats reproduces the
    // provider-facing text unchanged.
    assert_eq!(
        splice_inline_atoms(&content, &seated),
        concat!(
            "fix pasted\nbody and ",
            "[session \"Big refactor\" (task_id: 00000000-0000-0000-0000-000000000000)] ",
            "now [project \"Goddard\" (path: /abs/repo)]"
        )
    );
    match &seated[0].kind {
        ComposerAtomKind::PastedText(text) => assert_eq!(text, "pasted\nbody"),
        _ => panic!("paste chip lost"),
    }
    assert_eq!(seated[0].paste_category.as_deref(), Some("Pasted diff"));
    match &seated[1].kind {
        ComposerAtomKind::SessionRef { session_id, title } => {
            assert_eq!(*session_id, Uuid::nil());
            assert_eq!(&**title, "Big refactor");
        }
        _ => panic!("session chip lost"),
    }
    match &seated[2].kind {
        ComposerAtomKind::Ref(reference) => {
            assert_eq!(reference.kind, AtomRefKind::Project);
            assert_eq!(&*reference.name, "Goddard");
            assert_eq!(&*reference.target, "/abs/repo");
        }
        _ => panic!("reference chip lost"),
    }
}

#[test]
fn queued_edit_splices_spans_that_cannot_rebuild_a_chip() {
    use super::composer::atom_marker_content;
    use waku_protocol::model::{
        MESSAGE_ATOM_END as END, MESSAGE_ATOM_OPEN as OPEN, MessageAtom, encode_atom_session_id,
    };

    // A span past the atom list keeps its label as text, the same
    // fallback `atom_payload_content` uses.
    let display = format!("use {OPEN}Pasted text{END} twice");
    let (content, seated) = atom_marker_content(&display, &[]);
    assert_eq!(content, "use Pasted text twice");
    assert!(seated.is_empty());

    // A session span whose stored payload is no longer its token splices
    // the payload verbatim rather than fabricating a chip.
    let display = format!(
        "see {OPEN}{id}Big refactor{END} done",
        id = encode_atom_session_id(Uuid::nil())
    );
    let atoms = vec![MessageAtom {
        label: "Big refactor".into(),
        payload: "loose text".into(),
        session_id: Some(Uuid::nil()),
    }];
    let (content, seated) = atom_marker_content(&display, &atoms);
    assert_eq!(content, "see loose text done");
    assert!(seated.is_empty());

    // And a text-only queued prompt restores untouched.
    let (content, seated) = atom_marker_content("plain follow-up", &[]);
    assert_eq!(content, "plain follow-up");
    assert!(seated.is_empty());
}

#[test]
fn editing_a_queued_prompt_round_trips_through_the_composer() {
    use super::composer::atom_marker_content;
    use crate::input::INLINE_ATOM_MARKER as M;

    // The parked entry carries the provider text, the chip-marked
    // display, and the wire atoms `into_queued_message` stored.
    let atoms = vec![session_atom(0)];
    let display = atom_display_content(&format!("ship {M} first"), &atoms);
    let mut message = QueuedMessage::new(
        "ship [session \"Big refactor\" (task_id: 00000000-0000-0000-0000-000000000000)] first",
    );
    message.display_content = Some(display.clone());
    message.atoms = atoms.iter().map(ComposerInlineAtom::message_atom).collect();

    // The edit path: from_queued_message keeps the wire atoms and no
    // composer atoms, so the restore reseats chips from the display.
    let submission = ComposerSubmission::from_queued_message(message);
    assert!(submission.atoms.is_empty());
    let (content, seated) = atom_marker_content(
        submission.display_content.as_deref().unwrap(),
        &submission.message_atoms,
    );
    assert_eq!(content, format!("ship {M} first"));
    assert_eq!(seated.len(), 1);
    assert!(matches!(
        seated[0].kind,
        ComposerAtomKind::SessionRef { .. }
    ));
    // A re-park of the untouched draft regenerates the same provider text
    // and chip presentation.
    assert_eq!(
        splice_inline_atoms(&content, &seated),
        "ship [session \"Big refactor\" (task_id: 00000000-0000-0000-0000-000000000000)] first"
    );
    assert_eq!(atom_display_content(&content, &seated), display);
}

#[test]
fn session_mentions_offer_only_the_composers_project() {
    let project = Uuid::new_v4();
    let mut same = started_session(Uuid::new_v4());
    same.project_id = project;
    let mut foreign = started_session(Uuid::new_v4());
    foreign.project_id = Uuid::new_v4();
    // In-project rows still have to earn their place: archived, side
    // chats, and drafts that never began stay out.
    let mut archived = started_session(Uuid::new_v4());
    archived.project_id = project;
    archived.archived_at = Some(1);
    let mut side_chat = started_session(Uuid::new_v4());
    side_chat.project_id = project;
    side_chat.side_chat_of = Some(Uuid::new_v4());
    let unstarted = AgentSession::new(project, ProviderKind::Codex);

    assert!(session_mention_candidate(&same, Some(project), false));
    assert!(!session_mention_candidate(&foreign, Some(project), false));
    assert!(!session_mention_candidate(&archived, Some(project), false));
    assert!(!session_mention_candidate(&side_chat, Some(project), false));
    assert!(!session_mention_candidate(&unstarted, Some(project), false));
    // Employees stay out even when started, unarchived, and in scope.
    assert!(!session_mention_candidate(&same, Some(project), true));
    assert!(!session_mention_candidate(&same, None, true));
    // A composer with no draft slot has no project to scope to.
    assert!(session_mention_candidate(&foreign, None, false));
}

#[test]
fn transcript_mentions_prioritize_indexed_files_and_directories() {
    let root = std::path::Path::new("/workspace");
    let messages = vec![Message::new(
        MessageRole::Assistant,
        "See [file](/workspace/src/zebra.rs) and `src/nested/`. Also `src/zebra.rs:12` and ./src/plain.rs. [foreign](/elsewhere/outside.rs)",
    )];
    let mentioned = super::file_finder::transcript_mention_paths(&messages, &[], root, true)
        .into_iter()
        .collect::<HashSet<_>>();
    assert!(mentioned.contains("src/zebra.rs"));
    assert!(mentioned.contains("src/nested"));
    assert!(mentioned.contains("src/plain.rs"));
    assert!(!mentioned.contains("outside.rs"));
    let files = ["src/alpha.rs", "src/nested/", "src/zebra.rs"].map(|path| {
        crate::composer_complete::FileEntry {
            path: path.into(),
            is_dir: path.ends_with('/'),
        }
    });
    let mut matcher = crate::composer_complete::matcher();
    let rows = rank_file_mentions(&files, &mentioned, &HashMap::new(), "", &mut matcher);
    assert_eq!(
        rows.iter()
            .map(|row| row.item.path.as_str())
            .collect::<Vec<_>>(),
        vec!["src/nested/", "src/zebra.rs", "src/alpha.rs"]
    );
    assert_eq!(
        rank_file_mentions(&files, &mentioned, &HashMap::new(), "zebra", &mut matcher).len(),
        1
    );
    assert!(
        rank_file_mentions(&files, &mentioned, &HashMap::new(), "missing", &mut matcher).is_empty()
    );
}

#[test]
fn mention_frequency_precedes_kind_and_transcript_priority_before_caps() {
    use super::autocomplete::{AutocompleteRow, rank_mentions_by_usage};
    use crate::composer_complete::{FILTER_CAP, FileEntry, Scored};
    let files = (0..=FILTER_CAP)
        .map(|index| FileEntry {
            path: format!("file-{index}"),
            is_dir: false,
        })
        .collect::<Vec<_>>();
    let favorite = files.last().unwrap().path.clone();
    let uses = HashMap::from([
        (format!("file:{favorite}"), 2),
        ("ref:Project:/favorite".into(), 3),
    ]);
    let projects = (0..10)
        .map(|index| ComposerRef {
            kind: AtomRefKind::Project,
            name: format!("project-{index}").into(),
            target: if index == 9 {
                "/favorite".into()
            } else {
                format!("/{index}").into()
            },
            detail: "".into(),
        })
        .collect::<Vec<_>>();
    let (project_rows, _) = rank_reference_mentions(
        &projects,
        &[],
        &[],
        &uses,
        "project",
        &mut crate::composer_complete::matcher(),
    );
    assert_eq!(project_rows.len(), 8);
    assert_eq!(project_rows[0].item.target, "/favorite");
    let mentioned = HashSet::from([files[0].path.clone()]);
    let mut matcher = crate::composer_complete::matcher();
    for query in ["", "file"] {
        let files = rank_file_mentions(&files, &mentioned, &uses, query, &mut matcher);
        assert_eq!(files.len(), FILTER_CAP);
        assert_eq!(files[0].item.path, favorite);
        let mut rows = files
            .into_iter()
            .map(AutocompleteRow::File)
            .collect::<Vec<_>>();
        rows.push(AutocompleteRow::Ref(Scored {
            item: ComposerRef {
                kind: AtomRefKind::Project,
                name: "favorite".into(),
                target: "/favorite".into(),
                detail: "".into(),
            },
            positions: Vec::new(),
        }));
        rank_mentions_by_usage(&mut rows, &uses);
        assert!(matches!(&rows[0], AutocompleteRow::Ref(_)));
        assert!(matches!(&rows[1], AutocompleteRow::File(file) if file.item.path == favorite));
        assert!(matches!(&rows[2], AutocompleteRow::File(file) if file.item.path == "file-0"));
    }
}

#[test]
fn reference_mentions_keep_kind_precedence_and_separate_caps() {
    let reference = |kind, name: &str| ComposerRef {
        kind,
        name: name.to_owned().into(),
        target: name.to_owned().into(),
        detail: "".into(),
    };
    let projects = (0..10)
        .map(|index| reference(AtomRefKind::Project, &format!("project {index}")))
        .collect::<Vec<_>>();
    let kinds = [
        AtomRefKind::Persona,
        AtomRefKind::Deliverable,
        AtomRefKind::MemoryBucket,
        AtomRefKind::Automation,
    ];
    let references = kinds
        .iter()
        .rev()
        .map(|&kind| reference(kind, "match"))
        .collect::<Vec<_>>();
    let (projects, refs) = rank_reference_mentions(
        &projects,
        &references,
        &[],
        &HashMap::new(),
        "",
        &mut crate::composer_complete::matcher(),
    );
    assert_eq!(projects.len(), 8);
    assert_eq!(
        refs.iter().map(|row| row.item.kind).collect::<Vec<_>>(),
        kinds
    );
}

#[test]
fn project_mentions_rank_before_other_references_and_memory_files_are_excluded() {
    let project = ComposerRef {
        kind: AtomRefKind::Project,
        name: "matching project".into(),
        target: "/projects/matching".into(),
        detail: "".into(),
    };
    let persona = ComposerRef {
        kind: AtomRefKind::Persona,
        name: "matching persona".into(),
        target: Uuid::new_v4().to_string().into(),
        detail: "".into(),
    };
    let (projects, references) = rank_reference_mentions(
        &[project],
        &[persona],
        &[],
        &HashMap::new(),
        "matching",
        &mut nucleo_matcher::Matcher::new(nucleo_matcher::Config::DEFAULT),
    );

    assert_eq!(projects[0].item.kind, AtomRefKind::Project);
    assert_eq!(references[0].item.kind, AtomRefKind::Persona);
    assert!(is_boss_reference_candidate(AtomRefKind::MemoryBucket));
    assert!(!is_boss_reference_candidate(AtomRefKind::MemoryFile));
}

#[test]
fn recent_project_references_break_equal_matches_but_not_stronger_matches() {
    let project = |name: &str, target: &str| ComposerRef {
        kind: AtomRefKind::Project,
        name: name.into(),
        target: target.into(),
        detail: "".into(),
    };
    let projects = [
        project("Polly", "/projects/a-polly"),
        project("POLLY", "/projects/z-polly"),
        project("xPolly", "/projects/x-polly"),
    ];
    let recent = vec!["/projects/z-polly".to_owned()];

    let (equal_matches, _) = rank_reference_mentions(
        &projects,
        &[],
        &recent,
        &HashMap::new(),
        "polly",
        &mut nucleo_matcher::Matcher::new(nucleo_matcher::Config::DEFAULT),
    );
    assert_eq!(equal_matches[0].item.target, "/projects/z-polly");

    let recent = vec!["/projects/x-polly".to_owned()];

    let (strong_match, _) = rank_reference_mentions(
        &projects,
        &[],
        &recent,
        &HashMap::new(),
        "polly",
        &mut nucleo_matcher::Matcher::new(nucleo_matcher::Config::DEFAULT),
    );
    assert_eq!(strong_match[0].item.target, "/projects/a-polly");
}

#[test]
fn project_reference_target_reads_only_the_project_path_token() {
    assert_eq!(
        project_reference_target("[project \"Polly\" (path: /projects/polly)]"),
        Some("/projects/polly")
    );
    assert_eq!(project_reference_target("project /projects/polly"), None);
    assert_eq!(
        project_reference_target("[persona \"Polly\" (persona_id: abc)]"),
        None
    );
}

#[test]
fn recent_project_targets_follow_user_reference_atoms_only() {
    use waku_protocol::model::{Message, MessageAtom, MessageRole};

    let mut older = Message::new(MessageRole::User, "older project");
    older.atoms.push(MessageAtom {
        label: "Polly".into(),
        payload: "[project \"Polly\" (path: /projects/polly)]".into(),
        session_id: None,
    });
    let mut newer = Message::new(MessageRole::User, "newer project");
    newer.atoms.push(MessageAtom {
        label: "Atlas".into(),
        payload: "[project \"Atlas\" (path: /projects/atlas)]".into(),
        session_id: None,
    });
    let mut assistant = Message::new(MessageRole::Assistant, "mentioned in a reply");
    assistant.atoms.push(MessageAtom {
        label: "Other".into(),
        payload: "[project \"Other\" (path: /projects/other)]".into(),
        session_id: None,
    });
    let mut repeated = Message::new(MessageRole::User, "again");
    repeated.atoms.push(MessageAtom {
        label: "Polly".into(),
        payload: "[project \"Polly\" (path: /projects/polly)]".into(),
        session_id: None,
    });

    assert_eq!(
        recent_project_targets_in_messages(&[older, newer, assistant, repeated]),
        ["/projects/polly", "/projects/atlas"]
    );
}

#[test]
fn marker_remap_keeps_the_seat_an_atom_just_seated() {
    use crate::input::INLINE_ATOM_MARKER as M;
    // The splice an atom's own marker insertion produces has an empty
    // removed range, and the atom already holds the marker's post-splice
    // offset — the seat is inside the inserted range, so it must not be
    // mistaken for a suffix atom and left without a position.
    let seats = remap_marker_seats(&[0], &[0], &(0..0), M.len_utf8());
    assert_eq!(seats, [Some(0)]);

    // Same story mid-field: the splice may carry a surrounding space too.
    let seats = remap_marker_seats(&[10], &[10], &(9..9), M.len_utf8() + 1);
    assert_eq!(seats, [Some(10)]);

    // A marker over a selection seats the atom the same way.
    let seats = remap_marker_seats(&[4], &[4], &(4..9), M.len_utf8());
    assert_eq!(seats, [Some(4)]);

    // A second atom joins the first without dropping either.
    let seats = remap_marker_seats(&[0, 8], &[0, 8], &(8..8), M.len_utf8());
    assert_eq!(seats, [Some(0), Some(8)]);
}

#[test]
fn marker_remap_shifts_and_drops_around_edits() {
    use crate::input::INLINE_ATOM_MARKER as M;
    // Typing before a marker re-seats the atom on the moved glyph.
    let seats = remap_marker_seats(&[8], &[10], &(2..2), 2);
    assert_eq!(seats, [Some(10)]);

    // Deleting a marker's range drops its atom; a survivor keeps its seat.
    let seats = remap_marker_seats(&[0, 8], &[0], &(8..11), 0);
    assert_eq!(seats, [Some(0), None]);

    // An undo step whose inserted text brings a marker back rebinds an atom
    // whose marker the removed range held.
    let seats = remap_marker_seats(&[5], &[5], &(4..6), 5);
    assert_eq!(seats, [Some(5)]);

    // A splice that leaves a stray marker — one no atom owns — still keeps
    // the trailing atoms aligned to their own markers.
    let seats = remap_marker_seats(&[12], &[4, 12], &(4..4), M.len_utf8());
    assert_eq!(seats, [Some(12)]);
}

#[test]
fn branch_picker_pins_selection_and_filters_by_name() {
    const NOW: u64 = 1_800_000_000;
    let branches = vec![
        BranchEntry {
            name: "topic/zebra".into(),
            checked_out_elsewhere: false,
            last_commit_at: Some(NOW - 90 * 86_400),
        },
        BranchEntry {
            name: "main".into(),
            checked_out_elsewhere: false,
            last_commit_at: Some(NOW - 30 * 86_400),
        },
        BranchEntry {
            name: "topic/apple".into(),
            checked_out_elsewhere: true,
            last_commit_at: Some(NOW - 86_400),
        },
    ];
    assert_eq!(
        visible_branch_entries(&branches, "main", "", NOW)
            .iter()
            .map(|branch| branch.name.as_str())
            .collect::<Vec<_>>(),
        vec!["main", "topic/apple", "topic/zebra"]
    );
    assert_eq!(
        visible_branch_entries(&branches, "main", "TOPIC APPLE", NOW)
            .iter()
            .map(|branch| branch.name.as_str())
            .collect::<Vec<_>>(),
        vec!["topic/apple"]
    );
}

#[test]
fn branch_picker_prefers_exact_matches() {
    const NOW: u64 = 1_800_000_000;
    let branches = vec![
        BranchEntry {
            name: "mainline".into(),
            checked_out_elsewhere: false,
            last_commit_at: Some(NOW - 86_400),
        },
        BranchEntry {
            name: "topic/main".into(),
            checked_out_elsewhere: false,
            last_commit_at: Some(NOW - 86_400),
        },
        BranchEntry {
            name: "main".into(),
            checked_out_elsewhere: false,
            last_commit_at: Some(NOW - 86_400),
        },
    ];
    // The exact match leads even when another branch is selected, and the
    // query's case does not matter.
    assert_eq!(
        visible_branch_entries(&branches, "topic/main", "MAIN", NOW)
            .iter()
            .map(|branch| branch.name.as_str())
            .collect::<Vec<_>>(),
        vec!["main", "topic/main", "mainline"]
    );
    // A partial query keeps the selection pinned; equally close matches fall
    // back to name order when their commits are equally fresh.
    assert_eq!(
        visible_branch_entries(&branches, "topic/main", "mai", NOW)
            .iter()
            .map(|branch| branch.name.as_str())
            .collect::<Vec<_>>(),
        vec!["topic/main", "main", "mainline"]
    );
}

#[test]
fn branch_picker_blends_match_fit_with_recency() {
    const NOW: u64 = 1_800_000_000;
    const DAY: u64 = 86_400;
    let branches = vec![
        BranchEntry {
            name: "topic/fix".into(),
            checked_out_elsewhere: false,
            last_commit_at: Some(NOW - DAY),
        },
        BranchEntry {
            name: "fix-old".into(),
            checked_out_elsewhere: false,
            last_commit_at: Some(NOW - 2 * 365 * DAY),
        },
        BranchEntry {
            name: "x-fix".into(),
            checked_out_elsewhere: false,
            last_commit_at: Some(NOW - DAY),
        },
    ];
    // A fresh branch outranks a stale one with a marginally better fit, while
    // a large fit gap still beats recency: "fix-old" starts with the query but
    // is two years old, "x-fix" is one day old, and "topic/fix" is fresh but
    // the worst fit of the three.
    assert_eq!(
        visible_branch_entries(&branches, "", "fix", NOW)
            .iter()
            .map(|branch| branch.name.as_str())
            .collect::<Vec<_>>(),
        vec!["x-fix", "fix-old", "topic/fix"]
    );
    // Without a query the ranking reduces to last-committed order.
    assert_eq!(
        visible_branch_entries(&branches, "", "", NOW)
            .iter()
            .map(|branch| branch.name.as_str())
            .collect::<Vec<_>>(),
        vec!["topic/fix", "x-fix", "fix-old"]
    );
}

#[test]
fn driver_errors_are_bounded_before_rendering() {
    let error = (0..20)
        .map(|line| format!("provider diagnostic line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let compact = compact_driver_error(&error);

    assert_eq!(compact.lines().count(), 7);
    assert!(compact.ends_with('…'));
    assert!(!compact.contains("provider diagnostic line 6"));

    let long = compact_driver_error(&"x".repeat(2_000));
    assert_eq!(long.chars().count(), 800);
    assert!(long.ends_with('…'));
}

#[test]
fn session_navigation_tracks_back_forward_and_new_branches() {
    let first = NavigationLocation::Task(Uuid::new_v4());
    let second = NavigationLocation::Task(Uuid::new_v4());
    let third = NavigationLocation::Task(Uuid::new_v4());
    let branch = NavigationLocation::Terminal(Uuid::new_v4());
    let mut navigation = SessionNavigation::default();

    navigation.visit(Some(first), second);
    navigation.visit(Some(second), third);
    assert_eq!(navigation.go_back(third), Some(second));
    assert_eq!(navigation.go_back(second), Some(first));
    assert_eq!(navigation.go_forward(first), Some(second));

    navigation.visit(Some(second), branch);
    assert_eq!(navigation.go_forward(branch), None);
    assert_eq!(navigation.go_back(branch), Some(second));
}

#[test]
fn session_navigation_interleaves_tasks_and_the_projects_page() {
    let task = NavigationLocation::Task(Uuid::new_v4());
    let project_a = NavigationLocation::ProjectsPage(Uuid::new_v4());
    let project_b = NavigationLocation::ProjectsPage(Uuid::new_v4());
    let mut navigation = SessionNavigation::default();

    // Task -> Projects A -> Projects B: back walks the page's own project
    // hops first, then the task the page was opened on.
    navigation.visit(Some(task), project_a);
    navigation.visit(Some(project_a), project_b);
    assert_eq!(navigation.go_back(project_b), Some(project_a));
    assert_eq!(navigation.go_back(project_a), Some(task));
    assert_eq!(navigation.go_forward(task), Some(project_a));
    assert_eq!(navigation.back_target(), Some(task));
}

#[test]
fn session_navigation_prunes_deleted_tasks() {
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let third = Uuid::new_v4();
    let terminal = Uuid::new_v4();
    let mut navigation = SessionNavigation::default();

    navigation.visit(
        Some(NavigationLocation::Task(first)),
        NavigationLocation::Terminal(terminal),
    );
    navigation.visit(
        Some(NavigationLocation::Terminal(terminal)),
        NavigationLocation::Task(second),
    );
    navigation.visit(
        Some(NavigationLocation::Task(second)),
        NavigationLocation::Task(third),
    );
    assert_eq!(
        navigation.go_back(NavigationLocation::Task(third)),
        Some(NavigationLocation::Task(second))
    );

    navigation.remove(first);
    navigation.remove(third);
    navigation.remove_terminal(terminal);
    assert_eq!(navigation.go_back(NavigationLocation::Task(second)), None);
    assert_eq!(
        navigation.go_forward(NavigationLocation::Task(second)),
        None
    );
}

#[test]
fn session_navigation_never_targets_the_current_location() {
    let task = NavigationLocation::Task(Uuid::new_v4());
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let mut navigation = SessionNavigation::default();

    // Task -> T1 -> T2, then T2 closes while viewed: the app lands on
    // T1, so it can no longer sit in the stacks — Back reaches the task.
    navigation.visit(Some(task), NavigationLocation::Terminal(first));
    navigation.visit(
        Some(NavigationLocation::Terminal(first)),
        NavigationLocation::Terminal(second),
    );
    navigation.remove_terminal(second);
    navigation.visit(None, NavigationLocation::Terminal(first));
    assert_eq!(
        navigation.go_back(NavigationLocation::Terminal(first)),
        Some(task)
    );

    // The forward stack gets the same treatment: T1 -> T2 -> Back ->
    // close T1 lands on T2, and Forward has nowhere to point but the
    // terminal already on screen.
    let mut navigation = SessionNavigation::default();
    navigation.visit(Some(task), NavigationLocation::Terminal(first));
    navigation.visit(
        Some(NavigationLocation::Terminal(first)),
        NavigationLocation::Terminal(second),
    );
    assert_eq!(
        navigation.go_back(NavigationLocation::Terminal(second)),
        Some(NavigationLocation::Terminal(first))
    );
    navigation.remove_terminal(first);
    navigation.visit(None, NavigationLocation::Terminal(second));
    assert_eq!(
        navigation.go_forward(NavigationLocation::Terminal(second)),
        None
    );
    assert_eq!(
        navigation.go_back(NavigationLocation::Terminal(second)),
        Some(task)
    );
}

fn settings_entry(page: super::SettingsPage, y: f32) -> SettingsHistoryEntry {
    SettingsHistoryEntry {
        page,
        offset: gpui::point(gpui::px(0.0), gpui::px(y)),
    }
}

#[test]
fn settings_navigation_tracks_pane_back_forward() {
    use super::SettingsPage::*;
    let mut navigation = SettingsNavigation::default();

    // General -> Appearance -> Git: back walks the hops in reverse,
    // carrying the scroll offset each pane was abandoned at; forward then
    // replays them.
    navigation.visit(Some(settings_entry(General, 0.0)), Appearance);
    navigation.visit(Some(settings_entry(Appearance, 120.0)), Git);
    assert_eq!(
        navigation.go_back(settings_entry(Git, 40.0)),
        Some(settings_entry(Appearance, 120.0))
    );
    assert_eq!(
        navigation.go_back(settings_entry(Appearance, 8.0)),
        Some(settings_entry(General, 0.0))
    );
    assert_eq!(navigation.back_target(), None);
    assert_eq!(
        navigation.go_forward(settings_entry(General, 0.0)),
        Some(settings_entry(Appearance, 8.0))
    );
}

#[test]
fn settings_navigation_folds_revisits_and_drops_gated_pages() {
    use super::SettingsPage::*;
    let mut navigation = SettingsNavigation::default();

    // General -> Appearance -> Git -> Appearance: the earlier Appearance
    // entry folds away, so back reaches Git then General without repeating
    // a pane.
    navigation.visit(Some(settings_entry(General, 0.0)), Appearance);
    navigation.visit(Some(settings_entry(Appearance, 0.0)), Git);
    navigation.visit(Some(settings_entry(Git, 0.0)), Appearance);
    assert_eq!(
        navigation.go_back(settings_entry(Appearance, 0.0)),
        Some(settings_entry(Git, 0.0))
    );
    assert_eq!(
        navigation.go_back(settings_entry(Git, 0.0)),
        Some(settings_entry(General, 0.0))
    );

    // A fresh visit clears forward; a gate closing drops the page from
    // both stacks.
    navigation.visit(Some(settings_entry(General, 0.0)), Appearance);
    navigation.visit(Some(settings_entry(Appearance, 0.0)), Friends);
    assert_eq!(
        navigation.go_back(settings_entry(Friends, 0.0)),
        Some(settings_entry(Appearance, 0.0))
    );
    navigation.remove(Friends);
    assert_eq!(navigation.go_forward(settings_entry(Appearance, 0.0)), None);
}

#[test]
fn settings_leave_parks_the_departed_pane_for_reentry() {
    use super::SettingsPage::*;
    let mut navigation = SettingsNavigation::default();

    // General -> Appearance, then back walks past General and out of
    // settings: the departing pane parks on `forward` atop the remaining
    // pane hops, so re-entering lands on it and they still replay.
    navigation.visit(Some(settings_entry(General, 0.0)), Appearance);
    assert_eq!(
        navigation.go_back(settings_entry(Appearance, 30.0)),
        Some(settings_entry(General, 0.0))
    );
    navigation.leave(settings_entry(General, 12.0));
    assert_eq!(
        navigation.forward.pop(),
        Some(settings_entry(General, 12.0))
    );
    assert_eq!(
        navigation.go_forward(settings_entry(General, 12.0)),
        Some(settings_entry(Appearance, 30.0))
    );
}

/// A session skeleton, as the session list holds them: stored rows report
/// started without their transcript detail loaded.
fn started_session(id: Uuid) -> AgentSession {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.id = id;
    session.detail_loaded = false;
    session
}

/// Pinned rows sort by activity recency, so the timestamp is the sidebar
/// order — `timestamp` bigger means higher in the pinned group.
fn pinned_session(id: Uuid, timestamp: u64) -> AgentSession {
    let mut session = started_session(id);
    session.pinned_at = Some(1);
    session.last_reply_at = Some(timestamp);
    session
}

#[test]
fn next_unread_completion_returns_the_topmost_unread_row() {
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let third = Uuid::new_v4();
    let sessions = vec![
        started_session(first),
        started_session(second),
        started_session(third),
    ];
    let rows = vec![
        SidebarRow::Search,
        SidebarRow::Session(first),
        SidebarRow::Session(second),
        SidebarRow::GroupSpacer,
        SidebarRow::Session(third),
    ];
    let unseen = HashMap::from([(first, 100), (third, 300)]);

    // Sidebar order is the importance order: the topmost unread row wins
    // regardless of where the current session sits, and non-session rows
    // never matter.
    for selected in [None, Some(second), Some(third)] {
        assert_eq!(
            next_unread_completion(
                &sessions,
                &unseen,
                &HashMap::new(),
                &rows,
                selected,
                None,
                &HashSet::new(),
                None,
                None,
            ),
            Some(UnreadTarget::Session(first))
        );
    }
    // The selected session never targets itself, even while unread.
    assert_eq!(
        next_unread_completion(
            &sessions,
            &unseen,
            &HashMap::new(),
            &rows,
            Some(first),
            None,
            &HashSet::new(),
            None,
            None,
        ),
        Some(UnreadTarget::Session(third))
    );
    // A pending activation is treated as on-screen too.
    assert_eq!(
        next_unread_completion(
            &sessions,
            &unseen,
            &HashMap::new(),
            &rows,
            Some(third),
            Some(first),
            &HashSet::new(),
            None,
            None
        ),
        None
    );
    // No candidates: the caller falls to the idle rotation.
    assert_eq!(
        next_unread_completion(
            &sessions,
            &HashMap::new(),
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None
        ),
        None
    );
}

#[test]
fn next_unread_completion_lets_pinned_rows_lead_by_position() {
    let pinned_top = Uuid::new_v4();
    let pinned_bottom = Uuid::new_v4();
    let current = Uuid::new_v4();
    let below = Uuid::new_v4();
    // Pinned order is activity recency: pinned_top over pinned_bottom.
    let sessions = vec![
        pinned_session(pinned_top, 300),
        pinned_session(pinned_bottom, 200),
        started_session(current),
        started_session(below),
    ];
    let rows = vec![
        SidebarRow::Session(pinned_top),
        SidebarRow::Session(pinned_bottom),
        SidebarRow::Session(current),
        SidebarRow::Session(below),
    ];

    // Pinned rows sit at the top of the sidebar, so an unread one leads
    // without any special-casing — even over an unread row at the anchor.
    let unseen = HashMap::from([(pinned_bottom, 100), (below, 400)]);
    for selected in [None, Some(current), Some(below)] {
        assert_eq!(
            next_unread_completion(
                &sessions,
                &unseen,
                &HashMap::new(),
                &rows,
                selected,
                None,
                &HashSet::new(),
                None,
                None,
            ),
            Some(UnreadTarget::Session(pinned_bottom))
        );
    }
    // Two unread pinned tasks take their sidebar order.
    let both_pinned = HashMap::from([(pinned_top, 50), (pinned_bottom, 500)]);
    assert_eq!(
        next_unread_completion(
            &sessions,
            &both_pinned,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None
        ),
        Some(UnreadTarget::Session(pinned_top))
    );
    // A blocked pinned task counts as unread too.
    let mut sessions = sessions;
    sessions[0].status = SessionStatus::Waiting;
    assert_eq!(
        next_unread_completion(
            &sessions,
            &HashMap::new(),
            &HashMap::new(),
            &rows,
            Some(current),
            None,
            &HashSet::new(),
            None,
            None
        ),
        Some(UnreadTarget::Session(pinned_top))
    );
}

#[test]
fn next_unread_completion_skips_ineligible_sessions() {
    let queued_id = Uuid::new_v4();
    let archived_id = Uuid::new_v4();
    let unstarted_id = Uuid::new_v4();
    let settled_id = Uuid::new_v4();
    let mut queued = started_session(queued_id);
    queued.queued_messages.push(QueuedMessage::new("follow up"));
    let mut archived = started_session(archived_id);
    archived.archived_at = Some(1);
    // AgentSession::new is an unstarted draft: no row, no candidacy.
    let unstarted = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let settled = started_session(settled_id);
    let sessions = vec![queued, archived, unstarted, settled];
    let rows = vec![
        SidebarRow::Session(queued_id),
        SidebarRow::Session(settled_id),
    ];
    let unseen = HashMap::from([
        (queued_id, 400),
        (archived_id, 300),
        (unstarted_id, 200),
        (settled_id, 100),
    ]);
    assert_eq!(
        next_unread_completion(
            &sessions,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None
        ),
        Some(UnreadTarget::Session(settled_id))
    );

    // A blocked session with queued prompts is skipped the same way, and
    // when every candidate is ineligible there is no target.
    let mut blocked = started_session(Uuid::new_v4());
    blocked.status = SessionStatus::Waiting;
    blocked
        .queued_messages
        .push(QueuedMessage::new("and then this"));
    let blocked_id = blocked.id;
    let mut queued = started_session(queued_id);
    queued.queued_messages.push(QueuedMessage::new("follow up"));
    let sessions = vec![blocked, queued];
    let rows = vec![
        SidebarRow::Session(blocked_id),
        SidebarRow::Session(queued_id),
    ];
    let queued_only = HashMap::from([(queued_id, 300), (blocked_id, 400)]);
    assert_eq!(
        next_unread_completion(
            &sessions,
            &queued_only,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None
        ),
        None
    );
}

#[test]
fn next_unread_completion_skips_chain_seen_sessions() {
    let seen = Uuid::new_v4();
    let unread = Uuid::new_v4();
    let idle = Uuid::new_v4();
    let sessions = vec![
        started_session(seen),
        started_session(unread),
        started_session(idle),
    ];
    let rows = vec![
        SidebarRow::Session(seen),
        SidebarRow::Session(unread),
        SidebarRow::Session(idle),
    ];
    let unseen = HashMap::from([(seen, 100), (unread, 200)]);
    let sweep = HashSet::from([seen]);

    // The ⌘⇧D chain and the departure fallback pass a seen row over for the
    // next genuinely unread one, even though it sits higher in the sidebar.
    assert_eq!(
        next_unread_completion(
            &sessions,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            Some(&sweep),
            None
        ),
        Some(UnreadTarget::Session(unread))
    );
    // With every unread row seen there is no unread target, so the caller
    // falls to the idle rotation.
    let only_seen = HashMap::from([(seen, 100)]);
    assert_eq!(
        next_unread_completion(
            &sessions,
            &only_seen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            Some(&sweep),
            None
        ),
        None
    );
    // ⌘D proper keeps seen rows as candidates.
    assert_eq!(
        next_unread_completion(
            &sessions,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None
        ),
        Some(UnreadTarget::Session(seen))
    );
}

/// A Boss document carrying just what the unread-target scan reads: the
/// chat's session id and the published deliverables.
fn boss_state(
    session_id: Option<Uuid>,
    deliverables: Vec<waku_client::boss::BossDeliverable>,
) -> waku_client::boss::BossState {
    waku_client::boss::BossState {
        chat_prompts: Vec::new(),
        chat_timeline: Default::default(),
        chat_submissions: Vec::new(),
        chat_requests: Vec::new(),
        chat_events: Vec::new(),
        chat_appearances: Vec::new(),
        chat_read_position: None,
        counsel: Default::default(),
        employee_prompt_controls: Default::default(),
        identity: waku_client::boss::BossIdentity {
            id: Uuid::new_v4(),
            name: "Boss".into(),
            avatar_seed: String::new(),
            avatar_style: Default::default(),
        },
        persona_id: Uuid::new_v4(),
        employee_persona_id: None,
        specialist_persona_ids: Default::default(),
        persona_defaults: Default::default(),
        persona_default_notice: None,
        session_id,
        personas: Vec::new(),
        employees: Vec::new(),
        retired_employees: Default::default(),
        deliverables,
        goals_viewed_at: None,
        planning: Vec::new(),
        outcomes: Vec::new(),
        instruction_pins: Vec::new(),
        completion_reports: Vec::new(),
        resource_policy: waku_client::boss::BossResourcePolicy::default(),
        next_sequence: 0,
        next_event_id: 0,
        name_cursor: 0,
        outbox: Vec::new(),
        waves: Vec::new(),
        wave_outbox: Vec::new(),
        chains: Vec::new(),
        revision: 0,
    }
}

fn boss_deliverable(
    id: Uuid,
    updated_at: u64,
    viewed_at: Option<u64>,
) -> waku_client::boss::BossDeliverable {
    waku_client::boss::BossDeliverable {
        id,
        name: "report.md".into(),
        path: "/tmp/report.md".into(),
        source_path: None,
        directory: false,
        created_at: updated_at,
        updated_at,
        pinned_at: None,
        dormant_at: None,
        archived_at: None,
        viewed_at,
        plan_id: None,
    }
}

#[test]
fn next_unread_completion_covers_planning_deliverables_and_scans_boss_last() {
    let key = waku_client::DaemonKey::Local;
    let boss_chat = Uuid::new_v4();
    let plan = Uuid::new_v4();
    let task = Uuid::new_v4();
    let deliverable_id = Uuid::new_v4();
    let sessions = vec![
        started_session(boss_chat),
        started_session(plan),
        started_session(task),
    ];
    let unread_deliverable = HashMap::from([(
        key,
        boss_state(
            Some(boss_chat),
            vec![boss_deliverable(deliverable_id, 100, None)],
        ),
    )]);
    let viewed_deliverable = HashMap::from([(
        key,
        boss_state(
            Some(boss_chat),
            vec![boss_deliverable(deliverable_id, 100, Some(150))],
        ),
    )]);
    // Sidebar order: the boss row first, its planning sessions, the
    // deliverables group, then the task groups.
    let rows = vec![
        SidebarRow::Boss(key),
        SidebarRow::Planning(plan),
        SidebarRow::Deliverable(key, deliverable_id),
        SidebarRow::Session(task),
    ];

    // A planning row is a session row: its unseen stamp makes it the
    // topmost non-Boss candidate.
    let all_unseen = HashMap::from([(boss_chat, 10), (plan, 20), (task, 30)]);
    assert_eq!(
        next_unread_completion(
            &sessions,
            &all_unseen,
            &unread_deliverable,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
        ),
        Some(UnreadTarget::Session(plan))
    );
    // An unviewed deliverable is a candidate in its sidebar position —
    // below the planning row, above the task rows.
    let unseen = HashMap::from([(task, 30)]);
    assert_eq!(
        next_unread_completion(
            &sessions,
            &unseen,
            &unread_deliverable,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
        ),
        Some(UnreadTarget::Deliverable(key, deliverable_id))
    );
    // The boss chat's unseen turns make it a candidate, but it answers
    // last: an unread task — and even an unviewed deliverable — outrank
    // it despite sitting lower in the sidebar.
    let boss_and_task = HashMap::from([(boss_chat, 10), (task, 30)]);
    assert_eq!(
        next_unread_completion(
            &sessions,
            &boss_and_task,
            &viewed_deliverable,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
        ),
        Some(UnreadTarget::Session(task))
    );
    assert_eq!(
        next_unread_completion(
            &sessions,
            &HashMap::from([(boss_chat, 10)]),
            &unread_deliverable,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
        ),
        Some(UnreadTarget::Deliverable(key, deliverable_id))
    );
    // With nothing else unread, the boss chat itself is the target.
    assert_eq!(
        next_unread_completion(
            &sessions,
            &HashMap::from([(boss_chat, 10)]),
            &viewed_deliverable,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
        ),
        Some(UnreadTarget::Session(boss_chat))
    );
    // A boss whose chat session does not exist yet offers no chat target.
    let no_chat = HashMap::from([(key, boss_state(None, Vec::new()))]);
    assert_eq!(
        next_unread_completion(
            &sessions,
            &HashMap::from([(boss_chat, 10)]),
            &no_chat,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
        ),
        None
    );
}

#[test]
fn next_unread_completion_deliverable_candidates_follow_the_viewed_marker() {
    let key = waku_client::DaemonKey::Local;
    let boss_chat = Uuid::new_v4();
    let deliverable_id = Uuid::new_v4();
    let sessions = vec![started_session(boss_chat)];
    let rows = vec![
        SidebarRow::Boss(key),
        SidebarRow::Deliverable(key, deliverable_id),
    ];

    // Viewed, re-published, dormant, and archived states mirror the row's
    // own unread dot and the swept-row rule.
    let mut republished = boss_deliverable(deliverable_id, 200, Some(100));
    let viewed = boss_deliverable(deliverable_id, 200, Some(300));
    let mut dormant = boss_deliverable(deliverable_id, 200, None);
    dormant.dormant_at = Some(1);
    let mut archived = boss_deliverable(deliverable_id, 200, None);
    archived.archived_at = Some(1);
    let states =
        |deliverable| HashMap::from([(key, boss_state(Some(boss_chat), vec![deliverable]))]);

    // Viewed at publish: not a candidate.
    assert_eq!(
        next_unread_completion(
            &sessions,
            &HashMap::new(),
            &states(viewed),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
        ),
        None
    );
    // Re-published after the last view: unread again.
    assert_eq!(
        next_unread_completion(
            &sessions,
            &HashMap::new(),
            &states(republished.clone()),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
        ),
        Some(UnreadTarget::Deliverable(key, deliverable_id))
    );
    // A pinned row keeps candidacy past a sweep, an unpinned one does not —
    // even when the revealed fold has its row in the list.
    republished.pinned_at = Some(1);
    republished.dormant_at = Some(1);
    assert_eq!(
        next_unread_completion(
            &sessions,
            &HashMap::new(),
            &states(republished),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
        ),
        Some(UnreadTarget::Deliverable(key, deliverable_id))
    );
    for deliverable in [dormant, archived] {
        assert_eq!(
            next_unread_completion(
                &sessions,
                &HashMap::new(),
                &states(deliverable),
                &rows,
                None,
                None,
                &HashSet::new(),
                None,
                None,
            ),
            None
        );
    }

    // The chain's seen set is session ids: once the boss chat has been
    // shown, its deliverables leave the candidates too.
    let unseen_chat = HashSet::from([boss_chat]);
    assert_eq!(
        next_unread_completion(
            &sessions,
            &HashMap::new(),
            &states(boss_deliverable(deliverable_id, 200, None)),
            &rows,
            None,
            None,
            &HashSet::new(),
            Some(&unseen_chat),
            None,
        ),
        None
    );
}

#[test]
fn next_attention_target_tiers_boss_rows_last() {
    let starred_project = Uuid::new_v4();
    let plain_project = Uuid::new_v4();
    let projects = vec![
        project(starred_project, true),
        project(plain_project, false),
    ];
    let key = waku_client::DaemonKey::Local;
    let boss_chat = Uuid::new_v4();
    let starred_unseen = Uuid::new_v4();
    let plain_unseen = Uuid::new_v4();
    let deliverable_id = Uuid::new_v4();
    let sessions = vec![
        started_session(boss_chat),
        project_session(plain_unseen, plain_project),
        project_session(starred_unseen, starred_project),
    ];
    let boss_states = HashMap::from([(
        key,
        boss_state(
            Some(boss_chat),
            vec![boss_deliverable(deliverable_id, 100, None)],
        ),
    )]);
    let rows = vec![
        SidebarRow::Boss(key),
        SidebarRow::Deliverable(key, deliverable_id),
        SidebarRow::Session(plain_unseen),
        SidebarRow::Session(starred_unseen),
    ];

    // The starred project's unseen completion leads every boss surface;
    // the boss chat trails even the unstarred tier.
    let unseen = HashMap::from([(boss_chat, 10), (plain_unseen, 20), (starred_unseen, 30)]);
    assert_eq!(
        next_attention_target(
            &sessions,
            &projects,
            &unseen,
            &boss_states,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            false,
            true,
        ),
        Some(UnreadTarget::Session(starred_unseen))
    );
    // Inside the unstarred attention tier, sidebar order rules among the
    // non-Boss rows — the deliverable above the task — and the boss chat
    // still answers last.
    let unseen = HashMap::from([(boss_chat, 10), (plain_unseen, 20)]);
    assert_eq!(
        next_attention_target(
            &sessions,
            &projects,
            &unseen,
            &boss_states,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            false,
            true,
        ),
        Some(UnreadTarget::Deliverable(key, deliverable_id))
    );
    // The reordering preference moves the starred tier, not the boss: a
    // starred seen-but-idle task still cannot drop the boss below it —
    // the boss is never starred, so it stays an unstarred-tier answer.
    let mut starred_idle = project_session(starred_unseen, starred_project);
    starred_idle.status = SessionStatus::Idle;
    let sessions_idle = vec![
        started_session(boss_chat),
        project_session(plain_unseen, plain_project),
        starred_idle,
    ];
    assert_eq!(
        next_attention_target(
            &sessions_idle,
            &projects,
            &HashMap::from([(boss_chat, 10)]),
            &boss_states,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            true,
            true,
        ),
        Some(UnreadTarget::Session(starred_unseen))
    );
    // With no unread at all, boss surfaces never join the idle rotation.
    let all_seen = HashMap::from([(
        key,
        boss_state(
            Some(boss_chat),
            vec![boss_deliverable(deliverable_id, 100, Some(150))],
        ),
    )]);
    assert_eq!(
        next_attention_target(
            &sessions_idle,
            &projects,
            &HashMap::new(),
            &all_seen,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            false,
            true,
        ),
        Some(UnreadTarget::Session(starred_unseen))
    );
}

#[test]
fn next_non_busy_session_walks_down_from_the_start_row_and_wraps() {
    let top = Uuid::new_v4();
    let busy = Uuid::new_v4();
    let middle = Uuid::new_v4();
    let bottom = Uuid::new_v4();
    let mut busy_session = started_session(busy);
    busy_session.status = SessionStatus::Working;
    let sessions = vec![
        started_session(top),
        busy_session,
        started_session(middle),
        started_session(bottom),
    ];
    let rows = vec![
        SidebarRow::Session(top),
        SidebarRow::Session(busy),
        SidebarRow::Session(middle),
        SidebarRow::Session(bottom),
    ];

    // ⌘⇧D's jump: below the marked session's row, busy rows skipped.
    assert_eq!(
        next_non_busy_session(
            &sessions,
            &rows,
            Some(top),
            None,
            1,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(middle)
    );
    // It wraps to the top at the bottom of the list — including rows above
    // the anchor — but never lands on the selected session itself.
    assert_eq!(
        next_non_busy_session(
            &sessions,
            &rows,
            Some(bottom),
            None,
            4,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(top)
    );
    assert_eq!(
        next_non_busy_session(
            &sessions,
            &rows,
            Some(top),
            None,
            4,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(middle)
    );
    // A pending activation counts as on-screen.
    assert_eq!(
        next_non_busy_session(
            &sessions,
            &rows,
            Some(top),
            Some(middle),
            1,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(bottom)
    );
    // The chain's seen set is skipped on the wrap: the jump can never land
    // back on a session it has already shown, including the one it started
    // from.
    let seen = HashSet::from([top, middle]);
    assert_eq!(
        next_non_busy_session(
            &sessions,
            &rows,
            Some(bottom),
            None,
            4,
            &HashSet::new(),
            Some(&seen),
            None,
            None
        ),
        None
    );
    assert_eq!(
        next_non_busy_session(
            &sessions,
            &rows,
            Some(bottom),
            None,
            4,
            &HashSet::new(),
            Some(&HashSet::from([top])),
            None,
            None,
        ),
        Some(middle)
    );
    // Everything busy or claimed: no target, the caller lands on New task.
    let mut all_busy = sessions;
    for session in &mut all_busy {
        session.status = SessionStatus::Working;
    }
    assert_eq!(
        next_non_busy_session(
            &all_busy,
            &rows,
            Some(top),
            None,
            1,
            &HashSet::new(),
            None,
            None,
            None
        ),
        None
    );
}

#[test]
fn next_idle_session_enters_at_the_top_and_walks_down_positionally() {
    let top = Uuid::new_v4();
    let middle = Uuid::new_v4();
    let bottom = Uuid::new_v4();
    let sessions = vec![
        started_session(top),
        started_session(middle),
        started_session(bottom),
    ];
    let rows = vec![
        SidebarRow::Session(top),
        SidebarRow::Session(middle),
        SidebarRow::Session(bottom),
    ];

    // With no current session — the New task page, or just after an archive —
    // the rotation enters at the topmost non-busy row.
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(top)
    );
    // On an idle session the walk continues below it.
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            Some(top),
            None,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(middle)
    );
    // …and wraps to the top at the bottom of the list.
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            Some(bottom),
            None,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(top)
    );
    // …but never onto a row the ⌘⇧D chain has already shown.
    let seen = HashSet::from([top]);
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            Some(bottom),
            None,
            &HashSet::new(),
            Some(&seen),
            None,
            None
        ),
        Some(middle)
    );
    let seen = HashSet::from([top, middle, bottom]);
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            Some(bottom),
            None,
            &HashSet::new(),
            Some(&seen),
            None,
            None
        ),
        None
    );

    // A busy current session is not in the rotation, so the entry point is
    // again the topmost non-busy row rather than whatever sits below it.
    let mut sessions = sessions;
    sessions[0].status = SessionStatus::Working;
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            Some(top),
            None,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(middle)
    );
    // Busy rows are skipped outright: wrapping from the bottom lands past
    // the busy top row on middle.
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            Some(bottom),
            None,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(middle)
    );
    // A pending activation counts as on-screen, and when every other row is
    // busy or claimed there is no target.
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            Some(bottom),
            Some(middle),
            &HashSet::new(),
            None,
            None,
            None
        ),
        None
    );
    sessions[1].status = SessionStatus::Waiting;
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(bottom)
    );
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            Some(bottom),
            None,
            &HashSet::new(),
            None,
            None,
            None
        ),
        None
    );

    // A failed turn still counts as idle — the user should be able to land on
    // it — and pinned rows join the same flat positional rotation.
    let pinned_top = Uuid::new_v4();
    let unpinned = Uuid::new_v4();
    let mut failed = started_session(unpinned);
    failed.status = SessionStatus::Failed;
    let sessions = vec![pinned_session(pinned_top, 300), failed];
    let rows = vec![
        SidebarRow::Session(pinned_top),
        SidebarRow::Session(unpinned),
    ];
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            Some(pinned_top),
            None,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(unpinned)
    );
    assert_eq!(
        next_idle_session(
            &sessions,
            &rows,
            Some(unpinned),
            None,
            &HashSet::new(),
            None,
            None,
            None
        ),
        Some(pinned_top)
    );
}

/// A session skeleton bound to a project, as the session list holds them.
fn project_session(id: Uuid, project_id: Uuid) -> AgentSession {
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    session.id = id;
    session.detail_loaded = false;
    session
}

fn project(project_id: Uuid, starred: bool) -> Project {
    let mut project = Project::from_path(std::path::PathBuf::from("/tmp/waku-test"));
    project.id = project_id;
    project.starred = starred;
    project
}

#[test]
fn next_attention_target_ranks_unread_above_starred_idle() {
    let starred_project = Uuid::new_v4();
    let plain_project = Uuid::new_v4();
    let projects = vec![
        project(starred_project, true),
        project(plain_project, false),
    ];
    let starred_idle = Uuid::new_v4();
    let starred_unseen = Uuid::new_v4();
    let plain_unseen = Uuid::new_v4();
    let sessions = vec![
        project_session(plain_unseen, plain_project),
        project_session(starred_idle, starred_project),
        project_session(starred_unseen, starred_project),
    ];
    // The unstarred unread sits at the top of the sidebar, then the starred
    // project's seen idle task, then its unseen one.
    let rows = vec![
        SidebarRow::Session(plain_unseen),
        SidebarRow::Session(starred_idle),
        SidebarRow::Session(starred_unseen),
    ];
    let unseen = HashMap::from([(plain_unseen, 100), (starred_unseen, 200)]);

    // Starred unseen beats everything.
    assert_eq!(
        next_attention_target(
            &sessions,
            &projects,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            false,
            true,
        ),
        Some(UnreadTarget::Session(starred_unseen))
    );
    // Genuinely new activity outranks the starred project's already-seen
    // idle task — the star leads inside each attention tier, not above it.
    let only_plain_unseen = HashMap::from([(plain_unseen, 100)]);
    assert_eq!(
        next_attention_target(
            &sessions,
            &projects,
            &only_plain_unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            false,
            true,
        ),
        Some(UnreadTarget::Session(plain_unseen))
    );
    // Once the unseen queue is drained the starred project leads the idle
    // rotation.
    assert_eq!(
        next_attention_target(
            &sessions,
            &projects,
            &HashMap::new(),
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            false,
            true,
        ),
        Some(UnreadTarget::Session(starred_idle))
    );
    // With the starred project's sessions gone the unstarred unread leads.
    let starred_rows = vec![SidebarRow::Session(plain_unseen)];
    let only_plain = vec![project_session(plain_unseen, plain_project)];
    assert_eq!(
        next_attention_target(
            &only_plain,
            &projects,
            &unseen,
            &HashMap::new(),
            &starred_rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            false,
            true,
        ),
        Some(UnreadTarget::Session(plain_unseen))
    );
    // Nothing starred: today's unread-then-idle order is unchanged.
    let unstarred = vec![
        project(starred_project, false),
        project(plain_project, false),
    ];
    assert_eq!(
        next_attention_target(
            &sessions,
            &unstarred,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            false,
            true,
        ),
        Some(UnreadTarget::Session(plain_unseen))
    );
}

#[test]
fn next_attention_target_idle_priority_can_follow_sidebar_order() {
    let starred_project = Uuid::new_v4();
    let plain_project = Uuid::new_v4();
    let projects = vec![project(starred_project, true), project(plain_project, false)];
    let plain = Uuid::new_v4();
    let starred = Uuid::new_v4();
    let sessions = vec![
        project_session(plain, plain_project),
        project_session(starred, starred_project),
    ];
    let rows = vec![SidebarRow::Session(plain), SidebarRow::Session(starred)];
    for (prefer_starred, starred_before_unread, unread, expected) in [
        (true, false, None, starred),
        (false, false, None, plain),
        (true, false, Some(plain), plain),
        (false, false, Some(plain), plain),
        (false, false, Some(starred), starred),
        // The separate before-unread opt-in retains its existing behavior.
        (false, true, Some(plain), starred),
    ] {
        let unseen = unread.map(|id| (id, 100)).into_iter().collect();
        assert_eq!(
            next_attention_target(
                &sessions,
                &projects,
                &unseen,
                &HashMap::new(),
                &rows,
                None,
                None,
                &HashSet::new(),
                None,
                None,
                starred_before_unread,
                prefer_starred,
            ),
            Some(UnreadTarget::Session(expected)),
            "prefer_starred={prefer_starred}, starred_before_unread={starred_before_unread}, unread={unread:?}",
        );
    }
    // Disabling priority still honors the sweep's visited set, then wraps
    // past the selected row without removing starred tasks from navigation.
    assert_eq!(
        next_attention_target(
            &sessions,
            &projects,
            &HashMap::new(),
            &HashMap::new(),
            &rows,
            Some(plain),
            None,
            &HashSet::new(),
            None,
            Some(&HashSet::from([plain])),
            false,
            false,
        ),
        Some(UnreadTarget::Session(starred)),
    );
}

#[test]
fn next_attention_target_starred_idle_first_drains_starred_before_unseen() {
    let starred_project = Uuid::new_v4();
    let plain_project = Uuid::new_v4();
    let projects = vec![
        project(starred_project, true),
        project(plain_project, false),
    ];
    let starred_idle = Uuid::new_v4();
    let starred_unseen = Uuid::new_v4();
    let plain_unseen = Uuid::new_v4();
    let mut sessions = vec![
        project_session(plain_unseen, plain_project),
        project_session(starred_idle, starred_project),
        project_session(starred_unseen, starred_project),
    ];
    // The unstarred unread sits at the top of the sidebar, then the starred
    // project's seen idle task, then its unseen one.
    let rows = vec![
        SidebarRow::Session(plain_unseen),
        SidebarRow::Session(starred_idle),
        SidebarRow::Session(starred_unseen),
    ];
    let unseen = HashMap::from([(plain_unseen, 100), (starred_unseen, 200)]);

    // Starred unseen still leads.
    assert_eq!(
        next_attention_target(
            &sessions,
            &projects,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            true,
            true,
        ),
        Some(UnreadTarget::Session(starred_unseen))
    );
    // The reorder the setting turns on: the starred project's seen-but-idle
    // task outranks the unstarred project's unseen completion.
    let only_plain_unseen = HashMap::from([(plain_unseen, 100)]);
    assert_eq!(
        next_attention_target(
            &sessions,
            &projects,
            &only_plain_unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            true,
            true,
        ),
        Some(UnreadTarget::Session(starred_idle))
    );
    // A starred task blocked on its user is attention, not idle — it still
    // leads the starred tier ahead of other projects' unread.
    sessions[1].status = SessionStatus::Waiting;
    assert_eq!(
        next_attention_target(
            &sessions,
            &projects,
            &only_plain_unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            true,
            true,
        ),
        Some(UnreadTarget::Session(starred_idle))
    );
    sessions[1].status = SessionStatus::Idle;
    // Once the starred project's tasks are all gone the unstarred unseen
    // leads, and its idle rotation still trails.
    let only_plain = vec![project_session(plain_unseen, plain_project)];
    let plain_rows = vec![SidebarRow::Session(plain_unseen)];
    assert_eq!(
        next_attention_target(
            &only_plain,
            &projects,
            &unseen,
            &HashMap::new(),
            &plain_rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            true,
            true,
        ),
        Some(UnreadTarget::Session(plain_unseen))
    );
    // Nothing starred: the flag changes nothing — unread still leads idle.
    let unstarred = vec![
        project(starred_project, false),
        project(plain_project, false),
    ];
    assert_eq!(
        next_attention_target(
            &sessions,
            &unstarred,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None,
            true,
            true,
        ),
        Some(UnreadTarget::Session(plain_unseen))
    );
}

#[test]
fn next_attention_target_sweep_skips_shown_idle_but_never_unread() {
    let busy = Uuid::new_v4();
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let mut busy_session = started_session(busy);
    busy_session.status = SessionStatus::Working;
    let mut sessions = vec![
        busy_session,
        started_session(first),
        started_session(second),
    ];
    let rows = vec![
        SidebarRow::Session(busy),
        SidebarRow::Session(first),
        SidebarRow::Session(second),
    ];
    let unseen = HashMap::new();

    // A busy current session enters the rotation at the top, but the ⌘D
    // sweep's seen set carries the walk past the row it just showed —
    // repeated presses visit each non-busy task once.
    let visited = HashSet::from([first]);
    assert_eq!(
        next_attention_target(
            &sessions,
            &[],
            &unseen,
            &HashMap::new(),
            &rows,
            Some(busy),
            None,
            &HashSet::new(),
            None,
            Some(&visited),
            false,
            true,
        ),
        Some(UnreadTarget::Session(second))
    );
    // The whole rotation shown: no target, so the caller restarts the
    // sweep clean and lets the plain rotation answer.
    let visited = HashSet::from([first, second]);
    assert_eq!(
        next_attention_target(
            &sessions,
            &[],
            &unseen,
            &HashMap::new(),
            &rows,
            Some(busy),
            None,
            &HashSet::new(),
            None,
            Some(&visited),
            false,
            true,
        ),
        None
    );
    assert_eq!(
        next_attention_target(
            &sessions,
            &[],
            &unseen,
            &HashMap::new(),
            &rows,
            Some(busy),
            None,
            &HashSet::new(),
            None,
            None,
            false,
            true,
        ),
        Some(UnreadTarget::Session(first))
    );
    // A session the sweep already showed still leads the moment it carries
    // fresh attention — the seen set only filters the idle rotation.
    let unseen = HashMap::from([(first, 100)]);
    assert_eq!(
        next_attention_target(
            &sessions,
            &[],
            &unseen,
            &HashMap::new(),
            &rows,
            Some(busy),
            None,
            &HashSet::new(),
            None,
            Some(&visited),
            false,
            true,
        ),
        Some(UnreadTarget::Session(first))
    );
    // A task blocked on its user likewise outranks the filter — it is still
    // waiting for an answer.
    sessions[1].status = SessionStatus::Waiting;
    assert_eq!(
        next_attention_target(
            &sessions,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &rows,
            Some(busy),
            None,
            &HashSet::new(),
            None,
            Some(&visited),
            false,
            true,
        ),
        Some(UnreadTarget::Session(first))
    );
}

#[test]
fn next_unread_completion_scopes_to_a_starred_tier() {
    let starred_project = Uuid::new_v4();
    let plain_project = Uuid::new_v4();
    let starred_set = HashSet::from([starred_project]);
    let starred_id = Uuid::new_v4();
    let plain_id = Uuid::new_v4();
    let sessions = vec![
        project_session(plain_id, plain_project),
        project_session(starred_id, starred_project),
    ];
    let rows = vec![
        SidebarRow::Session(plain_id),
        SidebarRow::Session(starred_id),
    ];
    let unseen = HashMap::from([(plain_id, 100), (starred_id, 200)]);

    // The starred tier ignores a higher unstarred row; the unstarred tier
    // returns it; no tier keeps the original topmost-unread answer.
    assert_eq!(
        next_unread_completion(
            &sessions,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            Some((&starred_set, true)),
        ),
        Some(UnreadTarget::Session(starred_id))
    );
    assert_eq!(
        next_unread_completion(
            &sessions,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            Some((&starred_set, false)),
        ),
        Some(UnreadTarget::Session(plain_id))
    );
    assert_eq!(
        next_unread_completion(
            &sessions,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &HashSet::new(),
            None,
            None
        ),
        Some(UnreadTarget::Session(plain_id))
    );
}

#[test]
fn dormant_sessions_are_never_keyboard_jump_targets() {
    let shelved = Uuid::new_v4();
    let live = Uuid::new_v4();
    let sessions = vec![started_session(shelved), started_session(live)];
    // A revealed dormant row sits in the list like any other — even
    // topmost, even holding an unread stamp — and is still skipped.
    let rows = vec![SidebarRow::Session(shelved), SidebarRow::Session(live)];
    let dormant = HashSet::from([shelved]);
    let unseen = HashMap::from([(shelved, 300)]);

    assert_eq!(
        next_unread_completion(
            &sessions,
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &dormant,
            None,
            None
        ),
        None
    );
    assert_eq!(
        next_idle_session(&sessions, &rows, None, None, &dormant, None, None, None),
        Some(live)
    );
    assert_eq!(
        next_attention_target(
            &sessions,
            &[],
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &dormant,
            None,
            None,
            false,
            true,
        ),
        Some(UnreadTarget::Session(live))
    );
    // An all-dormant list has no target — the caller lands on New task.
    let all_dormant = HashSet::from([shelved, live]);
    assert_eq!(
        next_attention_target(
            &sessions,
            &[],
            &unseen,
            &HashMap::new(),
            &rows,
            None,
            None,
            &all_dormant,
            None,
            None,
            false,
            true,
        ),
        None
    );
}

#[test]
fn dormant_session_ids_marks_swept_and_stale_sessions() {
    let swept = Uuid::new_v4();
    let live = Uuid::new_v4();
    let mut swept_session = started_session(swept);
    // An explicit sweep stays dormant until a mutation overtakes it.
    swept_session.dormant_at = Some(u64::MAX);
    let sessions = vec![swept_session, started_session(live)];

    // The swept session is dormant even with the auto-dormancy threshold
    // off; the untouched session is not.
    let dormant = dormant_session_ids(&sessions, None);
    assert!(dormant.contains(&swept));
    assert!(!dormant.contains(&live));

    // Staleness follows the configured threshold: a reply older than the
    // window is dormant, a fresh one is not.
    let mut stale = started_session(live);
    stale.last_reply_at = Some(unix_time().saturating_sub(8 * 86_400));
    let dormant = dormant_session_ids(&[stale], Some(7));
    assert!(dormant.contains(&live));
}

#[test]
fn task_notification_tags_route_to_the_corresponding_task() {
    let session_id = Uuid::new_v4();
    let tag = task_notification_tag(session_id);

    assert_eq!(task_notification_target(&tag), Some((session_id, None)));
    let report = Uuid::new_v4();
    let result = super::assignment_result_notification_tag(session_id, report);
    let other = super::assignment_result_notification_tag(session_id, Uuid::new_v4());
    assert_ne!(result, other);
    assert_eq!(task_notification_target(&result), Some((session_id, Some(report))));
    assert_eq!(task_notification_target(&format!("{tag}:result:invalid")), None);
    assert_eq!(task_notification_target("waku-task:not-a-uuid"), None);
    assert_eq!(task_notification_target(&session_id.to_string()), None);
}

#[test]
fn prompt_answers_normalize_to_the_button_index() {
    assert_eq!(prompt_answer_index(0), 0);
    assert_eq!(prompt_answer_index(1), 1);
    // macOS resolves with `NSAlertFirstButtonReturn + index`.
    assert_eq!(prompt_answer_index(1000), 0);
    assert_eq!(prompt_answer_index(1001), 1);
}

#[test]
fn conversation_navigation_rail_visibility_uses_all_three_gates() {
    assert!(should_show_navigation_rail(true, 2, 872.0));
    assert!(!should_show_navigation_rail(false, 2, 872.0));
    assert!(!should_show_navigation_rail(true, 1, 872.0));
    assert!(!should_show_navigation_rail(true, 2, 871.0));
}

#[test]
fn conversation_navigation_rail_height_caps_at_eighty_percent() {
    assert_eq!(navigation_rail_height(10, 600.0), 120.0);
    // Every turn keeps its full 12px scroll position; only the viewport is
    // capped, so the remaining turns are reached by scrolling the rail.
    assert_eq!(navigation_rail_height(100, 600.0), 480.0);
    assert!(navigation_rail_height(100, 600.0) <= 600.0 * 0.80);
    assert_eq!(
        NAVIGATION_RAIL_TURN_HEIGHT - NAVIGATION_RAIL_TICK_HEIGHT,
        10.0
    );
}

#[test]
fn conversation_navigation_rail_fades_point_toward_hidden_turns() {
    assert_eq!(
        navigation_rail_fade_visibility(px(0.0), px(120.0)),
        (false, true)
    );
    assert_eq!(
        navigation_rail_fade_visibility(px(-40.0), px(120.0)),
        (true, true)
    );
    assert_eq!(
        navigation_rail_fade_visibility(px(-120.0), px(120.0)),
        (true, false)
    );
    assert_eq!(
        navigation_rail_fade_visibility(px(0.0), px(0.0)),
        (false, false)
    );
}

#[test]
fn conversation_navigation_tick_scale_follows_hover_falloff() {
    assert_eq!(navigation_rail_scale(0, None), 0.25);
    assert_eq!(navigation_rail_scale(4, Some(4)), 1.0);
    assert_eq!(navigation_rail_scale(3, Some(4)), 0.68);
    assert_eq!(navigation_rail_scale(2, Some(4)), 0.44);
    assert_eq!(navigation_rail_scale(1, Some(4)), 0.25);
}

#[test]
fn conversation_navigation_active_turn_follows_the_scroll_top_and_tail() {
    let turn_rows = [0, 4, 9];
    assert_eq!(active_navigation_turn_index(&turn_rows, 0, false), Some(0));
    assert_eq!(active_navigation_turn_index(&turn_rows, 3, false), Some(0));
    assert_eq!(active_navigation_turn_index(&turn_rows, 4, false), Some(1));
    assert_eq!(active_navigation_turn_index(&turn_rows, 8, false), Some(1));
    assert_eq!(active_navigation_turn_index(&turn_rows, 4, true), Some(2));
    assert_eq!(active_navigation_turn_index(&[], 0, false), None);
}

#[test]
fn conversation_navigation_turn_stepping_walks_boundaries() {
    let turn_rows = [2, 5, 9];
    // Parked exactly on a prompt, previous steps past it.
    assert_eq!(previous_navigation_turn_index(&turn_rows, 5, true), Some(0));
    // Inside a turn, previous lands on that turn's own prompt first —
    // whether the scroll top sits mid-turn or a few pixels into the row
    // that opens it.
    assert_eq!(previous_navigation_turn_index(&turn_rows, 7, true), Some(1));
    assert_eq!(
        previous_navigation_turn_index(&turn_rows, 5, false),
        Some(1)
    );
    // Above the first prompt or on it, previous clamps to the first turn.
    assert_eq!(previous_navigation_turn_index(&turn_rows, 0, true), Some(0));
    assert_eq!(previous_navigation_turn_index(&turn_rows, 2, true), Some(0));
    // From the tail, previous lands on the last prompt.
    assert_eq!(
        previous_navigation_turn_index(&turn_rows, 12, true),
        Some(2)
    );
    assert_eq!(previous_navigation_turn_index(&[], 0, true), None);

    // Next always moves strictly forward, even parked on a boundary.
    assert_eq!(next_navigation_turn_index(&turn_rows, 0), Some(0));
    assert_eq!(next_navigation_turn_index(&turn_rows, 2), Some(1));
    assert_eq!(next_navigation_turn_index(&turn_rows, 7), Some(2));
    // On or past the last prompt there is no next turn; the action
    // re-pins the tail instead.
    assert_eq!(next_navigation_turn_index(&turn_rows, 9), None);
    assert_eq!(next_navigation_turn_index(&turn_rows, 30), None);
    assert_eq!(next_navigation_turn_index(&[], 0), None);
}

#[test]
fn conversation_navigation_preview_uses_each_prompt_and_latest_response() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    session.begin_turn("  First\n\nprompt  ");
    session.push_message(MessageRole::Assistant, "Interim update");
    session.push_message(MessageRole::Assistant, "Final answer");
    session.finish_active_turn(TurnStatus::Completed);
    session.begin_turn("Second prompt");
    let rows = [Message(0), Message(1), Message(2), Message(3)];

    let turns = transcript_navigation_turns(&session, &rows);
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].message_index, 0);
    assert_eq!(turns[0].row_index, Some(0));
    assert_eq!(turns[0].prompt, "First prompt");
    assert_eq!(turns[0].response, "Final answer");
    assert_eq!(turns[1].row_index, Some(3));
    assert!(turns[1].response.is_empty());
    assert_eq!(
        navigation_preview_snippet("one   two\nthree", 20),
        "one two three"
    );
}

#[test]
fn conversation_navigation_preview_does_not_change_during_a_running_turn() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    let session_id = session.id;
    session.begin_turn("Streaming prompt");
    append_text_delta_to_session(
        std::slice::from_mut(&mut session),
        session_id,
        false,
        &DriverEvent::TextDelta("Partial".to_owned()),
    );
    let rows = [Message(0), Message(1)];
    let before = transcript_navigation_turns(&session, &rows);

    append_text_delta_to_session(
        std::slice::from_mut(&mut session),
        session_id,
        true,
        &DriverEvent::TextDelta(" response".to_owned()),
    );
    let during = transcript_navigation_turns(&session, &rows);

    assert_eq!(before, during);
    assert_eq!(during[0].response, "");

    session.finish_active_turn(TurnStatus::Completed);
    let completed = transcript_navigation_turns(&session, &rows);
    assert_eq!(completed[0].response, "Partial response");
}

#[test]
fn panel_widths_preserve_main_content_when_the_window_narrows() {
    let (sidebar, right_panel) = fitted_panel_widths(980.0, true, true, 420.0, 720.0);

    assert_eq!(sidebar, 340.0);
    assert_eq!(right_panel, 280.0);
    assert_eq!(980.0 - sidebar - right_panel, 360.0);
}

#[test]
fn hidden_panels_do_not_consume_layout_width() {
    let (sidebar, right_panel) = fitted_panel_widths(980.0, false, true, 420.0, 720.0);

    assert_eq!(sidebar, 0.0);
    assert_eq!(right_panel, 620.0);
}

#[test]
fn sidebar_slide_holds_the_right_panel_until_the_chat_minimum() {
    // While the sidebar travels the chat column absorbs it: a 1400 window
    // with a 260 sidebar and an 800 panel leaves 340 for the chat, under
    // the 360 minimum — but only once the rendered edge is past 240.
    let (rendered, content) = sidebar_slide_right_panel_widths(1400.0, 100.0, true, 800.0);
    assert_eq!(rendered, 800.0);
    assert_eq!(content, 800.0);

    // Past that the chat pins at its minimum and the panel yields the
    // difference, tracking the edge so the slide's end lands on the
    // settled fit with no snap.
    let (rendered, _) = sidebar_slide_right_panel_widths(1400.0, 240.0, true, 800.0);
    assert_eq!(rendered, 800.0);
    let (rendered, content) = sidebar_slide_right_panel_widths(1400.0, 260.0, true, 800.0);
    assert_eq!(rendered, 780.0);
    assert_eq!(
        rendered,
        fitted_panel_widths(1400.0, true, true, 260.0, 800.0).1
    );
    // The surface stays laid out at the uncrowded fit: the container clips
    // it rather than reflowing every frame.
    assert_eq!(content, 800.0);
}

#[test]
fn sidebar_slide_out_grows_the_panel_back_without_a_snap() {
    // The reverse slide takes the room back as the edge frees it — the
    // same tracking, so hiding the sidebar never pops the panel wider on
    // the last frame.
    let (rendered, content) = sidebar_slide_right_panel_widths(1400.0, 260.0, true, 800.0);
    assert_eq!(rendered, 780.0);
    assert_eq!(content, 800.0);

    let (rendered, _) = sidebar_slide_right_panel_widths(1400.0, 100.0, true, 800.0);
    assert_eq!(rendered, 800.0);
}

#[test]
fn sidebar_slide_past_the_panel_hides_the_slot() {
    // A sidebar wider than the window can host squeezes the slot to
    // nothing rather than the chat under its minimum.
    let (rendered, _) = sidebar_slide_right_panel_widths(700.0, 400.0, true, 800.0);
    assert_eq!(rendered, 0.0);

    // A hidden panel renders and lays out at zero either way.
    let (rendered, content) = sidebar_slide_right_panel_widths(1400.0, 260.0, false, 800.0);
    assert_eq!(rendered, 0.0);
    assert_eq!(content, 0.0);
}

#[test]
fn file_tree_width_preserves_a_usable_editor() {
    assert_eq!(fitted_file_tree_width(460.0, 184.0), 184.0);
    assert_eq!(fitted_file_tree_width(460.0, 400.0), 320.0);
    assert_eq!(fitted_file_tree_width(280.0, 184.0), 140.0);
    assert_eq!(fitted_file_tree_width(280.0, f32::NAN), 140.0);
}

#[test]
fn first_file_editor_opening_reserves_500_pixels() {
    assert_eq!(widened_panel_width_for_file_editor(460.0, 184.0), 684.0);
    assert_eq!(widened_panel_width_for_file_editor(720.0, 184.0), 720.0);
    assert_eq!(widened_panel_width_for_file_editor(460.0, 360.0), 860.0);
}

#[test]
fn first_review_opening_reserves_diff_and_tree_space() {
    assert_eq!(widened_panel_width_for_review(460.0), 820.0);
    assert_eq!(widened_panel_width_for_review(920.0), 920.0);
}

#[test]
fn anchor_end_space_keeps_a_short_new_turn_at_the_viewport_top() {
    assert_eq!(
        transcript_anchor_end_space(gpui::px(700.0), gpui::px(180.0)),
        gpui::px(520.0)
    );
    assert_eq!(
        transcript_anchor_end_space(gpui::px(700.0), gpui::px(900.0)),
        gpui::px(0.0)
    );
}

#[test]
fn scroll_to_bottom_only_appears_while_the_tail_is_below_the_viewport() {
    let viewport_bottom = px(700.0);

    assert_eq!(
        should_show_scroll_to_bottom(
            false,
            false,
            true,
            viewport_bottom,
            None,
            Pixels::ZERO,
            Pixels::ZERO,
            Pixels::ZERO,
        ),
        false
    );
    assert_eq!(
        should_show_scroll_to_bottom(
            true,
            true,
            true,
            viewport_bottom,
            Some(px(900.0)),
            Pixels::ZERO,
            Pixels::ZERO,
            px(900.0),
        ),
        false
    );
    // Disclosure pinning keeps `is_scrolled` true and a splice can leave the
    // tail temporarily unmeasured, but a collapsed transcript that fits the
    // viewport has nowhere to scroll back to.
    assert_eq!(
        should_show_scroll_to_bottom(
            true,
            false,
            false,
            viewport_bottom,
            None,
            Pixels::ZERO,
            Pixels::ZERO,
            Pixels::ZERO,
        ),
        false
    );
    assert_eq!(
        should_show_scroll_to_bottom(
            true,
            false,
            true,
            viewport_bottom,
            Some(px(701.0)),
            Pixels::ZERO,
            px(500.0),
            px(900.0),
        ),
        true
    );
    assert_eq!(
        should_show_scroll_to_bottom(
            true,
            false,
            true,
            viewport_bottom,
            Some(px(500.0)),
            px(200.0),
            px(900.0),
            px(900.0),
        ),
        false
    );
}

#[test]
fn scroll_to_bottom_reads_the_scroll_range_while_the_tail_is_unmeasured() {
    let viewport_bottom = px(700.0);

    // A stream commit remeasures the tail rows, so the frame after each one
    // has no bounds to read. The remeasured row keeps its height as a hint,
    // so a reader resting on the tail still measures no content below.
    assert_eq!(
        should_show_scroll_to_bottom(
            true,
            false,
            true,
            viewport_bottom,
            None,
            Pixels::ZERO,
            px(4000.0),
            px(4000.0),
        ),
        false
    );
    // A session landing parks the reader mid-history with the tail row past
    // the painted range, so its bounds stay missing for good — the measured
    // scroll range still proves content sits below the fold.
    assert_eq!(
        should_show_scroll_to_bottom(
            true,
            false,
            true,
            viewport_bottom,
            None,
            Pixels::ZERO,
            px(2000.0),
            px(4000.0),
        ),
        true
    );
}

#[test]
fn scrolling_back_onto_the_tail_is_told_apart_from_an_unmeasured_tail() {
    let viewport_bottom = px(700.0);

    // Landed on the tail: the reply's last row ends at the viewport bottom,
    // with or without the anchor's reserved end space below it.
    assert_eq!(
        transcript_rests_at_tail(viewport_bottom, Some(px(700.0)), Pixels::ZERO),
        Some(true)
    );
    assert_eq!(
        transcript_rests_at_tail(viewport_bottom, Some(px(500.0)), px(200.0)),
        Some(true)
    );
    // Stopped short of it, so the stream must not reclaim the view.
    assert_eq!(
        transcript_rests_at_tail(viewport_bottom, Some(px(701.0)), Pixels::ZERO),
        Some(false)
    );
    // Unmeasured this frame: unknown, not "stopped short" — concluding the
    // latter would drop the re-engage whenever a scroll settles on a commit.
    assert_eq!(
        transcript_rests_at_tail(viewport_bottom, None, Pixels::ZERO),
        None
    );
}

#[test]
fn keep_scroll_on_send_retains_reader_scroll_when_tail_bounds_are_missing() {
    // A measured bottom wins even if the top-aligned list reports a scroll.
    for reader_scrolled in [false, true] {
        assert!(!send_holds_transcript_position(
            false,
            Some(false),
            reader_scrolled,
            false,
        ));
        assert!(!send_holds_transcript_position(
            false,
            None,
            reader_scrolled,
            false,
        ));
        assert!(!send_holds_transcript_position(
            true,
            Some(true),
            reader_scrolled,
            false,
        ));
        assert!(send_holds_transcript_position(
            true,
            Some(false),
            reader_scrolled,
            false,
        ));
    }
    // An offscreen or remeasuring tail must not undo the reader's scroll.
    assert!(send_holds_transcript_position(true, None, true, false));
    // An untouched, unmeasured transcript still follows the new reply.
    assert!(!send_holds_transcript_position(true, None, false, false));

    // Reading the latest turn follows the new prompt even when the reply's
    // bottom is below the viewport or is not currently measured.
    for rests_at_tail in [Some(false), Some(true), None] {
        assert!(!send_holds_transcript_position(
            true,
            rests_at_tail,
            true,
            true,
        ));
    }
}

#[test]
fn pending_expansion_reasserts_the_user_message_anchor() {
    let rows = gpui::ListState::new(3, gpui::ListAlignment::Bottom, gpui::px(0.0));
    rows.scroll_to(gpui::ListOffset {
        item_ix: 0,
        offset_in_item: gpui::px(42.0),
    });

    assert!(maintain_transcript_anchor(&rows, 0, true, gpui::px(320.0),));
    let anchored = rows.logical_scroll_top();
    assert_eq!(anchored.item_ix, 0);
    assert_eq!(anchored.offset_in_item, gpui::Pixels::ZERO);
    assert!(!maintain_transcript_anchor(
        &rows,
        0,
        true,
        gpui::Pixels::ZERO,
    ));
}

#[test]
fn rejoining_the_tail_only_reengages_the_anchor_once_its_space_collapses() {
    // Reserved end space means following still pins the sent prompt at the
    // viewport top — landing on the bottom must not re-arm that pin.
    assert!(!tail_rejoin_follows_anchor(true, px(300.0)));
    // The space has collapsed: following is only the tail pin now.
    assert!(tail_rejoin_follows_anchor(true, Pixels::ZERO));
    // No anchor at all: nothing to re-engage either way.
    assert!(!tail_rejoin_follows_anchor(false, Pixels::ZERO));
    assert!(!tail_rejoin_follows_anchor(false, px(300.0)));
}

#[test]
fn settling_an_anchored_turn_splices_without_resetting_its_prompt() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("hi");
    session.push_message(MessageRole::Assistant, "Hello.");
    session.finish_active_turn(TurnStatus::Completed);

    let turn_id = session.begin_turn("give me a quick overview");
    session.status = SessionStatus::Working;
    session.transcript_blocks.push(TranscriptBlock {
        after_message: session.messages.len(),
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Inspecting the project".into(),
                started_at_ms: 1_000,
                finished_at_ms: 2_000,
            },
            true,
        )],
    });
    session.push_message(MessageRole::Assistant, "Here is the overview.");

    let running = folded_transcript_row_kinds(&session, &HashSet::new(), None);
    let anchor_row = running
        .iter()
        .position(|kind| *kind == Message(2))
        .expect("the second prompt is visible");
    let rows = ListState::new(running.len(), ListAlignment::Top, px(2048.0));
    rows.scroll_to(gpui::ListOffset {
        item_ix: anchor_row,
        offset_in_item: Pixels::ZERO,
    });

    session.status = SessionStatus::Idle;
    session.finish_active_turn(TurnStatus::Completed);
    let settled = folded_transcript_row_kinds(&session, &HashSet::new(), None);
    let (range, new_count) = transcript_row_splice(&running, &settled)
        .expect("settlement folds the live work and removes its working row");

    assert!(
        range.start > anchor_row,
        "only rows after the anchored prompt should be folded"
    );
    rows.splice(range, new_count);
    assert_eq!(rows.item_count(), settled.len());
    let retained_anchor = rows.logical_scroll_top();
    assert_eq!(
        retained_anchor.item_ix, anchor_row,
        "an exact settlement splice must retain the sent-row anchor"
    );
    assert_eq!(retained_anchor.offset_in_item, Pixels::ZERO);
}

#[test]
fn only_later_user_messages_start_followup_turns() {
    let messages = vec![
        Message::new(MessageRole::User, "first"),
        Message::new(MessageRole::Assistant, "answer"),
        Message::new(MessageRole::User, "follow-up"),
        Message::new(MessageRole::Assistant, "answer"),
    ];
    assert!(!message_starts_followup_turn(&messages, 0));
    assert!(!message_starts_followup_turn(&messages, 1));
    assert!(message_starts_followup_turn(&messages, 2));
    assert!(!message_starts_followup_turn(&messages, 3));
}

#[test]
fn a_prompt_directly_behind_another_skips_the_followup_gap() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("first prompt");
    // A steer the provider folded into the live turn lands directly behind
    // the prompt that opened it.
    session.push_user_message_with_presentation(
        "actually, also this",
        None,
        Vec::new(),
        Vec::new(),
        None,
    );
    session.push_message(MessageRole::Assistant, "answer");
    session.finish_active_turn(TurnStatus::Completed);
    session.begin_turn("second prompt");

    let rows = folded_transcript_row_kinds(&session, &HashSet::new(), None);
    let row_index = |message_index: usize| {
        rows.iter()
            .position(|kind| *kind == Message(message_index))
            .unwrap()
    };

    assert!(!row_starts_followup_turn(&session, &rows, 0));
    assert!(
        !row_starts_followup_turn(&session, &rows, row_index(1)),
        "two consecutive prompts cluster — no row between them to separate"
    );
    assert!(
        row_starts_followup_turn(&session, &rows, row_index(3)),
        "a prompt behind a settled response still opens the turn gap"
    );
}

#[test]
fn only_the_turn_opening_prompt_is_a_rewind_boundary() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("first prompt");
    session.push_message(MessageRole::Assistant, "working on it");
    // A steer the provider folded into the live turn.
    session.push_user_message_with_presentation(
        "actually, also this",
        None,
        Vec::new(),
        Vec::new(),
        None,
    );
    session.push_message(MessageRole::Assistant, "answer");
    session.finish_active_turn(TurnStatus::Interrupted);
    session.begin_turn("second prompt");

    assert!(message_opens_turn(&session.messages, 0));
    assert!(!message_opens_turn(&session.messages, 1));
    assert!(
        !message_opens_turn(&session.messages, 2),
        "a steer shares the turn's checkpoint, so it cannot be rewound to on its own"
    );
    assert!(!message_opens_turn(&session.messages, 3));
    assert!(message_opens_turn(&session.messages, 4));
}

/// A steer lands mid-turn behind whatever was still streaming, which drops
/// that block out of the live tail. Its header then comes from the
/// summary, so the aborted command and thinking have to read "Ran" — an
/// unsettled `complete` flag would leave the collapsed group claiming the
/// work still runs for the rest of the turn.
#[test]
fn an_accepted_steer_settles_the_stream_segment_its_message_cuts_off() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("Build it");
    session.status = SessionStatus::Working;
    push_transcript_activity(
        &mut session,
        ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Inspecting history".into(),
                started_at_ms: 1_000,
                finished_at_ms: 2_000,
            },
            false,
        ),
        false,
    );
    push_transcript_activity(
        &mut session,
        ActivityItem::new(None, ActivityKind::Command, "Run tests", None, false),
        true,
    );
    session.push_message(MessageRole::Assistant, "Working on it");
    session.messages.last_mut().unwrap().streaming = true;

    assert_eq!(
        activity_header_title(&session.transcript_blocks[0].activities, false, None),
        "Running 1 thought · 1 command"
    );

    // `SteerAccepted` settles the segment, then appends the folded-in
    // message to the running turn.
    settle_stream_segment(&mut session);
    session.push_user_message_with_presentation(
        "actually, also this",
        None,
        Vec::new(),
        Vec::new(),
        None,
    );

    let block = &session.transcript_blocks[0];
    assert!(block.activities.iter().all(|activity| activity.complete));
    assert!(!session.messages[1].streaming);
    assert!(!activity_group_is_live(
        session.active_turn_id() == block.turn_id,
        true,
        block.after_message,
        session.messages.len(),
    ));
    assert_eq!(
        activity_header_title(&block.activities, false, None),
        "1 thought · Ran 1 command"
    );
}

#[test]
fn fenced_code_collects_all_blocks_without_languages() {
    let markdown = "Before\n```rust\nfn main() {}\n```\nAfter\n```\ncargo test\n```";
    assert_eq!(
        fenced_code(markdown).as_deref(),
        Some("fn main() {}\n\ncargo test")
    );
    assert_eq!(fenced_code("No code here"), None);
}

#[test]
fn stream_batches_commit_full_adjacent_text_and_preserve_event_order() {
    let runtime_id = Uuid::new_v4();
    let epoch = Uuid::new_v4();
    let mut events = VecDeque::from([
        DriverEvent::TextDelta("first ".into()),
        DriverEvent::RuntimeEventCursorAdvanced(RuntimeEventCursor {
            runtime_id,
            epoch,
            sequence: 1,
        }),
        DriverEvent::TextDelta("line\nsecond line".into()),
        DriverEvent::RuntimeEventCursorAdvanced(RuntimeEventCursor {
            runtime_id,
            epoch,
            sequence: 2,
        }),
        DriverEvent::Activity {
            id: None,
            kind: ActivityKind::Tool,
            title: "Tool".into(),
            detail: None,
            complete: true,
        },
        DriverEvent::TextDelta("after tool".into()),
    ]);

    assert!(matches!(
        pop_stream_batch(&mut events, StreamDeltaKind::Text, &mut 0, usize::MAX),
        Some(DriverEvent::TextDelta(text)) if text == "first line\nsecond line"
    ));
    assert!(matches!(
        events.pop_front(),
        Some(DriverEvent::RuntimeEventCursorAdvanced(cursor)) if cursor.sequence == 2
    ));
    assert!(matches!(events.front(), Some(DriverEvent::Activity { .. })));
    assert!(matches!(
        events.get(1),
        Some(DriverEvent::TextDelta(text)) if text == "after tool"
    ));
}

#[test]
fn text_batches_stop_at_provider_item_and_completion_boundaries() {
    let item = |id: &str, text: &str, complete| {
        DriverEvent::TextItem(waku_protocol::model::TextItem {
            id: id.into(),
            text: text.into(),
            complete,
        })
    };
    let mut events = VecDeque::from([
        item("a", "first", false),
        item("a", " part", false),
        item("b", "second", false),
        item("b", "second", true),
    ]);
    for (id, text) in [("a", "first part"), ("b", "second")] {
        assert!(matches!(
            pop_stream_batch(&mut events, StreamDeltaKind::Text, &mut 0, usize::MAX),
            Some(DriverEvent::TextItem(item)) if item.id == id && item.text == text && !item.complete
        ));
    }
    assert!(matches!(events.front(), Some(DriverEvent::TextItem(item)) if item.complete));
}

#[test]
fn startup_replay_batches_preserve_text_and_never_advance_the_cursor_past_applied_output() {
    let runtime_id = Uuid::new_v4();
    let epoch = Uuid::new_v4();
    let mut events = VecDeque::new();
    let mut expected = String::new();
    for sequence in 1..=400 {
        let text = format!("{sequence},");
        expected.push_str(&text);
        events.push_back(DriverEvent::TextDelta(text));
        events.push_back(DriverEvent::RuntimeEventCursorAdvanced(
            RuntimeEventCursor {
                runtime_id,
                epoch,
                sequence,
            },
        ));
    }
    let mut applied = String::new();
    let mut cursor = 0;
    let mut batches = 0;
    while !events.is_empty() {
        if matches!(
            events.front(),
            Some(DriverEvent::RuntimeEventCursorAdvanced(_))
        ) {
            let Some(DriverEvent::RuntimeEventCursorAdvanced(next)) = events.pop_front() else {
                unreachable!();
            };
            assert!(next.sequence >= cursor);
            assert!(next.sequence <= applied.matches(',').count() as u64);
            cursor = next.sequence;
        } else {
            let before = events.len();
            let Some(DriverEvent::TextDelta(text)) =
                pop_stream_batch(&mut events, StreamDeltaKind::Text, &mut 0, 3)
            else {
                panic!("expected text batch");
            };
            assert!(before - events.len() <= 3);
            applied.push_str(&text);
            batches += 1;
        }
    }
    assert!(batches > 1);
    assert_eq!(applied, expected);
    assert_eq!(cursor, 400);

    // Large adjacent deltas also yield before coalescing the entire replay.
    let mut large = (0..200)
        .map(|_| DriverEvent::TextDelta("x".repeat(1024)))
        .collect::<VecDeque<_>>();
    let Some(DriverEvent::TextDelta(text)) =
        pop_stream_batch(&mut large, StreamDeltaKind::Text, &mut 0, usize::MAX)
    else {
        panic!("expected text batch");
    };
    assert_eq!(text.len(), 64 * 1024);
    assert!(!large.is_empty());
}

#[test]
fn startup_hydration_keeps_newer_list_edits_and_live_transcript_detail() {
    let mut stored = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    stored.begin_turn("Stored prompt");
    stored.runtime_mode = RuntimeMode::FullAccess;
    stored.service_tier = Some("fast".into());
    stored.context_window = Some("large".into());
    stored.config_activation = Some(ConfigActivation {
        generation: 1,
        revision: 1,
    });
    let mut current = stored.list_projection();
    current.title = "Renamed while loading".into();
    current.archived_at = Some(42);
    current.provider = ProviderKind::Claude;
    current.model = Some("newer selection".into());
    current.config_activation = Some(ConfigActivation {
        generation: 1,
        revision: 2,
    });

    super::runtime::merge_hydrated_session(&mut current, stored.clone(), false);
    assert!(current.detail_loaded);
    assert_eq!(current.title, "Renamed while loading");
    assert_eq!(current.archived_at, Some(42));
    assert_eq!(current.provider, ProviderKind::Claude);
    assert_eq!(current.model.as_deref(), Some("newer selection"));
    assert_eq!(current.messages[0].content, "Stored prompt");
    assert_eq!(current.runtime_mode, RuntimeMode::FullAccess);
    assert_eq!(current.service_tier.as_deref(), Some("fast"));
    assert_eq!(current.context_window.as_deref(), Some("large"));

    current.begin_turn("Newer live prompt");
    let before = serde_json::to_value(&current).unwrap();
    super::runtime::merge_hydrated_session(&mut current, stored, false);
    assert_eq!(serde_json::to_value(&current).unwrap(), before);
}

#[test]
fn stale_resident_transcript_refreshes_without_discarding_newer_list_edits() {
    let mut current = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    current.begin_turn("Already visible");
    let mut refreshed = current.clone();
    refreshed.push_message(MessageRole::Assistant, "Updated in the background");
    current.title = "Local rename".into();
    assert!(super::runtime::merge_hydrated_session(
        &mut current,
        refreshed,
        true
    ));
    assert!(current.detail_loaded);
    assert_eq!(current.title, "Local rename");
    assert_eq!(
        current.messages.last().unwrap().content,
        "Updated in the background"
    );
}

#[test]
fn transcript_refresh_rebases_a_parked_window_anchor_by_message_id() {
    let mut full = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    for index in 0..20 {
        full.begin_turn(format!("Prompt {index}"));
        full.finish_active_turn(TurnStatus::Completed);
    }
    let mut window = full.clone();
    window.messages.drain(..15);
    assert_eq!(
        super::transcript::transcript_row_after_refresh(Message(2), &window, &full),
        Some(Message(17)),
    );
    assert_eq!(
        super::transcript::transcript_row_after_refresh(Message(20), &window, &full),
        None,
    );
}

#[test]
fn startup_unloaded_task_cannot_offer_send_or_continue() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("Stored prompt");
    session.status = SessionStatus::Idle;
    session.detail_loaded = false;
    for has_draft in [false, true] {
        assert_eq!(
            composer_submit_action(Some(&session), false, has_draft),
            ComposerSubmitAction::Preparing
        );
    }
    session.detail_loaded = true;
    assert_eq!(
        composer_submit_action(Some(&session), false, true),
        ComposerSubmitAction::Send
    );
    session.status = SessionStatus::Working;
    assert_eq!(
        composer_submit_action(Some(&session), false, true),
        ComposerSubmitAction::Stop
    );
    session.detail_loaded = false;
    assert_eq!(
        composer_submit_action(Some(&session), false, true),
        ComposerSubmitAction::Stop
    );
}

#[test]
fn stream_parts_keep_targeting_the_running_session_after_selection_changes() {
    let project_id = uuid::Uuid::new_v4();
    let mut running = AgentSession::new(project_id, ProviderKind::Codex);
    running.begin_turn("background task");
    running.status = SessionStatus::Working;
    let running_id = running.id;
    let visible = AgentSession::new(project_id, ProviderKind::Claude);
    let visible_id = visible.id;
    let mut sessions = vec![running, visible];

    append_text_delta_to_session(&mut sessions, running_id, false, &DriverEvent::TextDelta("first".into()));
    // Navigation changes only which task is rendered. The runtime keeps
    // emitting with its own task ID while another task is visible.
    let selected_session = visible_id;
    append_text_delta_to_session(&mut sessions, running_id, true, &DriverEvent::TextDelta(" second".into()));

    assert_eq!(selected_session, visible_id);
    assert_eq!(sessions[0].messages[1].content, "first second");
    assert!(sessions[0].messages[1].streaming);
    assert!(sessions[1].messages.is_empty());
}

#[test]
fn search_results_follow_the_call_across_parallel_completions_and_turns() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn = session.begin_turn("Search");
    let search =
        |id: &str| ActivityItem::new(Some(id.into()), ActivityKind::Search, "Search", None, false);
    push_transcript_activity(&mut session, search("a"), false);
    push_transcript_activity(&mut session, search("b"), true);
    let mut finished = search("b");
    finished.complete = true;
    finished.sources.push(waku_protocol::model::ActivitySource {
        host: "example.com".into(),
        url: "https://example.com/".into(),
        title: None,
    });
    assert!(update_transcript_activity(&mut session, finished).is_ok());
    let mut failed = search("a");
    failed.failed = true;
    failed.complete = true;
    assert!(update_transcript_activity(&mut session, failed).is_ok());
    let items = &session.transcript_blocks[0].activities;
    assert!(items[0].sources.is_empty());
    assert_eq!(items[1].sources.len(), 1);
    session.finish_active_turn(TurnStatus::Completed);
    assert!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None)
            .contains(&super::transcript::TranscriptRowKind::TurnFold(turn, 1))
    );
    session.begin_turn("Search again");
    assert!(update_transcript_activity(&mut session, search("b")).is_err());
}

#[test]
fn an_activity_update_rewrites_its_row_without_opening_a_new_one() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Devin);
    session.begin_turn("Rebase");
    push_transcript_activity(
        &mut session,
        ActivityItem::new(
            Some("call-1".to_owned()),
            ActivityKind::Tool,
            "Read file",
            None,
            false,
        ),
        false,
    );

    // A status heartbeat for the row already on screen.
    let heartbeat = ActivityItem::new(
        Some("call-1".to_owned()),
        ActivityKind::Tool,
        "Read file",
        Some("still running".into()),
        true,
    );
    let (activity_id, _) = update_transcript_activity(&mut session, heartbeat)
        .expect("the heartbeat matches the pushed row");

    assert_eq!(session.transcript_blocks.len(), 1);
    assert_eq!(session.transcript_blocks[0].activities.len(), 1);
    let activity = &session.transcript_blocks[0].activities[0];
    assert_eq!(activity.id, activity_id);
    assert!(activity.complete);
    assert_eq!(activity.detail.as_deref(), Some("still running"));

    // An update for work that never pushed a row comes back for a fresh push.
    let unrelated = ActivityItem::new(
        Some("call-2".to_owned()),
        ActivityKind::Tool,
        "Edit file",
        None,
        false,
    );
    assert!(update_transcript_activity(&mut session, unrelated).is_err());
}

#[test]
fn anonymous_text_starts_a_new_row_after_an_activity() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Devin);
    session.begin_turn("Rebase");
    let session_id = session.id;
    let mut sessions = vec![session];

    append_text_delta_to_session(
        &mut sessions,
        session_id,
        false,
        &DriverEvent::TextDelta("All conflicts are adjacent".into()),
    );
    push_transcript_activity(
        &mut sessions[0],
        ActivityItem::new(
            Some("call-1".to_owned()),
            ActivityKind::Tool,
            "Read file",
            None,
            false,
        ),
        false,
    );
    append_text_delta_to_session(
        &mut sessions,
        session_id,
        false,
        &DriverEvent::TextDelta(" additions — union resolutions".into()),
    );

    assert_eq!(sessions[0].messages.len(), 3);
    assert_eq!(
        sessions[0].messages[1].content,
        "All conflicts are adjacent"
    );
    assert_eq!(
        sessions[0].messages[2].content,
        " additions — union resolutions"
    );
    assert!(sessions[0].messages[2].streaming);
}

#[test]
fn a_text_delta_opens_a_fresh_row_after_a_completed_sentence() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Devin);
    session.begin_turn("Rebase");
    let session_id = session.id;
    let mut sessions = vec![session];

    append_text_delta_to_session(
        &mut sessions,
        session_id,
        false,
        &DriverEvent::TextDelta("The rebase is done.".into()),
    );
    push_transcript_activity(
        &mut sessions[0],
        ActivityItem::new(None, ActivityKind::Command, "Ran tests", None, true),
        false,
    );
    append_text_delta_to_session(
        &mut sessions,
        session_id,
        false,
        &DriverEvent::TextDelta("Everything passed.".into()),
    );

    assert_eq!(sessions[0].messages.len(), 3);
    assert_eq!(sessions[0].messages[1].content, "The rebase is done.");
    assert_eq!(sessions[0].messages[2].content, "Everything passed.");
}

#[test]
fn a_text_delta_does_not_rejoin_across_turns_or_notices() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Devin);
    session.begin_turn("Rebase");
    let session_id = session.id;
    let mut sessions = vec![session];

    // A delta that reads as a fresh sentence keeps its own row even when the
    // previous message ended without terminal punctuation.
    append_text_delta_to_session(
        &mut sessions,
        session_id,
        false,
        &DriverEvent::TextDelta("Let me check the file".into()),
    );
    push_transcript_activity(
        &mut sessions[0],
        ActivityItem::new(None, ActivityKind::Command, "Ran ls", None, true),
        false,
    );
    append_text_delta_to_session(&mut sessions, session_id, false, &DriverEvent::TextDelta("Now I see it.".into()));
    assert_eq!(sessions[0].messages.len(), 3);
    assert_eq!(sessions[0].messages[1].content, "Let me check the file");
    assert_eq!(sessions[0].messages[2].content, "Now I see it.");

    // Once the turn settles, nothing stitches new text onto it.
    sessions[0].finish_active_turn(TurnStatus::Completed);
    append_text_delta_to_session(&mut sessions, session_id, false, &DriverEvent::TextDelta("stray tail".into()));
    assert_eq!(sessions[0].messages.len(), 4);
    assert_eq!(sessions[0].messages[3].content, "stray tail");
    assert!(sessions[0].messages[3].turn_id.is_none());
}

#[test]
fn reasoning_and_tools_share_one_ordered_activity_block() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("Build it");

    push_transcript_activity(
        &mut session,
        ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Inspecting the project".into(),
                started_at_ms: 1_000,
                finished_at_ms: 2_000,
            },
            true,
        ),
        false,
    );
    push_transcript_activity(
        &mut session,
        ActivityItem::new(None, ActivityKind::Command, "Ran tests", None, false),
        true,
    );

    assert_eq!(session.transcript_blocks.len(), 1);
    assert_eq!(session.transcript_blocks[0].activities.len(), 2);
    assert_eq!(
        session.transcript_blocks[0]
            .activities
            .iter()
            .map(|activity| activity.kind)
            .collect::<Vec<_>>(),
        [ActivityKind::Reasoning, ActivityKind::Command]
    );

    session.push_message(MessageRole::Assistant, "Interim update");
    push_transcript_activity(
        &mut session,
        ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Checking the result".into(),
                started_at_ms: 3_000,
                finished_at_ms: 4_000,
            },
            false,
        ),
        false,
    );
    assert_eq!(
        session.transcript_blocks.len(),
        2,
        "assistant text keeps later work at its own transcript position"
    );
}

#[test]
fn line_delimited_reasoning_deltas_join_as_prose() {
    let fold = |deltas: &[&str]| {
        let mut content = String::new();
        let mut pending = 0;
        for delta in deltas {
            push_reasoning_delta(&mut content, &mut pending, delta);
        }
        content
    };

    // GLM via OpenRouter alternates a text chunk with a newline-only chunk;
    // spacing lives inside the text chunks, so the newlines drop out — even a
    // mid-word split ("upstream" + "/main") rejoins cleanly.
    assert_eq!(
        fold(&[
            "The",
            "\n",
            " tracking",
            "\n",
            " got",
            "\n",
            " set",
            "\n",
            " to",
            "\n",
            " upstream",
            "\n",
            "/main",
            "\n",
        ]),
        "The tracking got set to upstream/main"
    );

    // A run of newline-only chunks collapses to one paragraph break instead
    // of accumulating blank lines, and a trailing run goes away entirely.
    assert_eq!(
        fold(&["first", "\n", "\n", "\n", "second", "\n", "\n"]),
        "first\n\nsecond"
    );

    // Newlines inside a real chunk are kept, and a whitespace delta is still
    // real spacing rather than a collapsible break.
    assert_eq!(
        fold(&["one\ntwo", "\n", " three", " ", "four"]),
        "one\ntwo three four"
    );

    // A run at the head of a batch folds to a leading paragraph break;
    // `append_reasoning_delta` trims it when it would open a fresh block.
    assert_eq!(fold(&["\n", "\n", "text"]), "\n\ntext");
}

#[test]
fn idle_reaping_releases_finished_sessions_but_never_a_running_turn() {
    let project_id = uuid::Uuid::new_v4();
    let fresh = Duration::from_secs(60);
    let stale = Duration::from_secs(60 * 60);

    let idle = AgentSession::new(project_id, ProviderKind::Codex);
    assert!(session_is_reapable(Some(&idle), stale, false));
    assert!(!session_is_reapable(Some(&idle), fresh, false));
    assert!(!session_is_reapable(Some(&idle), stale, true));

    let mut working = AgentSession::new(project_id, ProviderKind::Codex);
    working.begin_turn("a long tool call");
    working.status = SessionStatus::Working;
    assert!(!session_is_reapable(Some(&working), stale, false));

    // An approval can sit unanswered far longer than the idle window; its agent
    // is blocked on the user, not abandoned.
    let mut waiting = AgentSession::new(project_id, ProviderKind::Codex);
    waiting.begin_turn("needs approval");
    waiting.status = SessionStatus::Waiting;
    assert!(!session_is_reapable(Some(&waiting), stale, false));

    let mut failed = AgentSession::new(project_id, ProviderKind::Codex);
    failed.begin_turn("failed turn");
    failed.finish_active_turn(TurnStatus::Failed);
    failed.status = SessionStatus::Failed;
    assert!(session_is_reapable(Some(&failed), stale, false));

    // A runtime whose session is already gone is pure leak.
    assert!(session_is_reapable(None, stale, false));
}

#[test]
fn turn_blocks_keep_their_message_boundaries() {
    // user, assistant text, tool row, assistant text, reasoning row,
    // assistant text
    let rows = transcript_row_kinds(4, &[2, 3]);
    assert_eq!(
        rows,
        vec![
            Message(0),
            Message(1),
            TurnBlock(0),
            Message(2),
            TurnBlock(1),
            Message(3)
        ]
    );
}

#[test]
fn blocks_follow_the_latest_message_without_a_reply() {
    let rows = transcript_row_kinds(2, &[2]);
    assert_eq!(rows, vec![Message(0), Message(1), TurnBlock(0)]);
}

#[test]
fn plain_transcript_maps_one_to_one() {
    let rows = transcript_row_kinds(4, &[]);
    assert_eq!(rows, vec![Message(0), Message(1), Message(2), Message(3)]);
}

#[test]
fn multiple_blocks_at_one_boundary_preserve_event_order() {
    let rows = transcript_row_kinds(2, &[1, 1]);
    assert_eq!(
        rows,
        vec![Message(0), TurnBlock(0), TurnBlock(1), Message(1)]
    );
}

/// Row *kinds* and row *count* are derived from the same list, and
/// `transcript_row` looks a row up by index in the cached kinds. If the two
/// ever disagree — or the cache is left empty — every row silently falls back
/// to `Message(n)` and all reasoning and tool activity vanish from the
/// transcript. That is exactly the bug this guards.
/// Expanding a disclosure re-measures exactly one row by splicing it in place.
/// That splice went dead while the row-kind cache was empty, so this pins the
/// behaviour it depends on: replacing one row with one row must not disturb the
/// list's contents.
#[test]
fn splicing_one_row_in_place_preserves_the_list() {
    let list = ListState::new(6, ListAlignment::Bottom, px(2048.0));
    assert_eq!(list.item_count(), 6);

    list.splice(3..4, 1);
    assert_eq!(
        list.item_count(),
        6,
        "a 1-for-1 splice must keep the row count"
    );

    // The tail remeasure path splices a trailing window.
    list.splice(3..6, 3);
    assert_eq!(list.item_count(), 6);

    // A range at the very end is still valid.
    list.splice(5..6, 1);
    assert_eq!(list.item_count(), 6);
}

#[test]
fn row_kinds_and_row_count_describe_the_same_rows() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 1,
        turn_id: Some(turn_id),
        activities: vec![
            ActivityItem::from_reasoning(
                ReasoningBlock {
                    content: "Looking around".into(),
                    started_at_ms: 1_000,
                    finished_at_ms: 2_000,
                },
                true,
            ),
            ActivityItem::new(None, ActivityKind::Command, "Ran tests", None, true),
        ],
    });
    session.push_message(MessageRole::Assistant, "Done.");
    session.finish_active_turn(TurnStatus::Completed);

    let kinds = folded_transcript_row_kinds(&session, &HashSet::from([turn_id]), None);
    // The work the agent did must be reachable by index, not just counted.
    assert!(
        kinds.iter().any(|kind| matches!(kind, TurnBlock(_))),
        "reasoning and activity must survive into the rendered rows: {kinds:?}"
    );
    assert_eq!(
        kinds
            .iter()
            .filter(|kind| matches!(kind, TurnBlock(_)))
            .count(),
        1,
        "reasoning and tools share one activity cluster: {kinds:?}"
    );
    // Every index below the count resolves to a real row.
    for index in 0..kinds.len() {
        assert!(kinds.get(index).is_some());
    }
    // Collapsed, that same work is one fold row — reachable, not lost.
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![
            Message(0),
            TurnFold(turn_id, 0),
            Message(1),
            ResponseFooter(turn_id, 1),
        ]
    );
}

#[test]
fn compaction_stays_visible_as_a_status_row_without_a_work_fold() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let first_turn = session.begin_turn("Summarize this");
    session.push_message(MessageRole::Assistant, "Done.");
    session.finish_active_turn(TurnStatus::Completed);

    // A provider-started compaction turn has no prompt — the
    // contextCompaction item is its only row.
    let compact_turn = session.begin_provider_turn();
    let mut compacting = ActivityItem::new(
        Some("compact-1".into()),
        ActivityKind::Tool,
        "Compacting context",
        None,
        false,
    );
    compacting.title_i18n = Some(waku_client::WireTranslation::new(
        "activity.compacting_context",
        [],
    ));
    let block_index = session.transcript_blocks.len();
    session.transcript_blocks.push(TranscriptBlock {
        after_message: session.messages.len(),
        turn_id: Some(compact_turn),
        activities: vec![compacting],
    });
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::from([compact_turn]), None),
        vec![
            Message(0),
            Message(1),
            ResponseFooter(first_turn, 1),
            TurnBlock(block_index)
        ],
    );
    // `item/completed` flips the same card to its settled label — the keyed
    // title must move with it or the row would read "Compacting" forever.
    let mut compacted = ActivityItem::new(
        Some("compact-1".into()),
        ActivityKind::Tool,
        "Compacted context",
        None,
        true,
    );
    compacted.title_i18n = Some(waku_client::WireTranslation::new(
        "activity.compacted_context",
        [],
    ));
    assert!(update_transcript_activity(&mut session, compacted).is_ok());
    session.finish_active_turn(TurnStatus::Completed);

    let stored = &session.transcript_blocks[block_index].activities[0];
    assert_eq!(
        stored.title_i18n.as_ref().map(|i18n| i18n.key.as_str()),
        Some("activity.compacted_context")
    );
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![
            Message(0),
            Message(1),
            ResponseFooter(first_turn, 1),
            TurnBlock(block_index)
        ],
    );
}

#[test]
fn tool_call_visibility_keeps_failures_and_show_all_restores_work() {
    use waku_client::persistence::ToolCallVisibility as Visibility;

    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn = session.begin_turn("Check both commands");
    session.status = SessionStatus::Working;
    for (source, complete, failed) in [
        ("success", true, false),
        ("failure", true, true),
        ("live", false, false),
    ] {
        let mut command = ActivityItem::new(
            Some(source.into()),
            ActivityKind::Command,
            source,
            None,
            complete,
        );
        command.failed = failed;
        session.transcript_blocks.push(TranscriptBlock {
            after_message: session.messages.len(),
            turn_id: Some(turn),
            activities: vec![command],
        });
    }
    let current = HashSet::from([turn]);
    let blocks = |visibility| {
        folded_transcript_rows_with_visibility(&session, &current, None, visibility, None)
            .into_iter()
            .filter_map(|row| match row {
                TurnBlock(index) => Some(index),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    assert_eq!(blocks(Visibility::HideSuccessful), vec![1, 2]);
    assert_eq!(blocks(Visibility::HideAll), vec![1]);
    assert_eq!(blocks(Visibility::Zen), vec![1]);
    assert_eq!(blocks(Visibility::ShowAll), vec![0, 1, 2]);
}

#[test]
fn zen_keeps_replies_completed_before_a_steer_and_the_final_answer() {
    use waku_client::persistence::ToolCallVisibility::Zen;

    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn = session.begin_turn("Make a change");
    session.status = SessionStatus::Working;
    session.push_message(MessageRole::Assistant, "Investigating");
    push_transcript_activity(
        &mut session,
        ActivityItem::new(None, ActivityKind::Command, "Check status", None, true),
        true,
    );
    session.push_message(MessageRole::Assistant, "First part done");
    session.push_user_message_with_presentation("Also do this", None, Vec::new(), Vec::new(), None);
    session.push_message(MessageRole::Assistant, "Final answer");

    let expanded = HashSet::from([turn]);
    let rows = folded_transcript_rows_with_visibility(&session, &expanded, None, Zen, None);
    assert!(rows.contains(&Message(2)));
    assert!(rows.contains(&Message(3)));
    assert!(!rows.contains(&Message(1)));
    assert!(!rows.contains(&Message(4)));

    session.finish_active_turn(TurnStatus::Completed);
    let rows = folded_transcript_rows_with_visibility(&session, &expanded, None, Zen, None);
    assert!(rows.contains(&Message(2)));
    assert!(rows.contains(&Message(4)));
    assert!(!rows.contains(&Message(1)));
}

#[test]
fn changed_files_attach_to_the_response_footer() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let first_turn = session.begin_turn("Build it");
    session.push_message(MessageRole::Assistant, "Done.");
    session.finish_active_turn(TurnStatus::Completed);
    attach_changed_files(
        &mut session,
        vec![CheckpointFile {
            path: "src/app.rs".into(),
            additions: 12,
            deletions: 3,
        }],
    );

    session.begin_turn("One more thing");
    session.status = SessionStatus::Connecting;

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![
            Message(0),
            Message(1),
            ResponseFooter(first_turn, 1),
            Message(2),
            WorkingIndicator,
        ],
        "the footer containing the card must remain before the next prompt"
    );
    assert_eq!(response_footer_message_index(&session, first_turn), Some(1));
}

#[test]
fn response_hover_owns_every_response_row_but_not_the_prompt() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 1,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::new(
            None,
            ActivityKind::Command,
            "Inspected the project",
            None,
            true,
        )],
    });
    session.push_message(MessageRole::Assistant, "Done.");
    session.finish_active_turn(TurnStatus::Completed);

    assert_eq!(response_row_turn_id(&session, Message(0)), None);
    for row in [
        TurnBlock(0),
        TurnFold(turn_id, 0),
        Message(1),
        ResponseFooter(turn_id, 1),
        ChangedFiles(turn_id),
    ] {
        assert_eq!(response_row_turn_id(&session, row), Some(turn_id));
    }
    assert_eq!(response_row_turn_id(&session, WorkingIndicator), None);
}

#[test]
fn changed_files_remain_visible_when_an_interrupted_turn_has_no_answer() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Make the change");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 1,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::new(
            None,
            ActivityKind::Command,
            "Edited a file",
            None,
            true,
        )],
    });
    session.push_message(MessageRole::Assistant, "");
    session.finish_active_turn(TurnStatus::Interrupted);
    attach_changed_files(
        &mut session,
        vec![CheckpointFile {
            path: "src/lib.rs".into(),
            additions: 1,
            deletions: 0,
        }],
    );

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![Message(0), TurnFold(turn_id, 0), ChangedFiles(turn_id)]
    );
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::from([turn_id]), None),
        vec![
            Message(0),
            TurnFold(turn_id, 0),
            TurnBlock(0),
            Message(1),
            ChangedFiles(turn_id),
        ]
    );
    assert_eq!(response_footer_message_index(&session, turn_id), None);
}

#[test]
fn changed_files_surface_appears_only_for_a_ready_nonempty_checkpoint() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.push_message(MessageRole::Assistant, "Done.");
    session.finish_active_turn(TurnStatus::Completed);

    attach_changed_files(&mut session, Vec::new());
    assert!(
        !folded_transcript_row_kinds(&session, &HashSet::new(), None)
            .contains(&ChangedFiles(turn_id))
    );

    attach_changed_files(
        &mut session,
        vec![CheckpointFile {
            path: "src/main.rs".into(),
            additions: 2,
            deletions: 1,
        }],
    );
    assert_eq!(response_footer_message_index(&session, turn_id), Some(1));
    assert!(
        !folded_transcript_row_kinds(&session, &HashSet::new(), None)
            .contains(&ChangedFiles(turn_id)),
        "a response with visible text hosts the card inside its footer"
    );
    session.turns[0]
        .checkpoint
        .as_mut()
        .expect("checkpoint")
        .status = CheckpointStatus::Unavailable;
    assert!(
        !folded_transcript_row_kinds(&session, &HashSet::new(), None)
            .contains(&ChangedFiles(turn_id))
    );
    assert_eq!(response_footer_message_index(&session, turn_id), Some(1));
}

#[test]
fn the_diff_preview_indexes_each_files_rows_without_headers() {
    use crate::model::ActivityFileChange;
    use crate::review_diff::{LineKind, from_file_changes};

    let change = |path: &str, diff: &str| ActivityFileChange {
        path: path.into(),
        additions: Some(1),
        deletions: Some(1),
        status: None,
        diff: Some(diff.into()),
    };
    let snapshot = from_file_changes(&[
        change("src/one.rs", "@@ -1,2 +1,2 @@\n kept\n-old\n+new\n"),
        change("src/two.rs", "@@\n+added\n"),
    ]);
    let file_lines = changed_files_diff_file_lines(&snapshot);

    assert_eq!(file_lines.len(), 2);
    for (file_index, indexes) in file_lines.iter().enumerate() {
        assert!(!indexes.is_empty());
        for &line_index in indexes {
            let line = &snapshot.lines[line_index];
            assert_eq!(line.file_index, file_index);
            assert_ne!(line.kind, LineKind::FileHeader);
        }
    }
    let indexed: usize = file_lines.iter().map(Vec::len).sum();
    let expected = snapshot
        .lines
        .iter()
        .filter(|line| line.kind != LineKind::FileHeader)
        .count();
    assert_eq!(indexed, expected);
}

#[test]
fn checkpoint_completion_invalidates_the_cached_transcript_rows() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.push_message(MessageRole::Assistant, "Done.");
    session.finish_active_turn(TurnStatus::Completed);
    let before = transcript_rows_fingerprint(&session, &HashSet::new(), None);

    attach_changed_files(
        &mut session,
        vec![CheckpointFile {
            path: "src/main.rs".into(),
            additions: 2,
            deletions: 1,
        }],
    );

    assert_ne!(
        transcript_rows_fingerprint(&session, &HashSet::new(), None),
        before
    );
    assert_eq!(response_footer_message_index(&session, turn_id), Some(1));
    assert!(
        !folded_transcript_row_kinds(&session, &HashSet::new(), None)
            .contains(&ChangedFiles(turn_id)),
        "checkpoint completion changes the existing footer row's height"
    );
}

#[test]
fn an_inline_checkpoint_keeps_followup_row_identity() {
    let turn_id = Uuid::new_v4();
    let previous = vec![
        Message(0),
        Message(1),
        ResponseFooter(turn_id, 1),
        Message(2),
        WorkingIndicator,
    ];
    let with_checkpoint = previous.clone();

    assert_eq!(
        transcript_row_splice(&previous, &with_checkpoint),
        None,
        "the card remeasures its footer instead of shifting the following prompt"
    );
}

/// `refresh_transcript_row_kinds` skips the fold while this fingerprint holds
/// still, so anything that moves the rows has to move the fingerprint too.
/// Missing one leaves the transcript rendering stale rows, which drops every
/// reasoning block and tool activity from the session.
#[test]
fn the_row_fingerprint_moves_whenever_the_fold_does() {
    let mut base = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = base.begin_turn("Build it");
    base.transcript_blocks.push(TranscriptBlock {
        after_message: 1,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Looking around".into(),
                started_at_ms: 1_000,
                finished_at_ms: 2_000,
            },
            true,
        )],
    });
    base.push_message(MessageRole::Assistant, "I found the relevant code.");
    base.transcript_blocks.push(TranscriptBlock {
        after_message: 2,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::new(
            None,
            ActivityKind::Command,
            "Ran tests",
            None,
            true,
        )],
    });
    base.push_message(MessageRole::Assistant, "Done. The change is ready.");
    base.finish_active_turn(TurnStatus::Completed);

    let settled = HashSet::new();
    // Both states, because a mutation inside the fold only moves rows once the
    // reader opens it — and those rows have to be right when they do.
    let rows = |session: &AgentSession| {
        (
            folded_transcript_row_kinds(session, &settled, None),
            folded_transcript_row_kinds(session, &HashSet::from([turn_id]), None),
        )
    };
    let baseline_rows = rows(&base);
    let baseline_fingerprint = transcript_rows_fingerprint(&base, &settled, None);

    // Expansion lives outside the session, so check it against the same base.
    assert_ne!(
        transcript_rows_fingerprint(&base, &HashSet::from([turn_id]), None),
        baseline_fingerprint,
        "expanding a turn fold"
    );

    let mutations: Vec<(&str, fn(&mut AgentSession))> = vec![
        ("a new message", |session| {
            session.push_message(MessageRole::User, "One more thing");
        }),
        ("a new transcript block", |session| {
            session.transcript_blocks.push(TranscriptBlock {
                after_message: session.messages.len(),
                turn_id: session.turns.first().map(|turn| turn.id),
                activities: vec![ActivityItem::new(
                    None,
                    ActivityKind::Command,
                    "Ran tests",
                    None,
                    true,
                )],
            });
        }),
        // `update_activity` re-anchors the block it is still appending to, so
        // the anchor cannot be treated as fixed at insertion.
        ("an existing block re-anchored", |session| {
            session.transcript_blocks[0].after_message = 2;
        }),
        ("a turn returning to running", |session| {
            session.turns[0].status = TurnStatus::Running;
        }),
        ("a message reassigned to no turn", |session| {
            session.messages[1].turn_id = None;
        }),
        // A blank part is work, not answer, so where the answer starts — and
        // with it everything the fold swallows — turns on the content itself.
        ("the final text part left blank", |session| {
            session.messages[2].content.clear();
        }),
    ];

    for (description, mutate) in mutations {
        let mut session = base.clone();
        mutate(&mut session);
        assert_ne!(
            rows(&session),
            baseline_rows,
            "{description} should change the rows — the case no longer proves anything"
        );
        assert_ne!(
            transcript_rows_fingerprint(&session, &settled, None),
            baseline_fingerprint,
            "{description} changed the rows but not the fingerprint, so the \
             cached rows would go stale"
        );
    }

    // The point of the guard: streamed text lands in an existing message
    // without moving a single row, and must not trigger a refold.
    let mut streamed = base.clone();
    streamed.messages[2].content.push_str(" Let me know.");
    assert_eq!(
        transcript_rows_fingerprint(&streamed, &settled, None),
        baseline_fingerprint,
        "appending to a message leaves the rows exactly where they were"
    );
}

#[test]
fn a_settled_turn_folds_all_of_its_work_above_the_answer() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 1,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Looking around".into(),
                started_at_ms: 1_000,
                finished_at_ms: 2_000,
            },
            true,
        )],
    });
    session.push_message(MessageRole::Assistant, "I found the relevant code.");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 2,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::new(
            None,
            ActivityKind::Command,
            "Ran tests",
            None,
            true,
        )],
    });
    session.push_message(MessageRole::Assistant, "Done. The change is ready.");
    session.finish_active_turn(TurnStatus::Completed);

    // The summary opens the turn and everything the agent did before its
    // answer sits behind it — reasoning, tool activity and interim commentary
    // alike. A divider between two pieces of work would read as a cut-off
    // response.
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![
            Message(0),
            TurnFold(turn_id, 0),
            Message(2),
            ResponseFooter(turn_id, 2),
        ]
    );
    // Expanding restores the turn's real order in place.
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::from([turn_id]), None),
        vec![
            Message(0),
            TurnFold(turn_id, 0),
            TurnBlock(0),
            Message(1),
            TurnBlock(1),
            Message(2),
            ResponseFooter(turn_id, 2),
        ]
    );
}

/// A continue's hidden prompt stays in `session.messages` — every client
/// projects the same ids — but it renders no row, no rail turn, and its turn
/// folds and footers exactly like a prompted one.
#[test]
fn a_hidden_prompt_renders_no_row_but_keeps_its_turn() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("Build it");
    session.push_message(MessageRole::Assistant, "Built it.");
    session.finish_active_turn(TurnStatus::Interrupted);

    session.pending_model_switch = Some(crate::model::PendingModelSwitch {
        from: "gpt-5".into(),
        to: "gpt-5-mini".into(),
    });
    let continued = session.begin_resumed_turn(CONTINUE_PROMPT, Some("gpt-5-mini"));
    session.push_message(MessageRole::Assistant, "Kept going.");
    session.finish_active_turn(TurnStatus::Completed);

    assert!(session.messages[2].hidden);
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![
            Message(0),
            Message(1),
            ResponseFooter(session.turns[0].id, 1),
            Message(3),
            Message(4),
            ResponseFooter(continued, 4),
        ],
        "the model switch at index 3 is visible and the hidden prompt at index 2 has no row"
    );
    // The rail offers only the prompts a human typed, and the hidden prompt
    // still ends the previous turn's preview — "Kept going." must not leak
    // into "Build it"'s row.
    let row_kinds = folded_transcript_row_kinds(&session, &HashSet::new(), None);
    let nav = transcript_navigation_turns(&session, &row_kinds);
    assert_eq!(nav.len(), 1);
    assert_eq!(nav[0].message_index, 0);
    assert_eq!(nav[0].response, "Built it.");
}

/// Continue on a turn the provider never confirmed resends the undelivered
/// prompt — a canned nudge would reach a provider session with no context
/// for it. A confirmed turn still gets the hidden continue instead.
#[test]
fn continue_resends_a_prompt_the_provider_never_saw() {
    use super::composer::undelivered_turn_resend;

    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Devin);
    let turn_id = session.begin_turn("fix the model picker");
    session.push_notice_message(
        MessageRole::Assistant,
        "Could not start the agent",
        TranscriptNotice::Status {
            kind: TranscriptNoticeStatus::StartFailed,
        },
    );
    session.finish_active_turn(TurnStatus::Failed);
    session.status = SessionStatus::Idle;

    let (dead_turn, dead_message, submission) =
        undelivered_turn_resend(&session).expect("the undelivered prompt is resent");
    assert_eq!(dead_turn, turn_id);
    assert_eq!(dead_message, session.messages[0].id);
    assert_eq!(submission.prompt, "fix the model picker");
    assert!(!submission.hidden);

    // The retry unwinds the dead turn, so the resent prompt takes its slot.
    session.unwind_unstarted_turn(dead_turn);
    assert!(session.turns.is_empty());
    assert!(session.messages.is_empty());

    // A turn the provider confirmed keeps the canned-continue path.
    let confirmed = session.begin_turn("real work");
    session.mark_active_turn_provider_started();
    session.finish_active_turn(TurnStatus::Interrupted);
    assert!(undelivered_turn_resend(&session).is_none());
    let _ = confirmed;
}

/// The composer's Continue affordance mirrors the queue: a parked nudge arms
/// it, a queued follow-up resumes the session on its own, and an empty queue
/// leaves it ready to send.
#[test]
fn continue_state_tracks_the_queued_resume() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("do the thing");
    session.finish_active_turn(TurnStatus::Interrupted);
    session.status = SessionStatus::Idle;
    assert_eq!(continue_state(&session, None), ContinueState::Ready);

    // A visible follow-up drains into a turn by itself — a hidden nudge
    // behind it would only stack a redundant invisible turn.
    session
        .queued_messages
        .push(QueuedMessage::new("follow up"));
    assert_eq!(continue_state(&session, None), ContinueState::Covered);

    // The parked continue nudge arms the button over everything else.
    let mut nudge = QueuedMessage::new(CONTINUE_PROMPT);
    nudge.hidden = true;
    let requested = HashSet::from([nudge.id]);
    session.queued_messages.push(nudge);
    assert_eq!(continue_state(&session, None), ContinueState::Armed);
    session.turns.last_mut().unwrap().interruption = Some(waku_protocol::model::TurnInterruption::You);
    assert_eq!(continue_state(&session, None), ContinueState::Ready);
    assert_eq!(continue_state(&session, Some(&requested)), ContinueState::Armed);
}

/// A submission aimed at an expired employee never reaches the provider
/// launch path — it becomes the roster's re-entry op instead: a typed
/// prompt (a steer's too — there is no live turn to fold into) parks on
/// the ticket as a `control` prompt, a hidden nudge rides `resume` so the
/// ticket keeps the expiry's cause, and an empty prompt is no op at all.
#[test]
fn expired_employee_submissions_map_to_roster_operations() {
    use waku_client::boss::{BossOperation, EmployeeControl};

    let session_id = Uuid::new_v4();
    match expired_employee_operation(
        session_id,
        &ComposerSubmission::plain("  keep going  ".into()),
    ) {
        Some(BossOperation::Control {
            session_id: target,
            action: EmployeeControl::Prompt {
                prompt, delivery, ..
            },
        }) => {
            assert_eq!(target, session_id);
            assert_eq!(prompt, "keep going");
            assert!(delivery.is_none());
        }
        other => panic!("a typed prompt becomes a control prompt: {other:?}"),
    }
    assert!(matches!(
        expired_employee_operation(session_id, &ComposerSubmission::hidden_continue()),
        Some(BossOperation::Resume { session_id: id }) if id == session_id
    ));
    assert!(
        expired_employee_operation(session_id, &ComposerSubmission::plain("   ".into())).is_none()
    );
}

/// The approval gate watches both places a prompt can sit: parked in the
/// follow-up queue or landed as a user turn's message. Hidden nudges and
/// other roles never count, and the text match is the canned-prompt
/// journal's normalization — trimmed and case-insensitive.
#[test]
fn plan_approval_sent_covers_queued_and_landed_prompts() {
    let prompt = "The plan is approved — finalize it.";
    let mut session = started_session(Uuid::new_v4());
    assert!(!session_plan_approval_sent(&session, prompt));

    session.queued_messages.push(QueuedMessage::new(prompt));
    assert!(session_plan_approval_sent(&session, prompt));
    session.queued_messages.clear();

    session.messages.push(Message::new(
        MessageRole::User,
        format!("  {}  ", prompt.to_uppercase()),
    ));
    assert!(session_plan_approval_sent(&session, prompt));

    // An assistant message with the same text is not the human's approval.
    let mut session = started_session(Uuid::new_v4());
    session
        .messages
        .push(Message::new(MessageRole::Assistant, prompt));
    assert!(!session_plan_approval_sent(&session, prompt));

    // A hidden continue nudge never carries the approval, even verbatim.
    let mut nudge = Message::new(MessageRole::User, prompt);
    nudge.hidden = true;
    session.messages.push(nudge);
    assert!(!session_plan_approval_sent(&session, prompt));
}

/// Only the client's hidden nudge counts as a queued continue — a visible
/// message with the same text is user input, and other hidden entries are
/// not the nudge.
#[test]
fn queued_message_is_continue_names_only_the_hidden_nudge() {
    let mut nudge = QueuedMessage::new(CONTINUE_PROMPT);
    assert!(!queued_message_is_continue(&nudge));
    nudge.hidden = true;
    assert!(queued_message_is_continue(&nudge));

    let mut other = QueuedMessage::new(format!("{CONTINUE_PROMPT} please"));
    other.hidden = true;
    assert!(!queued_message_is_continue(&other));
}

/// A queued follow-up delivers under its chip's id — the delivered message
/// claims it so the daemon's stored copy retires the parked entry in the
/// same write. A deferred or rejected submission re-parks the same chip
/// rather than minting a duplicate the stored entry cannot match.
#[test]
fn a_queued_submission_keeps_its_chip_id_through_delivery_and_reparking() {
    let mut queued = QueuedMessage::new("follow up");
    let configuration = waku_protocol::PromptConfiguration {
        provider: ProviderKind::Codex,
        options: waku_protocol::model::SessionOptions {
            mode: RuntimeMode::FullAccess,
            model: Some("selected-model".into()),
            reasoning_effort: Some("high".into()),
            service_tier: None,
            context_window: None,
        },
    };
    queued.configuration = Some(configuration.clone());
    let queued_id = queued.id;
    let submission = ComposerSubmission::from_queued_message(queued);
    assert_eq!(submission.queued_id, Some(queued_id));
    assert_eq!(submission.configuration, Some(configuration.clone()));

    let reparked = submission.into_queued_message();
    assert_eq!(reparked.id, queued_id);
    assert_eq!(reparked.configuration, Some(configuration));

    // A daemon-owned chip never rides a client submission — the daemon owns
    // its delivery and consumes the mirrored entry itself.
    let agent = QueuedMessage::agent("parked", None);
    assert_eq!(
        ComposerSubmission::from_queued_message(agent).queued_id,
        None
    );
}

/// A daemon restart auto-resumes only a session whose turn the provider
/// actually began and whose cursor can reload it — idle sessions, unconfirmed
/// turns, and cursorless providers keep the ordinary loss path.
#[test]
fn daemon_restart_resume_requires_a_started_turn_and_a_cursor() {
    use super::runtime::session_resume_eligible;
    use crate::model::ProviderResumeCursor;

    let eligible = || {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Devin);
        session.begin_turn("run the suite");
        session.mark_active_turn_provider_started();
        session.status = SessionStatus::Working;
        session.provider_cursor = Some(ProviderResumeCursor::Devin {
            session_id: "devin-session".into(),
        });
        session
    };
    assert!(session_resume_eligible(&eligible()));

    let mut waiting = eligible();
    waiting.status = SessionStatus::Waiting;
    assert!(session_resume_eligible(&waiting));

    let mut idle = eligible();
    idle.finish_active_turn(TurnStatus::Completed);
    idle.status = SessionStatus::Idle;
    assert!(!session_resume_eligible(&idle));

    let mut cursorless = eligible();
    cursorless.provider_cursor = None;
    assert!(!session_resume_eligible(&cursorless));

    // Connecting without the provider's TurnStarted: the prompt may never
    // have arrived, so "continue" has nothing to resume.
    let mut unconfirmed = eligible();
    unconfirmed.turns.last_mut().unwrap().provider_turn_started = false;
    unconfirmed.status = SessionStatus::Connecting;
    assert!(!session_resume_eligible(&unconfirmed));
}

/// Providers split one answer across several text parts. They arrive with no
/// work between them, so they are all answer and none of them folds.
#[test]
fn consecutive_trailing_text_parts_all_stay_out_of_the_fold() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 1,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Looking around".into(),
                started_at_ms: 1_000,
                finished_at_ms: 2_000,
            },
            true,
        )],
    });
    session.push_message(MessageRole::Assistant, "First half of the answer.");
    session.push_message(MessageRole::Assistant, "Second half of the answer.");
    session.finish_active_turn(TurnStatus::Completed);

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![
            Message(0),
            TurnFold(turn_id, 0),
            Message(1),
            Message(2),
            ResponseFooter(turn_id, 2),
        ]
    );
}

/// An interrupted turn that never produced text has nothing to stay visible,
/// so the whole turn folds behind its summary rather than spilling raw work.
#[test]
fn a_turn_without_an_answer_folds_completely() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 1,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::new(
            None,
            ActivityKind::Command,
            "Ran tests",
            None,
            true,
        )],
    });
    // The streaming placeholder never received any text.
    session.push_message(MessageRole::Assistant, "");
    session.finish_active_turn(TurnStatus::Interrupted);

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![Message(0), TurnFold(turn_id, 0)]
    );
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::from([turn_id]), None),
        vec![Message(0), TurnFold(turn_id, 0), TurnBlock(0), Message(1)]
    );
}

#[test]
fn assistant_response_footer_is_owned_by_the_terminal_part_and_copies_the_visible_answer() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 1,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Looking around".into(),
                started_at_ms: 1_000,
                finished_at_ms: 2_000,
            },
            true,
        )],
    });
    session.push_message(MessageRole::Assistant, "Interim commentary.");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 2,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::new(
            None,
            ActivityKind::Command,
            "Ran tests",
            None,
            true,
        )],
    });
    session.push_message(MessageRole::Assistant, "First half of the answer.");
    session.push_message(MessageRole::Assistant, "Second half of the answer.");
    session.finish_active_turn(TurnStatus::Completed);
    session.messages[3].created_at = 100;
    session.turns.last_mut().unwrap().completed_at = Some(200);

    assert_eq!(assistant_response_footer_index(&session, 1), Some(3));
    assert_eq!(assistant_response_footer_index(&session, 3), Some(3));
    assert_eq!(assistant_response_footer(&session, 1), None);
    // The interim commentary hides behind the "Worked for X" fold, so copying
    // the message must skip it and combine only the trailing answer parts.
    assert_eq!(
        assistant_response_footer(&session, 3).as_deref(),
        Some("First half of the answer.\n\nSecond half of the answer.")
    );
    assert_eq!(assistant_response_footer_time(&session, 1), None);
    assert_eq!(assistant_response_footer_time(&session, 3), Some(200));
    assert!(
        session.messages[1..]
            .iter()
            .all(|message| message.turn_id == Some(turn_id))
    );
}

#[test]
fn response_footer_follows_trailing_tool_activity() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Inspect it");
    session.push_message(MessageRole::Assistant, "I’ll inspect the implementation.");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 2,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::new(
            None,
            ActivityKind::Command,
            "Searched the source",
            None,
            true,
        )],
    });
    session.finish_active_turn(TurnStatus::Interrupted);

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![
            Message(0),
            Message(1),
            TurnBlock(0),
            ResponseFooter(turn_id, 1),
        ]
    );
}

/// A blank part breaks the answer run the same way work does — the fold hides
/// the text before it, so the copied message must leave that text out too.
#[test]
fn assistant_response_footer_treats_a_blank_part_as_work() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.push_message(MessageRole::Assistant, "First text part.");
    session.push_message(MessageRole::Assistant, "  ");
    session.push_message(MessageRole::Assistant, "Final text part.");
    session.finish_active_turn(TurnStatus::Completed);

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![
            Message(0),
            TurnFold(turn_id, 0),
            Message(3),
            ResponseFooter(turn_id, 3),
        ]
    );
    assert_eq!(
        assistant_response_footer(&session, 3).as_deref(),
        Some("Final text part.")
    );
}

#[test]
fn running_assistant_response_withholds_its_footer() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    session.begin_turn("Keep going");
    session.push_message(MessageRole::Assistant, "Interim text.");

    assert_eq!(assistant_response_footer_index(&session, 1), None);
    assert_eq!(assistant_response_footer(&session, 1), None);
}

#[test]
fn unkeyed_assistant_message_keeps_a_standalone_footer() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    session
        .messages
        .push(Message::new(MessageRole::Assistant, "Standalone response."));
    session.messages[0].created_at = 300;

    assert_eq!(assistant_response_footer_index(&session, 0), Some(0));
    assert_eq!(
        assistant_response_footer(&session, 0).as_deref(),
        Some("Standalone response.")
    );
    assert_eq!(assistant_response_footer_time(&session, 0), Some(300));
}

#[test]
fn turn_fold_visibility_splice_preserves_surrounding_message_rows() {
    let turn_id = Uuid::new_v4();
    let collapsed = vec![
        Message(0),
        TurnFold(turn_id, 0),
        Message(2),
        ResponseFooter(turn_id, 2),
    ];
    let expanded = vec![
        Message(0),
        TurnFold(turn_id, 0),
        TurnBlock(0),
        Message(1),
        TurnBlock(1),
        Message(2),
        ResponseFooter(turn_id, 2),
    ];

    let expand_splice = transcript_row_splice(&collapsed, &expanded);
    assert_eq!(expand_splice, Some((2..2, 3)));
    assert_eq!(
        transcript_row_splice(&expanded, &collapsed),
        Some((2..5, 0))
    );
    assert_eq!(transcript_row_splice(&collapsed, &collapsed), None);
}

#[test]
fn running_turn_keeps_its_ordered_work_visible() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    let turn_id = session.begin_turn("Keep going");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: 1,
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Still thinking".into(),
                started_at_ms: 1_000,
                finished_at_ms: 2_000,
            },
            false,
        )],
    });
    session.push_message(MessageRole::Assistant, "Interim update");

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![Message(0), TurnBlock(0), Message(1)]
    );
}

#[test]
fn landing_banner_follows_the_response_but_precedes_the_next_turn() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn = session.begin_turn("First");
    let progress = crate::model::Message::new(MessageRole::System, "Landing");
    let id = progress.id;
    session.messages.push(progress);
    session.push_message(MessageRole::Assistant, "Done");
    session.finish_active_turn(TurnStatus::Completed);
    session.begin_turn("Next");
    let expected = [
        Message(0),
        Message(2),
        ResponseFooter(turn, 2),
        Message(1),
        Message(3),
    ];
    let rows = folded_transcript_rows_with_visibility(
        &session,
        &HashSet::new(),
        None,
        waku_client::persistence::ToolCallVisibility::ShowAll,
        Some(id),
    );
    assert_eq!(&rows[..5], &expected);

    session.messages[1].notice = Some(TranscriptNotice::Landed {
        base: "dev".into(),
        commits: Vec::new(),
        ahead: 1,
    });
    // A late history page can put the whole earlier turn after the receipt.
    session.messages.swap(0, 1);
    session.turns[0].started_at = 10;
    session.messages[0].created_at = 20;
    session.turns[1].started_at = 20;
    let rows = folded_transcript_row_kinds(&session, &HashSet::new(), None);
    assert_eq!(
        &rows[..5],
        &[
            Message(1),
            Message(2),
            ResponseFooter(turn, 2),
            Message(0),
            Message(3)
        ]
    );
}

#[test]
fn plain_settled_response_does_not_add_an_empty_work_fold() {
    let project_id = Uuid::new_v4();
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    let turn_id = session.begin_turn("Answer directly");
    session.push_message(MessageRole::Assistant, "The answer.");
    session.finish_active_turn(TurnStatus::Completed);

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![Message(0), Message(1), ResponseFooter(turn_id, 1)]
    );
}

#[test]
fn worked_duration_uses_readable_units() {
    assert_eq!(format_worked_duration(1), "1 second");
    assert_eq!(format_worked_duration(28), "28 seconds");
    assert_eq!(format_worked_duration(60), "1 minute");
    assert_eq!(format_worked_duration(88), "1 minute 28 seconds");
    assert_eq!(format_worked_duration(7_320), "2 hours 2 minutes");
}

#[test]
fn sidebar_time_labels_show_reply_age_during_a_live_turn() {
    use super::sidebar::{format_time_ago, session_time_label};

    assert_eq!(format_time_ago(0), "just now");
    assert_eq!(format_time_ago(59), "just now");
    assert_eq!(format_time_ago(300), "5m");
    assert_eq!(format_time_ago(7_200), "2h");
    assert_eq!(format_time_ago(420 * 86_400), "420d");

    // Never replied, nothing running: the row stays quiet.
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    assert_eq!(session_time_label(&session, 1_000, false), None);

    // A live turn keeps the reply age — the worktree icon sits beside it
    // rather than replacing it.
    session.begin_turn("go");
    session.status = SessionStatus::Working;
    session.turns[0].started_at = 100;
    session.last_reply_at = Some(40);
    assert_eq!(
        session_time_label(&session, 109, false).as_deref(),
        Some("1m")
    );

    // Settled again: still how long ago the agent last replied.
    session.finish_active_turn(TurnStatus::Completed);
    session.status = SessionStatus::Idle;
    session.last_reply_at = Some(500);
    assert_eq!(
        session_time_label(&session, 800, false).as_deref(),
        Some("5m")
    );

    // An Option hold or a group-local Option engagement swaps the relative
    // age for the reply's calendar date.
    assert_eq!(
        session_time_label(&session, 800, true).as_deref(),
        Some(super::sidebar::sidebar_short_date(500, 800).as_str())
    );
}

/// The time-label wake-up chain arms exactly one timer, aimed at the next
/// instant a visible label rolls over. Firing early leaves a stale label on
/// screen for a unit; firing often burns wake-ups an idle window shouldn't
/// pay — so the boundary math is pinned here.
#[test]
fn time_label_wakes_land_exactly_on_label_boundaries() {
    use super::next_time_label_change;

    // Nothing on the clock: no sessions, or only unstarted drafts.
    assert_eq!(next_time_label_change(&[], 1_000), None);
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    assert_eq!(
        next_time_label_change(std::slice::from_ref(&session), 1_000),
        None
    );

    // "just now" becomes "1m" sixty seconds after the reply.
    session.last_reply_at = Some(1_000);
    let sessions = [session];
    assert_eq!(next_time_label_change(&sessions, 1_030), Some(30));
    // "1m" → "2m" at the next minute multiple, not on a fixed cadence.
    assert_eq!(next_time_label_change(&sessions, 1_090), Some(30));
    // Hours-old labels wake hourly…
    assert_eq!(
        next_time_label_change(&sessions, 1_000 + 3 * 3_600 + 1_200),
        Some(2_400)
    );
    // …and day-old labels daily.
    assert_eq!(
        next_time_label_change(&sessions, 1_000 + 2 * 86_400 + 3_600),
        Some(82_800)
    );

    // The earliest boundary across sessions wins.
    let mut fresher = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    fresher.last_reply_at = Some(1_000 + 2 * 86_400 + 3_550);
    let sessions = [&sessions[0], &fresher]
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        next_time_label_change(&sessions, 1_000 + 2 * 86_400 + 3_600),
        Some(10)
    );

    // A live turn follows the same boundary math — the row shows the reply
    // age, so there is no per-second counter to feed.
    let mut busy = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    busy.begin_turn("go");
    busy.status = SessionStatus::Working;
    busy.last_reply_at = Some(1_000);
    let sessions = [busy];
    assert_eq!(next_time_label_change(&sessions, 1_030), Some(30));
}

#[test]
fn unreplied_sidebar_tasks_wake_at_elapsed_day_boundaries() {
    use super::next_time_label_change;

    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("go");
    session.last_reply_at = None;
    session.created_at = 1_000;
    let sessions = [session];
    assert_eq!(next_time_label_change(&sessions, 1_000 + 86_399), Some(1));
    assert_eq!(
        next_time_label_change(&sessions, 1_000 + 86_400),
        Some(86_400)
    );
    assert_eq!(next_time_label_change(&sessions, 1_000 + 30 * 86_400), None);
}

#[test]
fn working_elapsed_stays_compact() {
    assert_eq!(format_working_elapsed(0), "0s");
    assert_eq!(format_working_elapsed(9), "9s");
    assert_eq!(format_working_elapsed(59), "59s");
    assert_eq!(format_working_elapsed(60), "1m");
    assert_eq!(format_working_elapsed(65), "1m 5s");
    assert_eq!(format_working_elapsed(3_600), "1h");
    assert_eq!(format_working_elapsed(3_720), "1h 2m");
}

#[test]
fn working_indicator_waits_for_acceptance_and_preserves_preparation() {
    use super::SubmissionStage;
    use super::transcript::working_indicator_label;

    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("Build it");
    session.status = SessionStatus::Connecting;
    session.turns.last_mut().unwrap().started_at = 10;
    for (stage, label) in [
        (SubmissionStage::Workspace, tr!("routing.workspace")),
        (SubmissionStage::Checkpoint, tr!("routing.checkpoint")),
        (SubmissionStage::Routing, tr!("routing.in_progress")),
        (SubmissionStage::Starting, tr!("composer.starting_agent")),
    ] {
        assert_eq!(
            working_indicator_label(Some(&session), Some(stage), 100),
            label
        );
    }
    assert_eq!(
        working_indicator_label(Some(&session), None, 100),
        tr!("transcript.sending_prompt")
    );
    // A connected transport can still be waiting for provider acceptance.
    session.status = SessionStatus::Working;
    assert_eq!(
        working_indicator_label(Some(&session), None, 100),
        tr!("transcript.sending_prompt")
    );
    session.mark_active_turn_provider_started();
    session.turns.last_mut().unwrap().provider_started_at = Some(100);
    assert_eq!(
        working_indicator_label(Some(&session), Some(SubmissionStage::Starting), 102),
        tr!(
            "transcript.working_for",
            duration = format_working_elapsed(2)
        )
    );
    session.status = SessionStatus::Background;
    assert_eq!(
        working_indicator_label(Some(&session), None, 102),
        tr!("transcript.waiting_background")
    );
    session.status = SessionStatus::Idle;
    session.finish_active_turn(TurnStatus::Completed);
    session.turns.last_mut().unwrap().completed_at = Some(105);
    assert_eq!(
        working_indicator_label(Some(&session), None, 200),
        tr!(
            "transcript.working_for",
            duration = format_working_elapsed(5)
        )
    );
    assert_eq!(
        super::transcript::turn_fold_label(&session, session.turns.last().unwrap().id, 0),
        tr!(
            "transcript.worked_for",
            duration = format_worked_duration(5)
        )
    );
    // History without an acceptance time retains its previous duration.
    session.turns.last_mut().unwrap().provider_started_at = None;
    assert_eq!(
        working_indicator_label(Some(&session), None, 200),
        tr!(
            "transcript.working_for",
            duration = format_working_elapsed(95)
        )
    );
}

/// The working indicator is on screen for the whole live turn: from before
/// the first chunk, below streamed content once chunks arrive, through the
/// permission pause — and gone the moment the session stops being busy.
#[test]
fn a_busy_turn_pins_the_working_indicator_after_the_last_row() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.status = SessionStatus::Working;

    // No chunks yet: the indicator alone follows the prompt.
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![Message(0), WorkingIndicator]
    );

    // Streamed content pushes it down, never off.
    session.push_message(MessageRole::Assistant, "Starting on it.");
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![Message(0), Message(1), WorkingIndicator]
    );

    // A pending permission keeps the turn — and the indicator — alive.
    session.status = SessionStatus::Waiting;
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![Message(0), Message(1), WorkingIndicator]
    );

    // A driver error can fail the session while its last turn is still
    // marked running. Busy-ness is the only input that moved, so the
    // fingerprint must move with it or the stale indicator lingers.
    session.status = SessionStatus::Working;
    let busy_fingerprint = transcript_rows_fingerprint(&session, &HashSet::new(), None);
    session.status = SessionStatus::Failed;
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![Message(0), Message(1)]
    );
    assert_ne!(
        transcript_rows_fingerprint(&session, &HashSet::new(), None),
        busy_fingerprint,
        "dropping the busy status changed the rows but not the fingerprint"
    );

    // A settled turn swaps the indicator for its final transcript shape.
    session.status = SessionStatus::Working;
    session.finish_active_turn(TurnStatus::Completed);
    session.status = SessionStatus::Idle;
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![Message(0), Message(1), ResponseFooter(turn_id, 1)]
    );
}

/// Leaving a busy session while the live turn is on screen parks a
/// tail-while-busy position: reselecting it rejoins the stream while the
/// session still works, and falls back to the parked spot once it settles.
#[test]
fn a_parked_position_tails_only_while_the_session_still_works() {
    let offset = ListOffset {
        item_ix: 4,
        offset_in_item: px(12.0),
    };
    let watching = TranscriptScrollPosition {
        offset,
        tail_while_busy: true,
        entry_id: None,
    };
    assert!(matches!(
        transcript_position_landing(watching, true),
        TranscriptLanding::Tail
    ));
    assert!(matches!(
        transcript_position_landing(watching, false),
        TranscriptLanding::Position(stored)
            if stored.item_ix == offset.item_ix
                && stored.offset_in_item == offset.offset_in_item
    ));

    // An ordinary reading spot restores verbatim either way.
    let reading = TranscriptScrollPosition {
        offset,
        tail_while_busy: false,
        entry_id: None,
    };
    for busy in [true, false] {
        assert!(matches!(
            transcript_position_landing(reading, busy),
            TranscriptLanding::Position(stored)
                if stored.item_ix == offset.item_ix
                    && stored.offset_in_item == offset.offset_in_item
        ));
    }
}

/// A settled turn whose checkpoint capture is still queued or in flight
/// shows its changed-files card pending: inside the footer row when the turn
/// has one, as its own row when it does not. The flag lives in the capture
/// queues rather than the session, so the fingerprint has to carry it or the
/// card would appear and fill in a fold late.
#[test]
fn a_pending_checkpoint_shows_a_pending_card_after_the_settled_turn() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.push_message(MessageRole::Assistant, "Done.");
    session.finish_active_turn(TurnStatus::Completed);
    session.status = SessionStatus::Idle;

    // A footer turn hosts the pending card inside its footer row, so the
    // rows hold still — only the fingerprint moves.
    let settled = vec![Message(0), Message(1), ResponseFooter(turn_id, 1)];
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        settled
    );
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), Some(turn_id)),
        settled
    );
    assert_ne!(
        transcript_rows_fingerprint(&session, &HashSet::new(), Some(turn_id)),
        transcript_rows_fingerprint(&session, &HashSet::new(), None),
        "the pending turn moved the footer's content but not the fingerprint"
    );

    // A turn without a footer — tool activity but no copyable answer — gets
    // the standalone pending card after its fold.
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let turn_id = session.begin_turn("Build it");
    session.transcript_blocks.push(TranscriptBlock {
        after_message: session.messages.len(),
        turn_id: Some(turn_id),
        activities: vec![ActivityItem::from_reasoning(
            ReasoningBlock {
                content: "Inspecting the project".into(),
                started_at_ms: 1_000,
                finished_at_ms: 2_000,
            },
            true,
        )],
    });
    session.finish_active_turn(TurnStatus::Completed);
    session.status = SessionStatus::Idle;

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![Message(0), TurnFold(turn_id, 0)]
    );
    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), Some(turn_id)),
        vec![Message(0), TurnFold(turn_id, 0), ChangedFiles(turn_id)]
    );
}

/// `retain_fading_working_indicator` holds the settled turn's indicator row
/// for one 300ms fade: the same session must have shown it, a fresh live
/// turn or a session switch ends it, and once retired it must not re-arm —
/// that last transition regressed once and looped the fade forever.
#[test]
fn the_working_indicator_fades_out_once_then_retires() {
    let session_id = Uuid::new_v4();
    let turn_id = Uuid::new_v4();
    let armed_at = Instant::now();

    // The settle dropped the indicator the same session was showing: the
    // fade arms and the row stays.
    let mut settled_rows = vec![Message(0)];
    let fade = retain_fading_working_indicator(
        &mut settled_rows,
        Some(session_id),
        Some(turn_id),
        Some(session_id),
        None,
        armed_at,
    )
    .expect("the settle transition arms the fade");
    assert_eq!(settled_rows, vec![Message(0), WorkingIndicator]);
    assert_eq!(fade.turn_id, turn_id);
    assert!(!fade.removal_scheduled);

    // Mid-fade refolds keep the ghost row until the window closes.
    let mut mid_fade = vec![Message(0)];
    let kept = retain_fading_working_indicator(
        &mut mid_fade,
        Some(session_id),
        Some(turn_id),
        Some(session_id),
        Some(fade),
        armed_at + WORKING_INDICATOR_FADE_OUT / 2,
    );
    assert_eq!(kept, Some(fade));
    assert_eq!(mid_fade, vec![Message(0), WorkingIndicator]);

    // Past the window the row retires for real…
    let mut expired = vec![Message(0)];
    assert_eq!(
        retain_fading_working_indicator(
            &mut expired,
            Some(session_id),
            Some(turn_id),
            Some(session_id),
            Some(fade),
            armed_at + WORKING_INDICATOR_FADE_OUT,
        ),
        None,
    );
    assert_eq!(expired, vec![Message(0)]);

    // …and with the indicator marked retired, the next refold must not read
    // "same session, indicator dropped" and arm a second fade.
    let mut after_retire = vec![Message(0)];
    assert_eq!(
        retain_fading_working_indicator(
            &mut after_retire,
            Some(session_id),
            Some(turn_id),
            None,
            None,
            armed_at + WORKING_INDICATOR_FADE_OUT,
        ),
        None,
    );
    assert_eq!(after_retire, vec![Message(0)]);
}

#[test]
fn the_working_indicator_fade_does_not_follow_a_session_switch() {
    let busy_session = Uuid::new_v4();
    let other_session = Uuid::new_v4();
    let now = Instant::now();

    // The previous fold showed the indicator — but for another session.
    let mut rows = vec![Message(0)];
    assert_eq!(
        retain_fading_working_indicator(
            &mut rows,
            Some(other_session),
            Some(Uuid::new_v4()),
            Some(busy_session),
            None,
            now,
        ),
        None,
    );
    assert_eq!(rows, vec![Message(0)]);

    // A fade armed in one session is dropped, not kept, in another.
    let fade = WorkingIndicatorFade {
        session_id: busy_session,
        turn_id: Uuid::new_v4(),
        started: now,
        removal_scheduled: false,
    };
    let mut rows = vec![Message(0)];
    assert_eq!(
        retain_fading_working_indicator(
            &mut rows,
            Some(other_session),
            Some(Uuid::new_v4()),
            None,
            Some(fade),
            now,
        ),
        None,
    );
    assert_eq!(rows, vec![Message(0)]);
}

#[test]
fn a_new_turn_cancels_the_working_indicator_fade() {
    let session_id = Uuid::new_v4();
    let now = Instant::now();
    let fade = WorkingIndicatorFade {
        session_id,
        turn_id: Uuid::new_v4(),
        started: now,
        removal_scheduled: true,
    };
    // The fold has a live indicator again — the fade retires instead of
    // stacking a ghost row on the new turn's real one.
    let mut rows = vec![Message(0), WorkingIndicator];
    assert_eq!(
        retain_fading_working_indicator(
            &mut rows,
            Some(session_id),
            Some(Uuid::new_v4()),
            Some(session_id),
            Some(fade),
            now,
        ),
        None,
    );
    assert_eq!(rows, vec![Message(0), WorkingIndicator]);
}

/// `retain_fading_queued_card` holds a dispatched ticket's card row for one
/// fade window — same session only, no re-arm after it retires — so the
/// tail removal splices instead of resetting the scroll.
#[test]
fn the_queued_card_fades_out_once_then_retires() {
    let session_id = Uuid::new_v4();
    let armed_at = Instant::now();

    // Dispatch dropped the card the same session was showing: the fade
    // arms and the ghost row keeps its tail seat.
    let mut dispatched_rows = vec![Message(0)];
    let fade = retain_fading_queued_card(
        &mut dispatched_rows,
        Some(session_id),
        Some(session_id),
        None,
        armed_at,
    )
    .expect("dispatch arms the card's fade");
    assert_eq!(dispatched_rows, vec![Message(0), QueuedEmployee]);
    assert!(!fade.removal_scheduled);

    // A working indicator arriving with the dispatch stays below the ghost.
    let mut with_indicator = vec![Message(0), WorkingIndicator];
    let kept = retain_fading_queued_card(
        &mut with_indicator,
        Some(session_id),
        Some(session_id),
        Some(fade),
        armed_at + WORKING_INDICATOR_FADE_OUT / 2,
    );
    assert_eq!(kept, Some(fade));
    assert_eq!(
        with_indicator,
        vec![Message(0), QueuedEmployee, WorkingIndicator]
    );

    // Past the window the row retires for real, and with the card marked
    // gone the next refold cannot arm a second fade.
    let mut expired = vec![Message(0), WorkingIndicator];
    assert_eq!(
        retain_fading_queued_card(
            &mut expired,
            Some(session_id),
            Some(session_id),
            Some(fade),
            armed_at + WORKING_INDICATOR_FADE_OUT,
        ),
        None,
    );
    assert_eq!(expired, vec![Message(0), WorkingIndicator]);
    let mut after_retire = vec![Message(0), WorkingIndicator];
    assert_eq!(
        retain_fading_queued_card(
            &mut after_retire,
            Some(session_id),
            None,
            None,
            armed_at + WORKING_INDICATOR_FADE_OUT,
        ),
        None,
    );
    assert_eq!(after_retire, vec![Message(0), WorkingIndicator]);

    // The tail splice this exists for: removing the ghost is an exact edit,
    // never a list reset.
    assert_eq!(
        transcript_row_splice(&[Message(0), QueuedEmployee], &[Message(0)]),
        Some((1..2, 0)),
    );
}

#[test]
fn the_queued_card_fade_does_not_follow_a_session_switch() {
    let queued_session = Uuid::new_v4();
    let other_session = Uuid::new_v4();
    let now = Instant::now();

    // The previous fold showed the card — but for another session.
    let mut rows = vec![Message(0)];
    assert_eq!(
        retain_fading_queued_card(
            &mut rows,
            Some(other_session),
            Some(queued_session),
            None,
            now
        ),
        None,
    );
    assert_eq!(rows, vec![Message(0)]);

    // A fade armed in one session is dropped, not kept, in another.
    let fade = QueuedCardFade {
        session_id: queued_session,
        started: now,
        removal_scheduled: false,
    };
    let mut rows = vec![Message(0)];
    assert_eq!(
        retain_fading_queued_card(&mut rows, Some(other_session), None, Some(fade), now),
        None,
    );
    assert_eq!(rows, vec![Message(0)]);
}

#[test]
fn model_picker_highlight_wraps_at_both_ends() {
    // Nothing highlighted yet: down opens on the first row, up on the last.
    assert_eq!(next_picker_highlight(None, 3, "down"), Some(0));
    assert_eq!(next_picker_highlight(None, 3, "up"), Some(2));

    assert_eq!(next_picker_highlight(Some(0), 3, "down"), Some(1));
    assert_eq!(next_picker_highlight(Some(2), 3, "down"), Some(0));
    assert_eq!(next_picker_highlight(Some(0), 3, "up"), Some(2));

    // Keys the filter field owns must not move the cursor.
    assert_eq!(next_picker_highlight(Some(1), 3, "home"), None);
    assert_eq!(next_picker_highlight(Some(1), 3, "enter"), None);

    // An empty result list has nothing to land on.
    assert_eq!(next_picker_highlight(None, 0, "down"), None);
}

#[test]
fn model_picker_highlight_seeds_from_the_selected_model() {
    use super::model_picker::{PickerGranularity, picker_selected_row_index};

    let probes = [
        picker_probe(ProviderKind::Claude, "claude-a", &[], false),
        picker_probe(ProviderKind::Claude, "claude-b", &[], false),
        picker_probe(ProviderKind::Claude, "claude-c", &[], false),
    ];
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "",
        false,
        PickerGranularity::Combos,
    );

    // The first arrow moves relative to the session's combo — the row the
    // reveal scrolled into view — rather than jumping to an end.
    let selection = (ProviderKind::Claude, "claude-b".to_owned(), None, false);
    let seed = picker_selected_row_index(Some(&selection), false, &rows);
    assert_eq!(seed, Some(1));
    assert_eq!(next_picker_highlight(seed, rows.len(), "down"), Some(2));
    assert_eq!(next_picker_highlight(seed, rows.len(), "up"), Some(0));

    // A combo the list does not contain — another provider's row — leaves
    // the cursor unseeded so the arrows open on an edge as before.
    let other = (ProviderKind::Codex, "claude-b".to_owned(), None, false);
    assert_eq!(picker_selected_row_index(Some(&other), false, &rows), None);
    assert_eq!(picker_selected_row_index(None, false, &rows), None);
}

#[test]
fn optimistic_auto_turn_stays_pending_until_provider_start() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.auto_route = true;
    session.model = Some("saved-model".into());
    session.begin_turn("First prompt");

    assert!(routing::pending_auto_route(&session));
    session.finish_active_turn(TurnStatus::Failed);
    assert!(routing::pending_auto_route(&session));

    session.begin_turn("Retry");
    session.mark_active_turn_provider_started();
    let reopened: AgentSession =
        serde_json::from_value(serde_json::to_value(&session).unwrap()).unwrap();
    assert!(!routing::pending_auto_route(&reopened));
}

#[test]
fn auto_route_seed_and_filter_follow_the_picker_row() {
    use super::model_picker::{PickerGranularity, picker_selected_row_index};
    use crate::model::ProviderModel;
    use crate::model::ProviderProbe;

    let probe = ProviderProbe {
        provider: ProviderKind::Codex,
        installed: true,
        path: Some(std::path::PathBuf::from("/bin/codex")),
        models: vec![ProviderModel::new("gpt-5.6-sol", "gpt-5.6-sol")],
        agent_presets: Vec::new(),
    };
    let probes = [probe];
    let is_auto = |row: &PickerRow| matches!(row, PickerRow::Policy(PolicyRowId::Auto));

    // Auto heads the unfiltered list when the draft may route, and the
    // routed selection seeds on it — never on a concrete model row.
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "",
        true,
        PickerGranularity::Combos,
    );
    assert!(is_auto(&rows[0]));
    assert_eq!(rows.len(), 2);
    assert_eq!(picker_selected_row_index(None, true, &rows), Some(0));

    // The same query rules as models: "auto" or "jev" keeps the row,
    // "sonnet" drops it.
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "aut",
        true,
        PickerGranularity::Combos,
    );
    assert!(is_auto(&rows[0]));
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "jev",
        true,
        PickerGranularity::Combos,
    );
    assert!(is_auto(&rows[0]));
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "sonnet",
        true,
        PickerGranularity::Combos,
    );
    assert!(rows.iter().all(|row| !is_auto(row)));

    // Without the flag the list is only concrete models.
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "",
        false,
        PickerGranularity::Combos,
    );
    assert!(rows.iter().all(|row| !is_auto(row)));
}

#[test]
fn only_opencode_offers_an_explicit_reasoning_default_reset() {
    for provider in ProviderKind::ALL {
        assert_eq!(
            supports_reasoning_default_reset(provider),
            matches!(provider, ProviderKind::OpenCode),
            "{provider:?} should{} offer the Default row",
            if matches!(provider, ProviderKind::OpenCode) {
                ""
            } else {
                " not"
            }
        );
    }
}

#[test]
fn route_class_rows_lead_with_no_override_then_providers_then_models() {
    use super::model_picker::{PickerGranularity, PickerRowSpec};
    use crate::model::{ProviderModel, ProviderProbe};

    let probe = ProviderProbe {
        provider: ProviderKind::Claude,
        installed: true,
        path: Some(std::path::PathBuf::from("/bin/claude")),
        models: vec![ProviderModel::new("claude-sonnet-5", "Claude Sonnet 5")],
        agent_presets: Vec::new(),
    };
    // The class picker's spec: "No override" leads, each provider's own
    // default heads its block, combos name model + effort.
    let kinds = |query: &str| {
        picker_rows(
            &[probe.clone()],
            &PickerRowSpec {
                leading: &[PolicyRowId::NoOverride],
                provider_defaults: true,
                granularity: PickerGranularity::Efforts,
                favorites: &[],
                pinned: &[],
                recents: &[],
                disabled_providers: &[],
                locked_provider: None,
                normalized_query: query,
            },
        )
        .iter()
        .map(|row| match row {
            PickerRow::Policy(PolicyRowId::NoOverride) => "no-override".to_owned(),
            PickerRow::ProviderDefault(provider) => provider.id().to_owned(),
            PickerRow::Combo(row) => format!("{}:{}", row.provider.id(), row.model.id),
            PickerRow::Policy(PolicyRowId::Auto | PolicyRowId::AutoFavorite(_)) => {
                unreachable!("the class spec offers no auto")
            }
        })
        .collect::<Vec<_>>()
    };

    // The unmapped route leads, then the provider's own default and its
    // catalog models.
    assert_eq!(
        kinds(""),
        ["no-override", "claude", "claude:claude-sonnet-5"]
    );

    // The same token rule as the model picker: "claude" keeps the provider's
    // rows and drops the unmapped lead.
    assert_eq!(kinds("claude"), ["claude", "claude:claude-sonnet-5"]);
    assert_eq!(kinds("sonnet"), ["claude:claude-sonnet-5"]);
}

#[test]
fn settings_search_filters_pages_for_arrow_cycling() {
    use super::SettingsPage;

    let pages = |query: &str| {
        visible_settings_pages(query, true, true, true, true, true, true)
            .map(|(page, ..)| page)
            .collect::<Vec<_>>()
    };

    // An empty query keeps every page in sidebar order, so the arrows cycle
    // the full navigation even before anything is typed.
    let mut all_pages = vec![
        SettingsPage::General,
        SettingsPage::Boss,
        SettingsPage::Appearance,
        SettingsPage::Keybindings,
    ];
    all_pages.extend([
        SettingsPage::Providers,
        SettingsPage::Skills,
        SettingsPage::Commands,
        SettingsPage::Terminal,
        SettingsPage::Git,
        SettingsPage::Usage,
        SettingsPage::Archived,
        SettingsPage::Daemon,
        SettingsPage::Friends,
        SettingsPage::ComputerUse,
        SettingsPage::Jev,
        SettingsPage::Integrations,
        SettingsPage::Experiments,
        SettingsPage::Diagnostics,
    ]);
    assert_eq!(pages(""), all_pages);

    // General joins through the local workspace accent's "theme" keyword.
    assert_eq!(
        pages("theme"),
        vec![SettingsPage::General, SettingsPage::Appearance]
    );
    assert_eq!(pages("skill"), vec![SettingsPage::Skills]);

    // A keyword shared across pages keeps them all reachable.
    let codex_pages = vec![
        SettingsPage::Providers,
        SettingsPage::Skills,
        SettingsPage::Usage,
        SettingsPage::ComputerUse,
    ];
    assert_eq!(pages("codex"), codex_pages);

    assert_eq!(pages("no such setting"), vec![]);
    // Git worktree management has an independent gate for navigation,
    // keyboard cycling, and keyword searches.
    for query in ["", "worktrees"] {
        assert!(
            !visible_settings_pages(query, true, true, true, true, false, true)
                .any(|(page, ..)| page == SettingsPage::Git)
        );
        assert!(
            visible_settings_pages(query, true, true, true, true, true, true)
                .any(|(page, ..)| page == SettingsPage::Git)
        );
    }
    for query in ["", "boss"] {
        assert!(
            !visible_settings_pages(query, true, true, true, true, true, false)
                .any(|(page, ..)| page == SettingsPage::Boss)
        );
        assert!(pages(query).contains(&SettingsPage::Boss));
    }
    // Friends is experimental: with the opt-in off its row leaves the
    // navigation and the cycle skips it.
    assert!(
        !visible_settings_pages("", true, false, true, true, true, true)
            .any(|(page, ..)| page == SettingsPage::Friends)
    );
    // Jev likewise leaves the navigation when no eval-backed experiment is
    // on — its gate is the union of those opt-ins, not one flag.
    assert!(
        !visible_settings_pages("", true, true, false, true, true, true)
            .any(|(page, ..)| page == SettingsPage::Jev)
    );
    // Integrations is experimental the same way.
    assert!(
        !visible_settings_pages("", true, true, true, false, true, true)
            .any(|(page, ..)| page == SettingsPage::Integrations)
    );
}

#[test]
fn archived_filter_matches_titles_and_projects() {
    let project_a = Uuid::new_v4();
    let project_b = Uuid::new_v4();
    let names: HashMap<Uuid, String> = [
        (project_a, "goddard".to_string()),
        (project_b, "waku".to_string()),
    ]
    .into_iter()
    .collect();

    let mut alpha = AgentSession::new(project_a, ProviderKind::Codex);
    alpha.title = "fix the sidebar".into();
    let mut beta = AgentSession::new(project_b, ProviderKind::Claude);
    beta.title = "usage chart".into();
    let sessions = vec![&alpha, &beta];

    // No query and no project filter keeps every row in the given order.
    assert_eq!(
        filter_archived_sessions(&sessions, &HashSet::new(), "", None, &names, None),
        vec![alpha.id, beta.id]
    );
    // Titles match a normalized query; the project name matches too.
    assert_eq!(
        filter_archived_sessions(&sessions, &HashSet::new(), "sidebar", None, &names, None),
        vec![alpha.id]
    );
    assert_eq!(
        filter_archived_sessions(&sessions, &HashSet::new(), "waku", None, &names, None),
        vec![beta.id]
    );
    // The project filter narrows before the query runs.
    assert_eq!(
        filter_archived_sessions(
            &sessions,
            &HashSet::new(),
            "",
            Some(project_a),
            &names,
            None
        ),
        vec![alpha.id]
    );
    assert_eq!(
        filter_archived_sessions(
            &sessions,
            &HashSet::new(),
            "sidebar",
            Some(project_b),
            &names,
            None
        ),
        Vec::<Uuid>::new()
    );
}

#[test]
fn archived_filter_excludes_boss_managed_sessions() {
    let project = Uuid::new_v4();
    let names: HashMap<Uuid, String> = [(project, "goddard".to_string())].into_iter().collect();
    let ordinary = AgentSession::new(project, ProviderKind::Codex);
    let managed = AgentSession::new(project, ProviderKind::Claude);
    let sessions = vec![&ordinary, &managed];
    let managed_sessions = HashSet::from([managed.id]);

    assert_eq!(
        filter_archived_sessions(&sessions, &managed_sessions, "", None, &names, None),
        vec![ordinary.id]
    );
}

/// A planning session skeleton, as `createPlan` stamps it into the merged
/// catalog.
fn planning_session(id: Uuid) -> AgentSession {
    let mut session = started_session(id);
    session.planning = Some(crate::model::SessionPlanning {
        plan_file: "plans/auth.md".into(),
        idea: "Auth".into(),
        label: waku_client::WireTranslation::new("boss.planning_label", []),
        finalized_at: None,
    });
    session
}

#[test]
fn plan_doc_content_gate_waits_for_real_text() {
    // The plan tab mounts only once a read returns real contents — a
    // missing fetch, an error, and a created-but-blank file all leave the
    // strip without it.
    let doc = |content: Option<Result<String, String>>| super::PlanDoc {
        path: "plans/test.md".into(),
        reviewed: None,
        displayed_reviewed: None,
        key: waku_client::DaemonKey::Local,
        revision: 0,
        requested: false,
        content,
    };
    assert!(!doc(None).has_content());
    assert!(!doc(Some(Err("no such file".into()))).has_content());
    assert!(!doc(Some(Ok(String::new()))).has_content());
    assert!(!doc(Some(Ok("  \n\t ".into()))).has_content());
    assert!(doc(Some(Ok("# Auth plan".into()))).has_content());
}

#[test]
fn plan_doc_settles_per_state_and_retries_failures_on_events_not_frames() {
    // One read per (host, revision): issued or answered, the doc is
    // settled for that state. A landed failure stays settled for render
    // callers — re-arming on every frame was the plan preview's flicker —
    // while event callers get one bounded retry per received state.
    let doc =
        |revision: u64, requested: bool, content: Option<Result<String, String>>| super::PlanDoc {
            path: "plans/test.md".into(),
            reviewed: None,
            displayed_reviewed: None,
            key: waku_client::DaemonKey::Local,
            revision,
            requested,
            content,
        };
    let local = waku_client::DaemonKey::Local;
    assert!(doc(3, true, None).settled(local, 3, true));
    assert!(doc(3, true, None).settled(local, 3, false));
    assert!(doc(3, false, Some(Ok("# Plan".into()))).settled(local, 3, true));
    assert!(doc(3, false, Some(Err("gone".into()))).settled(local, 3, false));
    assert!(!doc(3, false, Some(Err("gone".into()))).settled(local, 3, true));
    // A newer Boss state — or a different host's — re-arms the read.
    assert!(!doc(3, false, Some(Ok("# Plan".into()))).settled(local, 4, false));
    assert!(!doc(3, false, Some(Ok("# Plan".into()))).settled(
        waku_client::DaemonKey::Remote(Uuid::new_v4()),
        3,
        false
    ));
}

#[test]
fn plan_doc_host_follows_the_state_listing_the_plan() {
    // `session_owner` resolves an unclaimed remote session to Local —
    // reads must follow the Boss document that actually lists the plan,
    // or two callers ping-pong the doc between hosts' revisions.
    use super::right_panel::plan_doc_host;
    let session_id = Uuid::new_v4();
    let remote = waku_client::DaemonKey::Remote(Uuid::new_v4());
    let plan = waku_client::boss::BossPlan {
        approved_revisions: Vec::new(),
        id: Uuid::new_v4(),
        session_id,
        plan_file: "plans/auth.md".into(),
        idea: "Auth".into(),
        finalized_at: None,
        items: Vec::new(),
        outcome: None,
        history: Vec::new(),
    };
    let mut remote_state = boss_state(None, Vec::new());
    remote_state.planning.push(plan.clone());
    let states = HashMap::from([
        (waku_client::DaemonKey::Local, boss_state(None, Vec::new())),
        (remote, remote_state),
    ]);
    // A caller guessing Local is redirected to the host listing the plan.
    assert_eq!(
        plan_doc_host(&states, waku_client::DaemonKey::Local, session_id),
        remote
    );
    assert_eq!(plan_doc_host(&states, remote, session_id), remote);
    // No state lists the plan yet — the caller's own key stands.
    let states = HashMap::from([(waku_client::DaemonKey::Local, boss_state(None, Vec::new()))]);
    assert_eq!(
        plan_doc_host(&states, waku_client::DaemonKey::Local, session_id),
        waku_client::DaemonKey::Local
    );
}

#[test]
fn archive_gate_admits_planning_sessions() {
    // A planning session is an ordinary started task to the archive path:
    // the row menu and ⌘⇧A share this gate, and they set the same
    // `archived_at` the post-finalization grace sweep writes.
    let mut planning = planning_session(Uuid::new_v4());
    assert!(session_archivable(&planning, false));
    // Boss chats cannot enter any archive path, even when otherwise eligible.
    assert!(!session_archivable(&planning, true));

    // Archived is archived, whoever set it — the flag also keeps an
    // abandoned plan's row from resurrecting.
    planning.archived_at = Some(1);
    assert!(!session_archivable(&planning, false));
    planning.archived_at = None;

    // The gate's other exclusions still apply: side chats are delete-only
    // and an unstarted draft has nothing to archive.
    planning.side_chat_of = Some(Uuid::new_v4());
    assert!(!session_archivable(&planning, false));
    let draft = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    assert!(!session_archivable(&draft, false));
}

#[test]
fn archived_filter_matches_transcript_hits() {
    use crate::persistence::SessionMessageMatch;

    let project = Uuid::new_v4();
    let names: HashMap<Uuid, String> = [(project, "goddard".to_string())].into_iter().collect();

    let mut alpha = AgentSession::new(project, ProviderKind::Codex);
    alpha.title = "fix the sidebar".into();
    let mut beta = AgentSession::new(project, ProviderKind::Claude);
    beta.title = "usage chart".into();
    let sessions = vec![&alpha, &beta];

    // A transcript match surfaces a row whose title and project miss.
    let matches: HashMap<Uuid, SessionMessageMatch> = [(
        beta.id,
        SessionMessageMatch {
            session_id: beta.id,
            message_id: Uuid::new_v4(),
            source: MessageRole::User,
            snippet: "a needle in the transcript".into(),
            relevance: None,
            session_updated_at: None,
        },
    )]
    .into_iter()
    .collect();
    assert_eq!(
        filter_archived_sessions(
            &sessions,
            &HashSet::new(),
            "needle",
            None,
            &names,
            Some(&matches)
        ),
        vec![beta.id]
    );

    // The project filter still gates content matches.
    let other_project = Uuid::new_v4();
    assert_eq!(
        filter_archived_sessions(
            &sessions,
            &HashSet::new(),
            "needle",
            Some(other_project),
            &names,
            Some(&matches)
        ),
        Vec::<Uuid>::new()
    );
}

#[test]
fn undo_archive_restores_only_sessions_still_archived() {
    let project = Uuid::new_v4();
    let mut alpha = AgentSession::new(project, ProviderKind::Codex);
    alpha.archived_at = Some(1);
    // Never archived — already restored or never left.
    let beta = AgentSession::new(project, ProviderKind::Claude);
    let mut gamma = AgentSession::new(project, ProviderKind::OpenCode);
    gamma.archived_at = Some(2);
    let gone = Uuid::new_v4();
    let sessions = vec![alpha.clone(), beta.clone(), gamma.clone()];

    // Recorded order survives filtering: a batch undo selects the last
    // entry, the most recently archived member.
    assert_eq!(
        still_archived_sessions(&sessions, &[alpha.id, beta.id, gone, gamma.id]),
        vec![alpha.id, gamma.id]
    );
    assert!(still_archived_sessions(&sessions, &[beta.id, gone]).is_empty());
}

#[test]
fn computer_use_navigation_follows_the_experiment_opt_in() {
    use super::SettingsPage;

    assert!(SettingsPage::General.is_visible_in_navigation(false, false, false, false, true, true));
    assert!(
        !SettingsPage::ComputerUse.is_visible_in_navigation(false, false, false, false, true, true)
    );
    assert!(
        SettingsPage::ComputerUse.is_visible_in_navigation(true, false, false, false, true, true)
    );
    assert!(!SettingsPage::Jev.is_visible_in_navigation(false, false, false, false, true, true));
    assert!(SettingsPage::Jev.is_visible_in_navigation(false, false, true, false, true, true));
    assert!(
        !SettingsPage::Integrations
            .is_visible_in_navigation(false, false, false, false, true, true)
    );
    assert!(
        SettingsPage::Integrations.is_visible_in_navigation(false, false, false, true, true, true)
    );

    // The experiment flag also removes the page from search results.
    let pages = |query: &str, enabled: bool| {
        visible_settings_pages(query, enabled, true, true, true, true, true)
            .map(|(page, ..)| page)
            .collect::<Vec<_>>()
    };
    assert!(!pages("", false).contains(&SettingsPage::ComputerUse));
    assert!(pages("", true).contains(&SettingsPage::ComputerUse));
    assert!(!pages("codex", false).contains(&SettingsPage::ComputerUse));
    assert!(pages("codex", true).contains(&SettingsPage::ComputerUse));
}

#[test]
fn switched_off_providers_leave_the_picker_except_for_their_locked_session() {
    use super::model_picker::PickerGranularity;
    use crate::model::{FavoriteModel, ProviderModel, ProviderProbe};

    let probe = |provider: ProviderKind, model: &str| ProviderProbe {
        provider,
        installed: true,
        path: Some(std::path::PathBuf::from(format!("/bin/{}", provider.id()))),
        models: vec![ProviderModel::new(model, model)],
        agent_presets: Vec::new(),
    };
    let probes = [
        probe(ProviderKind::Claude, "claude-sonnet-5"),
        probe(ProviderKind::Codex, "gpt-5.6-sol"),
    ];
    let favorites = [FavoriteModel {
        provider: ProviderKind::Claude,
        model: "claude-sonnet-5".into(),
        effort: None,
        fast: false,
    }];
    let disabled = [ProviderKind::Claude];

    // The merged list offers only the provider left switched on — its star
    // or its search index cannot resurface the other one's rows.
    let rows = visible_picker_rows(
        &probes,
        &favorites,
        &[],
        &disabled,
        None,
        "",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(combo(&rows[0]).provider, ProviderKind::Codex);
    let rows = visible_picker_rows(
        &probes,
        &favorites,
        &[],
        &disabled,
        None,
        "claude",
        false,
        PickerGranularity::Combos,
    );
    assert!(rows.is_empty());

    // A session already locked to the provider keeps its models.
    let rows = visible_picker_rows(
        &probes,
        &favorites,
        &[],
        &disabled,
        Some(ProviderKind::Claude),
        "",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(combo(&rows[0]).provider, ProviderKind::Claude);
}

#[test]
fn model_picker_subtitle_deduplicates_the_provider_name() {
    use super::model_picker::model_picker_subtitle;

    assert_eq!(
        model_picker_subtitle(ProviderKind::DeepSeek, Some("DeepSeek")),
        "DeepSeek"
    );
    assert_eq!(
        model_picker_subtitle(ProviderKind::DeepSeek, Some("OpenAI")),
        "OpenAI · DeepSeek"
    );
}

/// The picker probes a catalog where `model` expands into its own (effort,
/// tier) rows: `efforts` advertises the ladder, `has_fast` the fast tier.
fn picker_probe(
    provider: ProviderKind,
    model: &str,
    efforts: &[&str],
    has_fast: bool,
) -> crate::model::ProviderProbe {
    use crate::model::{ProviderModel, ProviderModelOption, ProviderProbe};
    ProviderProbe {
        provider,
        installed: true,
        path: Some(std::path::PathBuf::from(format!("/bin/{}", provider.id()))),
        models: vec![ProviderModel {
            id: model.into(),
            name: model.into(),
            name_i18n: None,
            sub_provider: None,
            is_default: false,
            reasoning_efforts: efforts
                .iter()
                .map(|effort| ProviderModelOption::new(*effort, *effort))
                .collect(),
            default_reasoning_effort: None,
            service_tiers: has_fast
                .then(|| ProviderModelOption::new("fast", "Fast"))
                .into_iter()
                .collect(),
            default_service_tier: None,
            context_windows: Vec::new(),
            default_context_window: None,
        }],
        agent_presets: Vec::new(),
    }
}

/// A test's view of a combo row — panics on the other variants, which the
/// specs below only produce where the test explicitly checks them.
fn combo(row: &PickerRow) -> &super::model_picker::ModelPickerRow {
    match row {
        PickerRow::Combo(row) => row,
        _ => panic!("expected a combo row"),
    }
}

/// The composer's picker list for tests — the spec the composer passes,
/// minus the parked unstars most tests do not exercise.
#[allow(clippy::too_many_arguments)]
fn visible_picker_rows(
    probes: &[crate::model::ProviderProbe],
    favorites: &[crate::model::FavoriteModel],
    recents: &[crate::persistence::RecentModelUse],
    disabled: &[ProviderKind],
    locked: Option<ProviderKind>,
    normalized_query: &str,
    auto: bool,
    granularity: super::model_picker::PickerGranularity,
) -> Vec<PickerRow> {
    visible_picker_rows_with_pins(
        probes,
        favorites,
        &[],
        recents,
        disabled,
        locked,
        normalized_query,
        auto,
        granularity,
    )
}

/// The composer's picker list for tests — the spec the composer passes.
#[allow(clippy::too_many_arguments)]
fn visible_picker_rows_with_pins(
    probes: &[crate::model::ProviderProbe],
    favorites: &[crate::model::FavoriteModel],
    pinned: &[super::model_picker::PinnedUnfavorite],
    recents: &[crate::persistence::RecentModelUse],
    disabled: &[ProviderKind],
    locked: Option<ProviderKind>,
    normalized_query: &str,
    auto: bool,
    granularity: super::model_picker::PickerGranularity,
) -> Vec<PickerRow> {
    picker_rows(
        probes,
        &super::model_picker::PickerRowSpec {
            leading: if auto { &[PolicyRowId::Auto] } else { &[] },
            provider_defaults: false,
            granularity,
            favorites,
            pinned,
            recents,
            disabled_providers: disabled,
            locked_provider: locked,
            normalized_query,
        },
    )
}

#[test]
fn picker_rows_expand_models_into_effort_and_fast_combos() {
    use super::model_picker::PickerGranularity;

    let probes = [
        picker_probe(ProviderKind::Codex, "gpt", &["low", "high"], true),
        picker_probe(ProviderKind::Claude, "opus", &["max"], false),
        // A model with no effort metadata contributes exactly one row.
        picker_probe(ProviderKind::Cursor, "auto", &[], false),
    ];
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "",
        false,
        PickerGranularity::Combos,
    );

    assert_eq!(rows.len(), 6);
    // Provider order first (Claude before Codex in `ProviderKind::ALL`),
    // then a model's rows in ladder order, standard before fast.
    let combos: Vec<_> = rows
        .iter()
        .map(|row| (combo(row).effort.as_deref(), combo(row).fast))
        .collect();
    assert_eq!(
        combos,
        [
            (Some("max"), false),
            (Some("low"), false),
            (Some("low"), true),
            (Some("high"), false),
            (Some("high"), true),
            (None, false),
        ]
    );
    assert!(
        rows.iter().any(|row| {
            combo(row).provider == ProviderKind::Cursor && combo(row).effort.is_none()
        })
    );

    // Effort ids and the fast flag are searchable.
    let fast_rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "fast",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(fast_rows.len(), 2);
    assert!(fast_rows.iter().all(|row| combo(row).fast));
    let high_rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "high",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(high_rows.len(), 2);
}

#[test]
fn picker_structured_tokens_filter_on_row_fields() {
    use super::model_picker::PickerGranularity;

    let probes = [
        picker_probe(ProviderKind::Codex, "gpt", &["low", "high"], true),
        picker_probe(ProviderKind::Claude, "opus", &["max"], false),
        picker_probe(ProviderKind::Pi, "pi-model", &["high"], false),
    ];

    // provider: narrows to one provider's rows.
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "provider:codex",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(rows.len(), 4);
    assert!(
        rows.iter()
            .all(|row| combo(row).provider == ProviderKind::Codex)
    );

    // effort: matches the row's effort id exactly.
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "effort:high",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(rows.len(), 3);
    assert!(
        rows.iter()
            .all(|row| combo(row).effort.as_deref() == Some("high"))
    );

    // Tokens compose, and mix with free text.
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "provider:codex effort:high",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(rows.len(), 2);
    let rows = visible_picker_rows(
        &probes,
        &[],
        &[],
        &[],
        None,
        "provider:codex gpt",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(rows.len(), 4);

    // Unrecognized values and unknown keys match nothing.
    for query in ["provider:bogus", "effort:bogus", "tier:fast", "provider:"] {
        assert!(
            visible_picker_rows(
                &probes,
                &[],
                &[],
                &[],
                None,
                query,
                false,
                PickerGranularity::Combos
            )
            .is_empty(),
            "{query} should match nothing"
        );
    }
}

#[test]
fn picker_provider_query_toggles_the_provider_token() {
    use super::model_picker::picker_provider_query;

    assert_eq!(picker_provider_query("", "pi"), "provider:pi");
    assert_eq!(picker_provider_query("sonnet", "pi"), "sonnet provider:pi");
    assert_eq!(picker_provider_query("provider:pi", "pi"), "");
    assert_eq!(picker_provider_query("provider:pi sonnet", "pi"), "sonnet");
    assert_eq!(
        picker_provider_query("provider:claude sonnet", "pi"),
        "provider:pi sonnet"
    );
    // Stray provider tokens collapse rather than stacking.
    assert_eq!(
        picker_provider_query("provider:pi provider:claude sonnet", "pi"),
        "sonnet"
    );
}

#[test]
fn picker_query_annotations_wash_only_recognized_values() {
    use super::model_picker::picker_query_annotations;

    let probes = [picker_probe(ProviderKind::Codex, "gpt", &["high"], false)];
    let ranges = picker_query_annotations(
        "provider:pi effort:high provider:bogus effort:bogus foo:bar pi",
        &probes,
    );
    // Only the `pi` and `high` value spans resolve; unknown keys and
    // unrecognized values paint nothing.
    assert_eq!(ranges, vec![(9..11, true), (19..23, true)]);
}

#[test]
fn picker_rows_sort_favorites_then_recents_then_provider_and_name() {
    use super::model_picker::PickerGranularity;
    use crate::model::FavoriteModel;
    use crate::persistence::RecentModelUse;

    // One effort-less model per provider keeps the ordering readable.
    let probes = [
        picker_probe(ProviderKind::Claude, "opus", &[], false),
        picker_probe(ProviderKind::Codex, "gpt", &[], false),
        picker_probe(ProviderKind::Cursor, "auto", &[], false),
    ];
    let favorites = [
        FavoriteModel {
            provider: ProviderKind::Cursor,
            model: "auto".into(),
            effort: None,
            fast: false,
        },
        FavoriteModel {
            provider: ProviderKind::Claude,
            model: "opus".into(),
            effort: None,
            fast: false,
        },
    ];
    let recents = [RecentModelUse {
        provider: ProviderKind::Codex,
        model: "gpt".into(),
        effort: None,
        fast: false,
        used_at: 0,
    }];

    let rows = visible_picker_rows(
        &probes,
        &favorites,
        &recents,
        &[],
        None,
        "",
        false,
        PickerGranularity::Combos,
    );
    let order: Vec<ProviderKind> = rows.iter().map(|row| combo(row).provider).collect();
    // Favorites lead in their stored order, then the recent, then the rest.
    assert_eq!(
        order,
        [
            ProviderKind::Cursor,
            ProviderKind::Claude,
            ProviderKind::Codex
        ]
    );
    assert_eq!(combo(&rows[0]).favorite_index, Some(0));
    assert_eq!(combo(&rows[1]).favorite_index, Some(1));
    assert_eq!(combo(&rows[2]).recent_rank, Some(0));
}

#[test]
fn picker_rows_preserve_favorite_slots_across_catalog_changes() {
    use super::model_picker::{PickerGranularity, PinnedUnfavorite, favorite_chord_index};
    use crate::model::FavoriteModel;

    let original = picker_probe(ProviderKind::Codex, "saved-model", &["high"], true);
    let favorites = [
        FavoriteModel {
            provider: ProviderKind::Codex,
            model: "saved-model".into(),
            effort: Some("high".into()),
            fast: true,
        },
        FavoriteModel {
            provider: ProviderKind::Codex,
            model: "other-model".into(),
            effort: None,
            fast: false,
        },
    ];
    let mut missing = original.clone();
    missing.models.clear();
    let changed_traits = picker_probe(ProviderKind::Codex, "saved-model", &["low"], false);
    for probe in [&original, &missing, &changed_traits, &original] {
        let rows = visible_picker_rows(
            std::slice::from_ref(probe),
            &favorites,
            &[],
            &[],
            None,
            "",
            false,
            PickerGranularity::Combos,
        );
        for (index, favorite) in favorites.iter().enumerate() {
            let row = combo(&rows[index]);
            assert_eq!(row.model.id, favorite.model);
            assert_eq!(row.effort, favorite.effort);
            assert_eq!(row.fast, favorite.fast);
            assert_eq!(row.favorite_index, Some(index));
            assert_eq!(
                row.favorite_index.and_then(favorite_chord_index),
                Some(index)
            );
            assert_eq!(
                rows.iter()
                    .filter(|row| combo(row).favorite_index == Some(index))
                    .count(),
                1
            );
        }
    }

    // Missing rows still obey search and provider eligibility.
    let probes = [missing];
    let rows = visible_picker_rows(
        &probes,
        &favorites,
        &[],
        &[],
        None,
        "saved-model effort:high",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(combo(&rows[0]).favorite_index, Some(0));
    for (disabled, locked) in [
        (vec![ProviderKind::Codex], None),
        (vec![], Some(ProviderKind::Claude)),
    ] {
        assert!(
            visible_picker_rows(
                &probes,
                &favorites,
                &[],
                &disabled,
                locked,
                "",
                false,
                PickerGranularity::Combos,
            )
            .is_empty()
        );
    }

    // Unstarring a missing model frees its chord immediately, while its row
    // stays parked until the picker closes so it can be starred again.
    let pinned = [PinnedUnfavorite {
        favorite: favorites[0].clone(),
        position: 0,
        before_auto: false,
    }];
    let rows = visible_picker_rows_with_pins(
        &probes,
        &favorites[1..],
        &pinned,
        &[],
        &[],
        None,
        "",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(combo(&rows[0]).model.id, "saved-model");
    assert_eq!(combo(&rows[0]).favorite_index, None);
    assert_eq!(combo(&rows[0]).favorite_rank, Some(0));
    assert_eq!(combo(&rows[1]).favorite_index, Some(0));
    let rows = visible_picker_rows(
        &probes,
        &favorites[1..],
        &[],
        &[],
        None,
        "",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(combo(&rows[0]).model.id, "other-model");
}

#[test]
fn picker_rows_give_recency_to_the_fast_variant_last_started() {
    use super::model_picker::PickerGranularity;
    use crate::persistence::RecentModelUse;

    let probes = [picker_probe(ProviderKind::Codex, "gpt", &["high"], true)];
    // The stored entry says the last `gpt-high` run was on the fast tier, so
    // only that row may carry the rank — the standard twin sorts as unused.
    let recents = [RecentModelUse {
        provider: ProviderKind::Codex,
        model: "gpt".into(),
        effort: Some("high".into()),
        fast: true,
        used_at: 0,
    }];

    let rows = visible_picker_rows(
        &probes,
        &[],
        &recents,
        &[],
        None,
        "",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(rows.len(), 2);
    assert!(combo(&rows[0]).fast);
    assert_eq!(combo(&rows[0]).recent_rank, Some(0));
    assert_eq!(combo(&rows[1]).recent_rank, None);
}

#[test]
fn picker_rows_match_a_bare_legacy_favorite_to_the_default_effort_row() {
    use super::model_picker::PickerGranularity;
    use crate::model::FavoriteModel;

    let mut probe = picker_probe(ProviderKind::Codex, "gpt", &["low", "high"], true);
    probe.models[0].default_reasoning_effort = Some("high".into());
    let probes = [probe];
    // A favorite written before rows were combos carries no effort or tier:
    // it claims the model's default-effort row on the standard tier.
    let favorites = [FavoriteModel {
        provider: ProviderKind::Codex,
        model: "gpt".into(),
        effort: None,
        fast: false,
    }];

    let rows = visible_picker_rows(
        &probes,
        &favorites,
        &[],
        &[],
        None,
        "",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(rows.len(), 4);
    assert_eq!(combo(&rows[0]).favorite_index, Some(0));
    assert_eq!(combo(&rows[0]).effort.as_deref(), Some("high"));
    assert!(!combo(&rows[0]).fast);
    assert!(
        rows[1..]
            .iter()
            .all(|row| combo(row).favorite_index.is_none())
    );
}

#[test]
fn picker_rows_park_unstarred_selections_in_their_favorites_slot() {
    use super::model_picker::{PickerGranularity, PinnedUnfavorite};
    use crate::model::FavoriteModel;

    let probes = [
        picker_probe(ProviderKind::Claude, "claude-a", &[], false),
        picker_probe(ProviderKind::Claude, "claude-b", &[], false),
        picker_probe(ProviderKind::Claude, "claude-c", &[], false),
        picker_probe(ProviderKind::Claude, "claude-d", &[], false),
    ];
    let favorite = |model: &str| FavoriteModel {
        provider: ProviderKind::Claude,
        model: model.into(),
        effort: None,
        fast: false,
    };
    // B came off the middle of [A, B, C]: it leaves `favorite_models` so the
    // ⌘⌥ chords compact, but parks at its old slot until the picker hides.
    let favorites = [favorite("claude-a"), favorite("claude-c")];
    let pinned = [PinnedUnfavorite {
        favorite: favorite("claude-b"),
        position: 1,
        before_auto: false,
    }];

    let rows = visible_picker_rows_with_pins(
        &probes,
        &favorites,
        &pinned,
        &[],
        &[],
        None,
        "",
        false,
        PickerGranularity::Combos,
    );

    assert_eq!(
        rows.iter()
            .take(3)
            .map(|row| combo(row).model.id.as_str())
            .collect::<Vec<_>>(),
        ["claude-a", "claude-b", "claude-c"]
    );
    // The parked row reads unstarred — no star, no chord — while the
    // favorite after it claims the compacted index, and all three keep
    // their display slots.
    assert_eq!(combo(&rows[0]).favorite_index, Some(0));
    assert_eq!(combo(&rows[0]).favorite_rank, Some(0));
    assert_eq!(combo(&rows[1]).favorite_index, None);
    assert_eq!(combo(&rows[1]).favorite_rank, Some(1));
    assert_eq!(combo(&rows[2]).favorite_index, Some(1));
    assert_eq!(combo(&rows[2]).favorite_rank, Some(2));

    // Two stars off keeps both parked rows ordered — A and C hold their
    // original slots even though C left the array first.
    let favorites = [favorite("claude-b")];
    let pinned = [
        PinnedUnfavorite {
            favorite: favorite("claude-a"),
            position: 0,
            before_auto: false,
        },
        PinnedUnfavorite {
            favorite: favorite("claude-c"),
            position: 2,
            before_auto: false,
        },
    ];
    let rows = visible_picker_rows_with_pins(
        &probes,
        &favorites,
        &pinned,
        &[],
        &[],
        None,
        "",
        false,
        PickerGranularity::Combos,
    );
    assert_eq!(
        rows.iter()
            .take(3)
            .map(|row| combo(row).model.id.as_str())
            .collect::<Vec<_>>(),
        ["claude-a", "claude-b", "claude-c"]
    );
    assert!(combo(&rows[0]).favorite_index.is_none() && combo(&rows[2]).favorite_index.is_none());
    assert_eq!(combo(&rows[1]).favorite_index, Some(0));
    assert_eq!(combo(&rows[1]).favorite_rank, Some(1));
}

#[test]
fn auto_favorite_joins_the_saved_order_and_keeps_search_shortcuts() {
    use super::model_picker::{
        ModelPickerRow, PickerSection, picker_row_section, picker_selected_row_index,
        place_auto_favorite,
    };
    use crate::model::FavoriteModel;
    let favorite = |id: &str, index| {
        PickerRow::Combo(ModelPickerRow {
            provider: ProviderKind::Codex,
            model: crate::model::ProviderModel::new(id, id),
            effort: None,
            fast: false,
            favorite_index: Some(index),
            favorite_rank: Some(index),
            recent_rank: None,
        })
    };
    let mut rows = vec![
        PickerRow::Policy(PolicyRowId::Auto),
        favorite("a", 0),
        favorite("b", 1),
    ];
    place_auto_favorite(&mut rows, Some(1), &[]);
    assert!(matches!(
        rows[1],
        PickerRow::Policy(PolicyRowId::AutoFavorite(1))
    ));
    assert_eq!(picker_selected_row_index(None, true, &rows), Some(1));
    assert!(picker_row_section(&rows[1]) == PickerSection::Favorites);
    assert!(matches!(&rows[2], PickerRow::Combo(row) if row.favorite_index == Some(2)));
    // Filtering Auto out must leave each concrete favorite's shortcut stable.
    let mut filtered = vec![favorite("b", 1)];
    place_auto_favorite(&mut filtered, Some(1), &[]);
    assert_eq!(filtered.len(), 1);
    assert!(matches!(&filtered[0], PickerRow::Combo(row) if row.favorite_index == Some(2)));
    // Temporarily unstarred rows keep their side of Auto until the picker closes.
    let mut parked_row = favorite("b", 1);
    if let PickerRow::Combo(row) = &mut parked_row {
        row.favorite_index = None;
    }
    let mut parked = vec![
        PickerRow::Policy(PolicyRowId::Auto),
        favorite("a", 0),
        parked_row,
    ];
    let pins = [super::model_picker::PinnedUnfavorite {
        favorite: FavoriteModel {
            provider: ProviderKind::Codex,
            model: "b".into(),
            effort: None,
            fast: false,
        },
        position: 1,
        before_auto: true,
    }];
    place_auto_favorite(&mut parked, Some(1), &pins);
    assert!(matches!(
        parked[2],
        PickerRow::Policy(PolicyRowId::AutoFavorite(1))
    ));
    let mut unstarred = vec![PickerRow::Policy(PolicyRowId::Auto), favorite("a", 0)];
    place_auto_favorite(&mut unstarred, None, &[]);
    assert!(matches!(unstarred[0], PickerRow::Policy(PolicyRowId::Auto)));
}

#[test]
fn favorite_chords_follow_all_nine_favorites() {
    use super::model_picker::{favorite_chord_index, favorite_chord_target};
    for index in 0..9 {
        assert_eq!(favorite_chord_index(index), Some(index));
        assert_eq!(favorite_chord_target(index), Some(index));
    }
    assert_eq!(favorite_chord_index(9), None);
    assert_eq!(favorite_chord_target(9), None);
}

#[test]
fn normalize_model_combo_decodes_packed_alias_traits() {
    use super::model_picker::normalize_model_combo;

    // The folded catalog lists only the synthesized base; stored spellings
    // like `swe-2-high` survive from before the fold.
    let probes = [picker_probe(
        ProviderKind::Devin,
        "swe-2",
        &["low", "medium", "high", "max"],
        true,
    )];

    // A packed alias resolves to the base plus the effort its suffix names —
    // the combo `session_model_combo` would report for the same pick.
    assert_eq!(
        normalize_model_combo(&probes, ProviderKind::Devin, "swe-2-medium", None, false),
        ("swe-2".to_owned(), Some("medium".to_owned()), false)
    );
    assert_eq!(
        normalize_model_combo(&probes, ProviderKind::Devin, "swe-2-max", None, false),
        ("swe-2".to_owned(), Some("max".to_owned()), false)
    );
    // A stored effort wins over the suffix; a suffix fast tier turns it on.
    assert_eq!(
        normalize_model_combo(
            &probes,
            ProviderKind::Devin,
            "swe-2-medium-fast",
            Some("low".to_owned()),
            false,
        ),
        ("swe-2".to_owned(), Some("low".to_owned()), true)
    );
    // Unresolvable ids keep their stored spelling.
    assert_eq!(
        normalize_model_combo(&probes, ProviderKind::Devin, "swe-3", None, false),
        ("swe-3".to_owned(), None, false)
    );
    assert_eq!(
        normalize_model_combo(&probes, ProviderKind::Devin, "swe-2", None, false),
        ("swe-2".to_owned(), None, false)
    );
}

#[test]
fn the_picker_is_empty_only_once_detection_has_answered() {
    use super::model_picker::picker_has_no_providers;
    use crate::model::{ProviderModel, ProviderProbe};

    let probe = |provider: ProviderKind, installed: bool| ProviderProbe {
        provider,
        installed,
        path: installed.then(|| std::path::PathBuf::from(format!("/bin/{}", provider.id()))),
        models: vec![ProviderModel::new("model", "model")],
        agent_presets: Vec::new(),
    };
    // What every probe looks like before detection answers: seeded with a
    // fallback catalog and not yet installed.
    let undetected = [
        probe(ProviderKind::Claude, false),
        probe(ProviderKind::Codex, false),
    ];
    let detected = [
        probe(ProviderKind::Claude, true),
        probe(ProviderKind::Codex, false),
    ];

    // An unsettled first pass reads as "not known yet", so the composer keeps
    // showing the remembered model instead of flashing an empty state.
    assert!(!picker_has_no_providers(&undetected, &[], None, false));
    // Once it settles, the same probes really do mean nothing is installed.
    assert!(picker_has_no_providers(&undetected, &[], None, true));
    // One detected CLI is enough to keep the picker populated...
    assert!(!picker_has_no_providers(&detected, &[], None, true));
    // ...until it is switched off, which empties the picker just as surely as
    // never having been installed.
    assert!(picker_has_no_providers(
        &detected,
        &[ProviderKind::Claude],
        None,
        true
    ));
    // A session already locked to that provider keeps it, switched off or not.
    assert!(!picker_has_no_providers(
        &detected,
        &[ProviderKind::Claude],
        Some(ProviderKind::Claude),
        true
    ));
}

#[test]
fn project_picker_ranks_projects_by_their_newest_task() {
    let mut alpha = Project::from_path(std::path::PathBuf::from("/work/alpha"));
    alpha.created_at = 100;
    let mut beta = Project::from_path(std::path::PathBuf::from("/work/beta"));
    beta.created_at = 200;
    let mut gamma = Project::from_path(std::path::PathBuf::from("/work/gamma"));
    gamma.created_at = 300;

    let mut stale_beta_task = AgentSession::new(beta.id, ProviderKind::Codex);
    stale_beta_task.created_at = 500;
    let mut fresh_alpha_task = AgentSession::new(alpha.id, ProviderKind::Codex);
    fresh_alpha_task.created_at = 900;
    let mut older_alpha_task = AgentSession::new(alpha.id, ProviderKind::Codex);
    older_alpha_task.created_at = 400;
    let sessions = [stale_beta_task, fresh_alpha_task, older_alpha_task];

    // A project ranks by when a task was last created inside it; a project
    // that never held one falls back to when it was added.
    let mut projects = vec![alpha.clone(), beta.clone(), gamma.clone()];
    project_picker_order(&mut projects, &sessions, None, None);
    assert_eq!(
        projects
            .iter()
            .map(|project| project.id)
            .collect::<Vec<_>>(),
        vec![alpha.id, beta.id, gamma.id]
    );

    // The workspace's current project leads its tail regardless of
    // recency — the same treatment the branch picker gives the checked-out
    // row.
    let mut projects = vec![alpha.clone(), beta.clone(), gamma.clone()];
    project_picker_order(&mut projects, &[], Some(gamma.id), None);
    assert_eq!(
        projects
            .iter()
            .map(|project| project.id)
            .collect::<Vec<_>>(),
        vec![gamma.id, beta.id, alpha.id]
    );

    // Starred projects pin above everything, ranked among themselves by
    // recency; a starred subject takes its recency slot rather than
    // leading.
    beta.starred = true;
    gamma.starred = true;
    let mut projects = vec![alpha.clone(), beta.clone(), gamma.clone()];
    project_picker_order(&mut projects, &sessions, Some(gamma.id), None);
    assert_eq!(
        projects
            .iter()
            .map(|project| project.id)
            .collect::<Vec<_>>(),
        vec![beta.id, gamma.id, alpha.id]
    );
}

#[test]
fn new_task_project_picker_frequency_respects_stars_selection_and_recency_ties() {
    let mut starred = Project::from_path("/work/starred".into());
    starred.starred = true;
    let current = Project::from_path("/work/current".into());
    let frequent = Project::from_path("/work/frequent".into());
    let recent = Project::from_path("/work/recent".into());
    let mut frequent_task = AgentSession::new(frequent.id, ProviderKind::Codex);
    frequent_task.created_at = 100;
    let mut recent_task = AgentSession::new(recent.id, ProviderKind::Codex);
    recent_task.created_at = 200;
    let sessions = [frequent_task, recent_task];
    let scores = HashMap::from([(frequent.id, 10.0), (recent.id, 1.0)]);
    let mut projects = vec![
        recent.clone(),
        frequent.clone(),
        current.clone(),
        starred.clone(),
    ];
    project_picker_order(&mut projects, &sessions, Some(current.id), Some(&scores));
    assert_eq!(
        projects
            .iter()
            .map(|project| project.id)
            .collect::<Vec<_>>(),
        vec![starred.id, current.id, frequent.id, recent.id]
    );

    // Equal scores fall back to recency. Existing-task pickers ignore usage.
    let equal_scores = HashMap::from([(frequent.id, 1.0), (recent.id, 1.0)]);
    for usage in [Some(&equal_scores), None] {
        project_picker_order(&mut projects, &sessions, Some(current.id), usage);
        assert_eq!(
            projects
                .iter()
                .map(|project| project.id)
                .collect::<Vec<_>>(),
            vec![starred.id, current.id, recent.id, frequent.id]
        );
    }
}

#[test]
fn the_list_draws_only_installed_providers_the_settings_left_on() {
    use super::model_picker::picker_lists_provider;
    use crate::model::{ProviderModel, ProviderProbe};

    let probe = |provider: ProviderKind, installed: bool| ProviderProbe {
        provider,
        installed,
        path: installed.then(|| std::path::PathBuf::from(format!("/bin/{}", provider.id()))),
        models: vec![ProviderModel::new("model", "model")],
        agent_presets: Vec::new(),
    };
    let probes = [
        probe(ProviderKind::Claude, true),
        probe(ProviderKind::Codex, true),
        probe(ProviderKind::Cursor, false),
    ];

    // An undetected CLI and a switched-off provider both leave the rail
    // outright, rather than sitting in it dimmed.
    assert!(!picker_lists_provider(&probes, &[], None, ProviderKind::Cursor));
    assert!(!picker_lists_provider(
        &probes,
        &[ProviderKind::Claude],
        None,
        ProviderKind::Claude
    ));

    // A provider only the *current* session locks out stays listed: that is a
    // fact about this session, not about what the user configured.
    assert!(picker_lists_provider(
        &probes,
        &[],
        Some(ProviderKind::Codex),
        ProviderKind::Claude
    ));

    // ...and the locked session keeps its rows even once it is switched
    // off, since the picker is its only route to another model.
    assert!(picker_lists_provider(
        &probes,
        &[ProviderKind::Claude],
        Some(ProviderKind::Claude),
        ProviderKind::Claude
    ));
}

#[test]
fn type_to_focus_only_claims_printable_keystrokes() {
    use super::sessions::type_to_focus_text;
    use gpui::{Keystroke, Modifiers};

    let keystroke = |key: &str, key_char: Option<&str>, modifiers: Modifiers| Keystroke {
        key: key.into(),
        key_char: key_char.map(|text| text.to_owned()),
        modifiers,
    };

    // Plain and shifted or Option-composed characters carry their text.
    assert_eq!(
        type_to_focus_text(&keystroke("a", Some("a"), Modifiers::none())),
        Some("a")
    );
    assert_eq!(
        type_to_focus_text(&keystroke("a", Some("A"), Modifiers::shift())),
        Some("A")
    );
    assert_eq!(
        type_to_focus_text(&keystroke("3", Some("£"), Modifiers::alt())),
        Some("£")
    );
    assert_eq!(
        type_to_focus_text(&keystroke(
            "e",
            Some("€"),
            Modifiers::control() | Modifiers::alt()
        )),
        Some("€")
    );
    assert_eq!(
        type_to_focus_text(&keystroke("space", Some(" "), Modifiers::none())),
        Some(" ")
    );

    // Shortcut modifiers never reach the composer this way, even on
    // platforms that still report a key_char for them.
    for modifiers in [
        Modifiers::command(),
        Modifiers::control(),
        Modifiers::function(),
        Modifiers::command_shift(),
    ] {
        assert_eq!(
            type_to_focus_text(&keystroke("c", Some("c"), modifiers)),
            None,
            "{modifiers:?}"
        );
    }

    // Control characters and non-printing keys keep their widget meanings:
    // Tab moves focus, Enter activates, and the rest produce no text.
    assert_eq!(
        type_to_focus_text(&keystroke("enter", Some("\n"), Modifiers::none())),
        None
    );
    assert_eq!(
        type_to_focus_text(&keystroke("tab", Some("\t"), Modifiers::none())),
        None
    );
    assert_eq!(
        type_to_focus_text(&keystroke("escape", None, Modifiers::none())),
        None
    );
    assert_eq!(
        type_to_focus_text(&keystroke("backspace", None, Modifiers::none())),
        None
    );
    assert_eq!(
        type_to_focus_text(&keystroke("f5", None, Modifiers::none())),
        None
    );
}

#[test]
fn workspace_subject_follows_the_overlay_composer() {
    use uuid::Uuid;

    let project_a = Uuid::new_v4();
    let project_b = Uuid::new_v4();
    let mut selected = AgentSession::new(project_a, ProviderKind::Codex);
    selected
        .messages
        .push(Message::new(MessageRole::User, "selected task"));
    let selected_id = selected.id;
    let mut card = AgentSession::new(project_b, ProviderKind::Codex);
    card.messages
        .push(Message::new(MessageRole::User, "running task"));
    let card_id = card.id;
    let draft = AgentSession::new(project_b, ProviderKind::Codex);
    let draft_id = draft.id;
    let sessions = vec![selected, card, draft];

    // Overlay closed: the selection, exactly like before.
    assert_eq!(
        workspace_subject_for(
            false,
            None,
            Some(selected_id),
            Some(project_a),
            None,
            &sessions,
            |_| false,
        ),
        (Some(selected_id), Some(project_a))
    );

    // Armed card: the card's own session and project, not the selection's.
    assert_eq!(
        workspace_subject_for(
            true,
            Some(card_id),
            Some(selected_id),
            Some(project_a),
            Some(project_a),
            &sessions,
            |_| false,
        ),
        (Some(card_id), Some(project_b))
    );

    // Untargeted: the destination project and its unstarted draft.
    assert_eq!(
        workspace_subject_for(
            true,
            None,
            Some(selected_id),
            Some(project_a),
            Some(project_b),
            &sessions,
            |_| false,
        ),
        (Some(draft_id), Some(project_b))
    );

    // The destination's started task is not its draft; none exists.
    assert_eq!(
        workspace_subject_for(
            true,
            None,
            Some(selected_id),
            Some(project_a),
            Some(project_a),
            &sessions,
            |_| false,
        ),
        (None, Some(project_a))
    );

    // No destination project: no subject at all.
    assert_eq!(
        workspace_subject_for(
            true,
            None,
            Some(selected_id),
            Some(project_a),
            None,
            &sessions,
            |_| false,
        ),
        (None, None)
    );

    // The destination's only unstarted session being boss-owned — a queued
    // employee — leaves the subject empty rather than composing into it.
    let mut employee = AgentSession::new(project_b, ProviderKind::Codex);
    employee.boss_managed = true;
    let sessions = vec![employee];
    assert_eq!(
        workspace_subject_for(
            true,
            None,
            Some(selected_id),
            Some(project_a),
            Some(project_b),
            &sessions,
            |session| session.boss_managed,
        ),
        (None, Some(project_b))
    );
}

/// The quit/close gate counts only work quitting would abandon: idle and
/// failed sessions don't count, and neither does a session the app merely
/// watches on a friend's daemon or runs on a remote host.
#[test]
fn busy_close_counts_skip_idle_watched_and_remote_sessions() {
    let mut sessions = vec![
        AgentSession::new(Uuid::new_v4(), ProviderKind::Codex),
        AgentSession::new(Uuid::new_v4(), ProviderKind::Codex),
        AgentSession::new(Uuid::new_v4(), ProviderKind::Codex),
        AgentSession::new(Uuid::new_v4(), ProviderKind::Codex),
        AgentSession::new(Uuid::new_v4(), ProviderKind::Codex),
    ];
    sessions[1].status = SessionStatus::Working;
    sessions[2].status = SessionStatus::Waiting;
    sessions[3].status = SessionStatus::Failed;
    sessions[4].status = SessionStatus::Background;
    let watched = sessions[4].id;
    let remote = sessions[2].id;

    assert_eq!(
        busy_local_owned_session_count(&sessions, |id| id == watched, |id| id == remote),
        1
    );
    assert_eq!(
        busy_local_owned_session_count(&sessions[..1], |_| false, |_| false),
        0
    );
    assert_eq!(
        busy_local_owned_session_count(&sessions, |_| false, |_| true),
        0
    );
}

fn report_trigger(
    kind: crate::model::ReportTriggerKind,
    boundary: crate::model::ReportTriggerBoundary,
) -> crate::model::ReportTrigger {
    crate::model::ReportTrigger {
        event_id: Uuid::new_v4(),
        employee: Uuid::new_v4(),
        employee_name: "Dorothea".into(),
        job_title: "Deliverable annotations".into(),
        kind,
        boundary,
        reference_context: None,
    }
}

#[test]
fn an_opening_report_marker_sits_above_the_turn_it_woke() {
    use crate::model::{ReportTriggerBoundary, ReportTriggerKind};
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.status = SessionStatus::Idle;
    let turn_id = Uuid::new_v4();
    let report_id = Uuid::new_v4();
    assert!(session.adopt_submitted_prompt(
        "report",
        turn_id,
        report_id,
        Some(Uuid::new_v4()),
        true,
        Some(report_trigger(
            ReportTriggerKind::Finished,
            ReportTriggerBoundary::Opening
        ))
    ));

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![BossTrigger(report_id), WorkingIndicator]
    );
    assert_eq!(
        boss_trigger_group(&session, report_id)
            .iter()
            .map(|message| message.id)
            .collect::<Vec<_>>(),
        vec![report_id]
    );
}

/// A failed or interrupted turn keeps its marker: the row is bound to the
/// report message, not to the turn's outcome.
#[test]
fn an_interrupted_turn_keeps_its_trigger_marker() {
    use crate::model::{ReportTriggerBoundary, ReportTriggerKind};
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.status = SessionStatus::Idle;
    let turn_id = Uuid::new_v4();
    let report_id = Uuid::new_v4();
    session.adopt_submitted_prompt(
        "report",
        turn_id,
        report_id,
        Some(Uuid::new_v4()),
        true,
        Some(report_trigger(
            ReportTriggerKind::Blocker,
            ReportTriggerBoundary::Opening,
        )),
    );
    session.finish_active_turn(TurnStatus::Interrupted);
    session.status = SessionStatus::Idle;

    assert_eq!(
        folded_transcript_row_kinds(&session, &HashSet::new(), None),
        vec![BossTrigger(report_id)]
    );
}

#[test]
fn a_burst_of_opening_reports_collapses_into_one_marker() {
    use crate::model::{ReportTriggerBoundary, ReportTriggerKind};
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.status = SessionStatus::Idle;
    let turn_id = Uuid::new_v4();
    let first_id = Uuid::new_v4();
    session.adopt_submitted_prompt(
        "report one",
        turn_id,
        first_id,
        Some(Uuid::new_v4()),
        true,
        Some(report_trigger(
            ReportTriggerKind::Finished,
            ReportTriggerBoundary::Opening,
        )),
    );
    // A second opening record for the same turn — the batch the provider
    // consumed in one go — collapses behind the first marker.
    let second_id = session.push_hidden_user_message(
        "report two",
        Some(Uuid::new_v4()),
        Some(report_trigger(
            ReportTriggerKind::Finished,
            ReportTriggerBoundary::Opening,
        )),
    );

    let rows = folded_transcript_row_kinds(&session, &HashSet::new(), None);
    assert_eq!(rows, vec![BossTrigger(first_id), WorkingIndicator]);
    let group = boss_trigger_group(&session, first_id);
    assert_eq!(
        group.iter().map(|message| message.id).collect::<Vec<_>>(),
        vec![first_id, second_id]
    );
    let triggers = group
        .iter()
        .map(|message| message.report_trigger.clone().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(boss_trigger_burst_label(&triggers), "2 employees finished");
}

#[test]
fn finishing_reports_during_the_opening_turn_join_its_completion_burst() {
    use crate::model::{ReportTriggerBoundary, ReportTriggerKind};
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.status = SessionStatus::Idle;
    let turn_id = Uuid::new_v4();
    let opening_id = Uuid::new_v4();
    session.adopt_submitted_prompt(
        "first employee finished",
        turn_id,
        opening_id,
        Some(Uuid::new_v4()),
        true,
        Some(report_trigger(
            ReportTriggerKind::Finished,
            ReportTriggerBoundary::Opening,
        )),
    );
    // The first report has already started the Boss turn when the other
    // employees finish, so their notices are steers with the same turn id.
    session.push_message(MessageRole::Assistant, "Reviewing the first result.");
    let second_id = session.push_hidden_user_message(
        "second employee finished",
        Some(Uuid::new_v4()),
        Some(report_trigger(
            ReportTriggerKind::Finished,
            ReportTriggerBoundary::Steer,
        )),
    );
    let third_id = session.push_hidden_user_message(
        "third employee finished",
        Some(Uuid::new_v4()),
        Some(report_trigger(
            ReportTriggerKind::Finished,
            ReportTriggerBoundary::Steer,
        )),
    );

    let rows = folded_transcript_row_kinds(&session, &HashSet::new(), None);
    assert_eq!(
        rows,
        vec![BossTrigger(opening_id), Message(1), WorkingIndicator]
    );
    let group = boss_trigger_group(&session, opening_id);
    assert_eq!(
        group.iter().map(|message| message.id).collect::<Vec<_>>(),
        vec![opening_id, second_id, third_id]
    );
    let triggers = group
        .iter()
        .map(|message| message.report_trigger.clone().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(boss_trigger_burst_label(&triggers), "3 employees finished");
}

#[test]
fn adjacent_steer_reports_share_one_marker_until_output_separates() {
    use crate::model::{ReportTriggerBoundary, ReportTriggerKind};
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("Keep going");
    session.push_message(MessageRole::Assistant, "On it.");
    let first_steer = session.push_hidden_user_message(
        "blocker",
        Some(Uuid::new_v4()),
        Some(report_trigger(
            ReportTriggerKind::Blocker,
            ReportTriggerBoundary::Steer,
        )),
    );
    let second_steer = session.push_hidden_user_message(
        "finish",
        Some(Uuid::new_v4()),
        Some(report_trigger(
            ReportTriggerKind::Finished,
            ReportTriggerBoundary::Steer,
        )),
    );
    session.push_message(MessageRole::Assistant, "Acknowledged.");
    let third_steer = session.push_hidden_user_message(
        "late blocker",
        Some(Uuid::new_v4()),
        Some(report_trigger(
            ReportTriggerKind::Blocker,
            ReportTriggerBoundary::Steer,
        )),
    );

    let rows = folded_transcript_row_kinds(&session, &HashSet::new(), None);
    assert_eq!(
        rows,
        vec![
            Message(0),
            Message(1),
            BossTrigger(first_steer),
            Message(4),
            BossTrigger(third_steer)
        ]
    );
    // The adjacent pair groups together; the late report stands alone
    // because the boss's reply separated it.
    let group = boss_trigger_group(&session, first_steer);
    assert_eq!(
        group.iter().map(|message| message.id).collect::<Vec<_>>(),
        vec![first_steer, second_steer]
    );
    let solo = boss_trigger_group(&session, third_steer);
    assert_eq!(solo.len(), 1);
    let triggers = group
        .iter()
        .map(|message| message.report_trigger.clone().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        boss_trigger_burst_label(&triggers),
        "2 employee updates · 1 blocker"
    );
}

/// A finalized plan's handoff marker names the plan — its idea in the
/// label, the frozen document in the tooltip.
#[test]
fn a_plan_trigger_labels_the_finalized_design() {
    use crate::model::{ReportTriggerBoundary, ReportTriggerKind};
    let mut trigger = report_trigger(
        ReportTriggerKind::PlanFinalized,
        ReportTriggerBoundary::Opening,
    );
    trigger.employee_name = "Auth migration".into();
    trigger.job_title = "plans/auth.md".into();

    assert_eq!(
        boss_trigger_entry_label(&trigger, false),
        "Auth migration finalized its design"
    );
    assert_eq!(
        boss_trigger_entry_tooltip(&trigger, false),
        "Auth migration finalized its design · plans/auth.md"
    );

    let second = crate::model::ReportTrigger {
        employee: Uuid::new_v4(),
        employee_name: "Billing".into(),
        job_title: "plans/billing.md".into(),
        ..trigger.clone()
    };
    assert_eq!(
        boss_trigger_burst_label(&[trigger, second]),
        "2 plans finalized"
    );
}

/// A redelivered report — the same event landing twice — folds onto its
/// first landing instead of doubling the row's count.
#[test]
fn a_retried_report_dedupes_its_marker_entry() {
    use crate::model::{ReportTriggerBoundary, ReportTriggerKind};
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.status = SessionStatus::Idle;
    let turn_id = Uuid::new_v4();
    let first_id = Uuid::new_v4();
    let trigger = report_trigger(ReportTriggerKind::Finished, ReportTriggerBoundary::Opening);
    session.adopt_submitted_prompt(
        "report one",
        turn_id,
        first_id,
        Some(Uuid::new_v4()),
        true,
        Some(trigger.clone()),
    );
    let retry_id =
        session.push_hidden_user_message("report one", Some(Uuid::new_v4()), Some(trigger));

    assert_eq!(
        boss_trigger_group(&session, first_id)
            .iter()
            .map(|message| message.id)
            .collect::<Vec<_>>(),
        vec![first_id],
        "the retry's event id already lands in the group"
    );
    let _ = retry_id;
}

#[test]
fn pending_approval_is_a_bell_target_without_an_unread_completion() {
    let id = Uuid::new_v4();
    let mut session = started_session(id);
    session.status = SessionStatus::Waiting;
    let sessions = vec![session];
    let rows = vec![SidebarRow::Session(id)];
    for selected in [None, Some(id)] {
        assert_eq!(
            next_unread_completion(
                &sessions,
                &HashMap::new(),
                &HashMap::new(),
                &rows,
                selected,
                None,
                &HashSet::new(),
                None,
                None,
            ),
            if selected.is_none() {
                Some(UnreadTarget::Session(id))
            } else {
                None
            }
        );
    }
}

/// A compact detail-view snapshot carries control state, not the transcript.
/// Merging it must not skeletonize the resident session — that flips the
/// open task back to the loading facade and forces a full re-hydration on
/// every runtime attach and daemon reconnect.
#[test]
fn compact_task_view_snapshot_preserves_detail_and_merges_control_state() {
    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    existing.detail_loaded = true;
    existing.begin_turn("prompt");
    existing.push_message(MessageRole::Assistant, "answer");
    existing.status = SessionStatus::Working;
    existing.queued_messages.push(QueuedMessage::new("mine"));

    // The daemon's compact snapshot is a list projection plus the last turn
    // and the send queue: `detail_loaded` stays false and the transcript
    // fields are empty.
    let mut summary = existing.list_projection();
    assert!(!summary.detail_loaded && summary.messages.is_empty());
    let mut settled_turn = existing.turns.last().unwrap().clone();
    settled_turn.status = TurnStatus::Completed;
    summary.turns = vec![settled_turn];
    summary.queued_messages = vec![QueuedMessage::agent("daemon parked", None)];

    apply_compact_task_view_snapshot(&mut existing, &summary);

    assert!(existing.detail_loaded);
    assert_eq!(existing.messages.len(), 2);
    assert_eq!(existing.turns.last().unwrap().status, TurnStatus::Completed);
    assert!(
        existing
            .queued_messages
            .iter()
            .any(|queued| queued.is_agent_owned())
    );
    assert!(
        existing
            .queued_messages
            .iter()
            .any(|queued| !queued.is_agent_owned())
    );
}

#[test]
fn compact_task_view_snapshot_cannot_restore_a_retired_history() {
    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Claude);
    existing.detail_loaded = true;
    existing.begin_turn("retained");
    existing.finish_active_turn(TurnStatus::Completed);
    let mut old = existing.clone();
    old.begin_turn("removed by rewind");
    old.finish_active_turn(TurnStatus::Completed);
    let last = old.turns.last().unwrap().clone();
    let mut old = old.list_projection();
    old.turns = vec![last];
    existing.history_generation = 1;
    let before = serde_json::to_value(&existing).unwrap();
    apply_compact_task_view_snapshot(&mut existing, &old);
    assert_eq!(serde_json::to_value(&existing).unwrap(), before);
}

/// Live-daemon coverage for the inline employee approval cards: a real
/// `Waku` window connected to a minimal in-process daemon over the client
/// WebSocket, so the evidence covers the whole path — roster, painted
/// card, click, and the session-bound command that reaches the daemon.
mod live_employee_approvals {
    use crate::app::TranscriptRowKind;
    use super::super::{SessionRuntime, Waku};
    use super::*;
    use crate::model::{PendingPermission, PermissionOption, UserInputAnswer};
    use gpui::Focusable;
    use gpui::{Bounds, Entity, VisualTestContext, WindowBounds, WindowOptions, point, px, size};
    use parking_lot::Mutex;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use waku_client::{
        ClientMessage, Command, DaemonSettings, DaemonSupervisor, PROTOCOL_VERSION,
        ResponseOutcome, ResponsePayload, ServerMessage,
    };

    /// `Waku::new` writes app state under `GODDARD_DATA_DIR` and reads
    /// process-global settings; app-level tests serialize on this lock and
    /// point the variable at a scratch directory so a run can never touch
    /// the development data dir this session inherited.
    static APP_ENV: Mutex<()> = Mutex::new(());

    struct RecordedCommand {
        session_id: Uuid,
        runtime_id: Uuid,
        command: Command,
        model_at_execution: Option<String>,
        executed_prompt: bool,
    }

    /// The smallest daemon the desktop can live against: answers the
    /// catalog/settings/boss reads made during startup and hydration,
    /// records every session-scoped command so tests see exactly which
    /// runtime an answer landed on, and can push sequenced runtime events
    /// for reconnect-replay checks.
    type FakeResponseHook = dyn Fn(Uuid, &Command) -> Option<ResponseOutcome> + Send + Sync;

    struct FakeDaemon {
        address: String,
        commands: Arc<Mutex<Vec<RecordedCommand>>>,
        sockets: Arc<Mutex<Vec<Arc<Mutex<tungstenite::WebSocket<std::net::TcpStream>>>>>>,
        sessions: Arc<Mutex<Vec<AgentSession>>>,
        project: Project,
        boss: Arc<Mutex<waku_client::boss::BossState>>,
        response_hook: Arc<Mutex<Option<Arc<FakeResponseHook>>>>,
        reject_configured_prompts: Arc<AtomicBool>,
    }

    impl FakeDaemon {
        fn start(
            default_cwd: PathBuf,
            project: Project,
            sessions: Vec<AgentSession>,
            boss: waku_client::boss::BossState,
        ) -> Self {
            Self::start_with_task_views(default_cwd, project, sessions, boss, false)
        }

        fn start_with_task_views(
            default_cwd: PathBuf,
            project: Project,
            sessions: Vec<AgentSession>,
            boss: waku_client::boss::BossState,
            task_views_available: bool,
        ) -> Self {
            Self::start_with_capabilities(
                default_cwd,
                project,
                sessions,
                boss,
                task_views_available,
                false,
            )
        }

        fn start_with_capabilities(
            default_cwd: PathBuf,
            project: Project,
            sessions: Vec<AgentSession>,
            boss: waku_client::boss::BossState,
            task_views_available: bool,
            transcript_windows_available: bool,
        ) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let daemon = Self {
                address,
                commands: Arc::new(Mutex::new(Vec::new())),
                sockets: Arc::new(Mutex::new(Vec::new())),
                sessions: Arc::new(Mutex::new(sessions)),
                project,
                boss: Arc::new(Mutex::new(boss)),
                response_hook: Arc::new(Mutex::new(None)),
                reject_configured_prompts: Arc::new(AtomicBool::new(false)),
            };
            let commands = daemon.commands.clone();
            let sockets = daemon.sockets.clone();
            let sessions = daemon.sessions.clone();
            let project = daemon.project.clone();
            let boss = daemon.boss.clone();
            let response_hook = daemon.response_hook.clone();
            let reject_configured_prompts = daemon.reject_configured_prompts.clone();
            std::thread::Builder::new()
                .name("waku-test-fake-daemon".into())
                .spawn(move || {
                    for stream in listener.incoming() {
                        let Ok(stream) = stream else {
                            break;
                        };
                        let Ok(mut socket) = tungstenite::accept(stream) else {
                            continue;
                        };
                        // The accept above must finish its blocking read
                        // before the timeout exists, or a slow client
                        // handshake resets the connection.
                        socket
                            .get_mut()
                            .set_read_timeout(Some(Duration::from_millis(20)))
                            .ok();
                        let socket = Arc::new(Mutex::new(socket));
                        sockets.lock().push(socket.clone());
                        let commands = commands.clone();
                        let sockets = sockets.clone();
                        let sessions = sessions.clone();
                        let project = project.clone();
                        let boss = boss.clone();
                        let response_hook = response_hook.clone();
                        let reject_configured_prompts = reject_configured_prompts.clone();
                        let cwd = default_cwd.clone();
                        let connection = socket.clone();
                        std::thread::Builder::new()
                            .name("waku-test-fake-daemon-conn".into())
                            .spawn(move || {
                                loop {
                                    let read = connection.lock().read();
                                    let incoming = match read {
                                        Ok(tungstenite::Message::Text(text)) => text,
                                        Ok(tungstenite::Message::Close(_)) => break,
                                        Ok(_) => continue,
                                        Err(tungstenite::Error::Io(error))
                                            if matches!(
                                                error.kind(),
                                                std::io::ErrorKind::WouldBlock
                                                    | std::io::ErrorKind::TimedOut
                                            ) =>
                                        {
                                            continue;
                                        }
                                        Err(_) => break,
                                    };
                                    let Ok(message) =
                                        serde_json::from_str::<ClientMessage>(&incoming)
                                    else {
                                        continue;
                                    };
                                    let response = match message {
                                        ClientMessage::Hello { .. } => {
                                            Some(ServerMessage::Hello {
                                                protocol_version: PROTOCOL_VERSION,
                                                daemon_version: "test-daemon".into(),
                                                daemon_commit: None,
                                                agent_cli_available: false,
                                                task_views_available,
                                                transcript_windows_available,
                                                landing_queue_available: false,
                                                landing_receipts_available: task_views_available,
                                            })
                                        }
                                        ClientMessage::Request(request) => {
                                            let configured = matches!(&request.command, Command::PromptWithConfiguration { .. });
                                            let refused = configured && reject_configured_prompts.load(Ordering::Acquire);
                                            if !refused
                                                && let Command::PromptWithConfiguration { configuration, .. } = &request.command
                                                && let Some(session) = sessions.lock().iter_mut().find(|s| s.id == request.session_id)
                                            {
                                                session.model.clone_from(&configuration.options.model);
                                            }
                                            commands.lock().push(RecordedCommand {
                                                session_id: request.session_id,
                                                runtime_id: request.runtime_id,
                                                command: request.command.clone(),
                                                model_at_execution: sessions
                                                    .lock()
                                                    .iter()
                                                    .find(|session| session.id == request.session_id)
                                                    .and_then(|session| session.model.clone()),
                                                executed_prompt: !refused && matches!(&request.command,
                                                    Command::Prompt { .. } | Command::PromptWithConfiguration { .. }),
                                            });
                                            if request.request_id.is_nil() {
                                                None
                                            } else {
                                                let hook = response_hook.lock().clone();
                                                let outcome = hook
                                                    .and_then(|hook| hook(request.session_id, &request.command))
                                                    .unwrap_or_else(|| if refused {
                                                        ResponseOutcome::Error {
                                                            error: waku_client::RpcError::configuration_rejected("fixture rejected the selected settings"),
                                                        }
                                                    } else { ResponseOutcome::Ok {
                                                        payload: response_payload(
                                                            &request.command,
                                                            request.session_id,
                                                            &sessions,
                                                            &project,
                                                            &boss,
                                                            &cwd,
                                                        ),
                                                    } });
                                                Some(ServerMessage::Response {
                                                    request_id: request.request_id,
                                                    outcome,
                                                })
                                            }
                                        }
                                        _ => None,
                                    };
                                    if let Some(response) = response {
                                        let text = serde_json::to_string(&response).unwrap();
                                        if connection
                                            .lock()
                                            .send(tungstenite::Message::Text(text.into()))
                                            .is_err()
                                        {
                                            break;
                                        }
                                    }
                                }
                                sockets.lock().retain(|live| !Arc::ptr_eq(live, &socket));
                            })
                            .ok();
                    }
                })
                .ok();
            daemon
        }

        fn send_event(
            &self,
            session_id: Uuid,
            runtime_id: Uuid,
            sequence: u64,
            event: waku_client::WireDriverEvent,
        ) {
            let message = ServerMessage::Event(waku_client::SequencedEvent {
                session_id,
                runtime_id,
                epoch: Uuid::new_v4(),
                sequence,
                event,
            });
            let text = serde_json::to_string(&message).unwrap();
            for socket in self.sockets.lock().iter() {
                let _ = socket
                    .lock()
                    .send(tungstenite::Message::Text(text.clone().into()));
            }
        }

        /// Session-scoped commands one runtime received, in order.
        fn commands_for(&self, session_id: Uuid) -> Vec<Command> {
            self.commands
                .lock()
                .iter()
                .filter(|recorded| recorded.session_id == session_id)
                .map(|recorded| recorded.command.clone())
                .collect()
        }

        /// The approval commands only — catalog/hydration reads a session
        /// performs for its own bookkeeping never authorize anything.
        fn wire_responses(&self, session_id: Uuid) -> Vec<Command> {
            self.commands_for(session_id)
                .into_iter()
                .filter(|command| {
                    matches!(
                        command,
                        Command::Respond { .. }
                            | Command::RespondUserInput { .. }
                            | Command::ClarifyUserInput { .. }
                            | Command::CancelUserInput { .. }
                    )
                })
                .collect()
        }
    }

    fn task_window(session: &AgentSession) -> waku_protocol::transcript::TranscriptWindow {
        let mut header = session.clone();
        header.release_transcript();
        let entries: Vec<_> = session
            .messages
            .iter()
            .enumerate()
            .map(|(index, message)| {
                serde_json::json!({
                    "seq": index, "turnId": message.turn_id, "afterMessage": index, "revision": 1,
                    "data": {"kind": "message", "message": message, "payloads": []}
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "sessionId": session.id, "revision": 1, "sessionHeader": header,
            "messageCount": entries.len(), "entryCount": entries.len(), "entries": entries,
            "turns": session.turns, "queuedMessages": session.queued_messages
        }))
        .unwrap()
    }

    fn checked_submission(
        session: &AgentSession,
        runtime_id: Option<Uuid>,
        refresh: bool,
    ) -> ResponseOutcome {
        let mut header = session.clone();
        header.release_transcript();
        ResponseOutcome::Ok {
            payload: ResponsePayload::SubmissionState {
                runtime_id,
                header: Box::new(header),
                refresh: refresh.then(|| task_window(session)),
            },
        }
    }

    fn response_payload(
        command: &Command,
        session_id: Uuid,
        sessions: &Mutex<Vec<AgentSession>>,
        project: &Project,
        boss: &Mutex<waku_client::boss::BossState>,
        default_cwd: &PathBuf,
    ) -> ResponsePayload {
        match command {
            Command::ApplyOptions { options } => {
                if let Some(session) = sessions.lock().iter_mut().find(|s| s.id == session_id) {
                    session.model.clone_from(&options.model);
                }
                ResponsePayload::OptionsApplied { applied: true }
            }
            Command::GetSettings => ResponsePayload::Settings {
                settings: DaemonSettings {
                    boss_experiment_enabled: true,
                    ..Default::default()
                },
            },
            Command::LoadTaskState => ResponsePayload::TaskState {
                projects: vec![project.clone()],
                sessions: sessions
                    .lock()
                    .iter()
                    .map(AgentSession::list_projection)
                    .collect(),
                default_cwd: default_cwd.clone(),
                projectless_root: waku_client::projectless::workspace_root(),
            },
            Command::ReadTranscriptWindow { request } => {
                let sessions = sessions.lock();
                let Some(session) = sessions
                    .iter()
                    .find(|session| session.id == request.session_id)
                else {
                    return ResponsePayload::Ack;
                };
                ResponsePayload::TranscriptWindow {
                    window: task_window(session),
                }
            }
            Command::HydrateSession { session_id } => ResponsePayload::Session {
                session: sessions
                    .lock()
                    .iter()
                    .find(|session| session.id == *session_id)
                    .cloned(),
            },
            Command::GetFriends => ResponsePayload::Friends {
                state: Default::default(),
            },
            Command::GetPairing => ResponsePayload::Pairing {
                state: Default::default(),
            },
            Command::GetAutomations => ResponsePayload::Automations {
                state: Default::default(),
            },
            Command::Boss {
                operation: waku_client::boss::BossOperation::GetChatPage { .. }
                    | waku_client::boss::BossOperation::GetChatChanges { .. },
            } => ResponsePayload::Boss {
                result: waku_client::boss::BossResult::ChatPage {
                    state: boss.lock().clone(),
                    positions: vec![],
                    live: vec![],
                    reset: true,
                    cursor: waku_protocol::boss_chat::ChatCursor {
                        epoch: Uuid::nil(), generation: 0, revision: 0, first: None, has_more: false,
                    },
                },
            },
            Command::Boss {
                operation: waku_client::boss::BossOperation::ChatViewport { .. },
            } => ResponsePayload::Boss {
                result: waku_client::boss::BossResult::Saved,
            },
            Command::LoadSkills { .. } => ResponsePayload::SkillsCatalog {
                catalog: Default::default(),
            },
            _ => ResponsePayload::Ack,
        }
    }

    /// A windowed `Waku` on the fake daemon. Returns the root view plus a
    /// window context for frame-level assertions and input simulation.
    fn test_app(
        cx: &mut gpui::TestAppContext,
        supervisor: DaemonSupervisor,
    ) -> (Entity<Waku>, &'static mut VisualTestContext) {
        cx.update(|app| {
            // `run` installs these before any window opens; the test app
            // needs the same prelude with stubbed native hooks.
            waku_ui::host::install_host_platform(waku_ui::host::HostPlatform {
                increase_contrast: || false,
                reduce_transparency: || false,
                set_window_appearance: |_, _| {},
                configure_sidebar_material: |_, _, _, _| {},
            });
            crate::theme::init(app);
            crate::fonts::install(None, None, app);
            crate::platform::init_reduce_motion(app);
        });
        let window = cx.update(|app| {
            app.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(0.0), px(0.0)),
                        size: size(px(1280.0), px(800.0)),
                    })),
                    ..Default::default()
                },
                |window, cx| Waku::new(window, cx, supervisor),
            )
        });
        cx.run_until_parked();
        let window = futures::FutureExt::now_or_never(window)
            .expect("window opening stalled")
            .unwrap();
        let view = window.root(cx).unwrap();
        (view, VisualTestContext::from_window(*window, cx).into_mut())
    }

    /// Scratch data dir + env, held for the length of one test.
    fn isolated_env() -> (parking_lot::MutexGuard<'static, ()>, PathBuf) {
        let guard = APP_ENV.lock();
        let dir = std::env::temp_dir().join(format!("waku-approvals-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe {
            std::env::set_var("GODDARD_DATA_DIR", &dir);
            std::env::remove_var("GODDARD_DEV_STATE");
            std::env::remove_var("GODDARD_DAEMON_ADDRESS");
            std::env::remove_var("GODDARD_DAEMON_BIND");
            std::env::remove_var("GODDARD_APP_EXECUTABLE");
        }
        (guard, dir)
    }

    #[gpui::test]
    fn new_task_project_switch_restores_each_projects_last_workspace(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, dir) = isolated_env();
        let local = Project::from_path(dir.join("local"));
        let isolated = Project::from_path(dir.join("isolated"));
        let mut draft = AgentSession::new(local.id, ProviderKind::Codex);
        draft.runtime_mode = RuntimeMode::Auto;
        let daemon = FakeDaemon::start(
            dir,
            local.clone(),
            vec![draft.clone()],
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, window, cx| {
            waku.state.projects = vec![local.clone(), isolated.clone()];
            waku.state.sessions = vec![draft.clone()];
            waku.state.selected_session = Some(draft.id);
            waku.state.selected_project = Some(local.id);
            waku.state.default_workspace = waku_client::persistence::DefaultWorkspace::LastUsed;
            let worktree = SessionWorkspace::NewWorktree {
                base_branch: Some("develop".into()),
            };
            waku.state
                .remember_workspace(local.id, &SessionWorkspace::Local);
            waku.state.remember_workspace(isolated.id, &worktree);
            waku.state
                .remember_project_runtime_mode(local.id, RuntimeMode::Ask);
            waku.state
                .remember_project_runtime_mode(isolated.id, RuntimeMode::AutoAcceptEdits);

            waku.select_project_from_composer(isolated.id, window, cx);
            assert_eq!(
                waku.workspace_subject(),
                (Some(draft.id), Some(isolated.id))
            );
            assert_eq!(waku.workspace_subject_workspace(), Some(worktree.clone()));
            assert_eq!(
                waku.composer_session().unwrap().runtime_mode,
                RuntimeMode::AutoAcceptEdits
            );
            waku.select_project_from_composer(local.id, window, cx);
            assert_eq!(
                waku.workspace_subject_workspace(),
                Some(SessionWorkspace::Local)
            );
            assert_eq!(
                waku.composer_session().unwrap().runtime_mode,
                RuntimeMode::Ask
            );
            waku.select_project_from_composer(isolated.id, window, cx);

            // Exploring a different option without starting the task leaves
            // the project's last-used workspace intact.
            waku.select_workspace_for(draft.id, SessionWorkspace::Local, cx);
            waku.composer_session_mut().unwrap().runtime_mode = RuntimeMode::Auto;
            waku.select_project_from_composer(local.id, window, cx);
            waku.select_project_from_composer(isolated.id, window, cx);
            assert_eq!(waku.workspace_subject_workspace(), Some(worktree));
            assert_eq!(
                waku.composer_session().unwrap().runtime_mode,
                RuntimeMode::AutoAcceptEdits
            );
        });
    }

    #[gpui::test]
    fn oversized_hydration_keeps_the_task_without_automatic_retries(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let session = AgentSession::new(project.id, ProviderKind::Codex);
        let id = session.id;
        let daemon = FakeDaemon::start_with_capabilities(
            dir,
            project,
            vec![session],
            boss_state(None, Vec::new()),
            true,
            true,
        );
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| match command {
            Command::ReadTranscriptWindow { request } if request.session_id == id => {
                Some(ResponseOutcome::Error {
                    error: waku_protocol::RpcError {
                        message: "response too large".into(),
                        code: Some(waku_protocol::RpcErrorCode::ResponseTooLarge),
                        i18n: None,
                    },
                })
            }
            _ => None,
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, _, cx| waku.select_session(id, cx));
        wait_for(vcx, &view, |waku| {
            daemon.commands.lock().iter().any(|request| {
                matches!(
                    &request.command, Command::ReadTranscriptWindow { request } if request.session_id == id
                )
            }) && !waku.session_hydrations.contains(id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            assert!(waku.state.sessions.iter().any(|session| session.id == id));
            waku.ensure_session_loaded(id, cx);
            assert!(!waku.session_hydrations.contains(id));
        });
    }

    #[gpui::test]
    fn daemon_restart_resume_loads_background_turn_once(cx: &mut gpui::TestAppContext) {
        check_restart_recovery(cx, RecoveryCase::Background);
    }

    #[gpui::test]
    fn daemon_restart_resume_waits_for_refresh(cx: &mut gpui::TestAppContext) {
        check_restart_recovery(cx, RecoveryCase::Refreshing);
    }

    #[gpui::test]
    fn daemon_restart_resume_respects_stop_during_refresh(cx: &mut gpui::TestAppContext) {
        check_restart_recovery(cx, RecoveryCase::Stop);
    }

    #[gpui::test]
    fn daemon_restart_resume_reattaches_instead_of_queueing_behind_new_owner(
        cx: &mut gpui::TestAppContext,
    ) {
        check_restart_recovery(cx, RecoveryCase::NewOwner);
    }

    #[derive(Clone, Copy, PartialEq)]
    enum RecoveryCase {
        Background,
        Refreshing,
        Stop,
        NewOwner,
    }

    fn check_restart_recovery(cx: &mut gpui::TestAppContext, case: RecoveryCase) {
        let retained = case != RecoveryCase::Background;
        let cancel = case == RecoveryCase::Stop;
        let owner = (case == RecoveryCase::NewOwner).then(Uuid::new_v4);
        let checked = AtomicBool::new(false);
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.model = Some("saved-model".into());
        session.begin_turn("in progress");
        session.mark_active_turn_provider_started();
        session.status = SessionStatus::Working;
        session.detail_loaded = true;
        session.provider_cursor = Some(crate::model::ProviderResumeCursor::Codex {
            thread_id: Uuid::new_v4().to_string(),
        });
        let id = session.id;
        let daemon = FakeDaemon::start_with_capabilities(
            dir,
            project,
            vec![session.clone()],
            boss_state(None, Vec::new()),
            true,
            true,
        );
        let canonical = session.clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| match command {
            Command::ReadTranscriptWindow { request } if request.session_id == id => {
                Some(ResponseOutcome::Ok {
                    payload: ResponsePayload::TranscriptWindow {
                        window: task_window(&canonical),
                    },
                })
            }
            Command::AttachSession => Some(ResponseOutcome::Ok {
                payload: ResponsePayload::SessionRuntime {
                    runtime_id: owner.filter(|_| checked.load(Ordering::SeqCst)),
                    supports_steer: false,
                    supports_user_input_actions: false,
                },
            }),
            Command::CheckSubmission { interrupted, .. } => {
                assert!(*interrupted);
                checked.store(true, Ordering::SeqCst);
                if owner.is_some() {
                    return Some(checked_submission(&canonical, owner, true));
                }
                let mut header = canonical.clone();
                header.status = SessionStatus::Idle;
                Some(checked_submission(&header, None, false))
            }
            Command::Start { .. } => Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Started {
                    supports_steer: false,
                    supports_user_input_actions: false,
                },
            }),
            _ => None,
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, _, cx| {
            waku.probes.insert(
                waku_client::DaemonKey::Local,
                vec![super::picker_probe(
                    ProviderKind::Codex,
                    "saved-model",
                    &[],
                    false,
                )],
            );
            // The startup catalog and desktop must agree on task ownership.
            // Control only whether the desktop has retained the transcript.
            waku.state.sessions.retain(|s| s.id != id);
            if retained {
                waku.state.sessions.push(session);
                waku.state.selected_session = Some(id);
                waku.stale_task_details.insert(id);
                waku.ensure_session_loaded(id, cx);
            } else {
                waku.state.selected_session = None;
                waku.state.sessions.push(session.list_projection());
            }
            // Simulate two loss signals before the async page can land.
            assert!(waku.resume_lost_runtime(id, cx));
            assert!(waku.resume_lost_runtime(id, cx));
            assert!(
                waku.state
                    .sessions
                    .iter()
                    .find(|s| s.id == id)
                    .unwrap()
                    .is_busy()
            );
            assert!(!waku.runtime_auto_resumes.contains_key(&id));
            if cancel {
                waku.cancel_session_turn(id, cx);
            }
        });
        if cancel {
            // A busy catalog echo can schedule more attachment probes. Let
            // every retry run so an early idle frame cannot hide a resend.
            for _ in 0..=super::super::runtime::MAX_RUNTIME_ATTACH_MISSES {
                wait_for(vcx, &view, |waku| {
                    !waku.session_hydrations.contains(id)
                        && !waku.runtime_attach_pending.contains(&id)
                        && !waku.pending_session_cancels.contains(&id)
                });
                cx.executor().advance_clock(Duration::from_millis(250));
                vcx.run_until_parked();
            }
        } else {
            wait_for(vcx, &view, |waku| {
                waku.runtime_auto_resumes.get(&id) == Some(&1)
                    || (owner.is_some() && waku.runtimes.contains_key(&id))
            });
        }
        read_app(vcx, &view, |waku| {
            assert!(!waku.pending_runtime_resumes.contains_key(&id));
            let session = waku.state.sessions.iter().find(|s| s.id == id).unwrap();
            assert!(session.queued_messages.is_empty());
            if cancel {
                assert!(
                    !session.is_busy() && Waku::latest_turn_was_user_stopped(session),
                    "after Stop: status={:?}, loaded={}, turns={:?}, misses={:?}, pending={}, resumed={:?}",
                    session.status,
                    session.detail_loaded,
                    session.turns.iter().map(|t| (t.status, t.interruption)).collect::<Vec<_>>(),
                    waku.runtime_attach_misses.get(&id),
                    waku.pending_session_cancels.contains(&id),
                    waku.runtime_auto_resumes.get(&id),
                );
            }
        });
        let commands = daemon.commands_for(id);
        assert_eq!(
            commands
                .iter()
                .filter(|cmd| matches!(cmd, Command::PromptWithConfiguration { hidden: true, .. }))
                .count(),
            usize::from(!cancel && owner.is_none())
        );
    }

    #[gpui::test]
    fn cold_task_open_retries_an_unconfirmed_first_prompt(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.model = Some("saved-model".into());
        let session_id = session.id;
        let turn_id = session.begin_turn("Original prompt");
        session.status = SessionStatus::Idle;
        let daemon = FakeDaemon::start_with_capabilities(
            dir,
            project,
            vec![session.clone()],
            boss_state(None, Vec::new()),
            true,
            true,
        );
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| match command {
            Command::ReadTranscriptWindow { request } if request.session_id == session_id => {
                Some(ResponseOutcome::Ok {
                    payload: ResponsePayload::TranscriptWindow { window: task_window(&session) },
                })
            }
            Command::CheckSubmission { last_turn_id, .. } => {
                assert_eq!(*last_turn_id, Some(turn_id));
                let mut settled = session.clone();
                settled.finish_active_turn(TurnStatus::Interrupted);
                Some(checked_submission(&settled, None, true))
            }
            Command::AttachSession => Some(ResponseOutcome::Ok {
                payload: ResponsePayload::SessionRuntime {
                    runtime_id: None,
                    supports_steer: false,
                    supports_user_input_actions: false,
                },
            }),
            Command::Start { .. } => Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Started {
                    supports_steer: false,
                    supports_user_input_actions: false,
                },
            }),
            _ => None,
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, _, cx| waku.select_session(session_id, cx));
        wait_for(vcx, &view, |waku| {
            waku.transcript_views.contains_key(&session_id)
                && !waku.runtime_attach_pending.contains(&session_id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            waku.probes.insert(
                waku_client::DaemonKey::Local,
                vec![super::picker_probe(ProviderKind::Codex, "saved-model", &[], false)],
            );
            assert!(waku.session_awaits_continue(waku.selected_session().unwrap()));
            waku.continue_interrupted_session(cx);
            // A second click before the daemon responds must not queue a duplicate.
            waku.continue_interrupted_session(cx);
        });
        wait_for(vcx, &view, |_| {
            daemon.commands_for(session_id).iter().any(|command| matches!(
                command, Command::PromptWithConfiguration { prompt, .. } if prompt == "Original prompt"
            ))
        });
        read_app(vcx, &view, |waku| {
            let session = waku.selected_session().unwrap();
            assert_eq!(session.turns.len(), 2);
            assert_eq!(session.turns[0].status, TurnStatus::Interrupted);
            assert!(session.queued_messages.is_empty());
        });
    }

    #[gpui::test]
    fn cold_task_open_uses_a_page_with_saved_settings(cx: &mut gpui::TestAppContext) {
        check_paged_follow_up(cx, false);
    }

    #[gpui::test]
    fn cold_task_open_resumes_an_idle_orphaned_turn_without_hydration(
        cx: &mut gpui::TestAppContext,
    ) {
        check_paged_follow_up(cx, true);
    }

    fn check_paged_follow_up(cx: &mut gpui::TestAppContext, orphaned: bool) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.runtime_mode = RuntimeMode::FullAccess;
        session.model = Some("saved-model".into());
        session.begin_turn("Latest prompt");
        if orphaned {
            session.mark_active_turn_provider_started();
            session.status = SessionStatus::Idle;
        } else {
            session.finish_active_turn(TurnStatus::Completed);
        }
        session.turns[0].turn_count = 500;
        let session_id = session.id;
        let runtime_id = Uuid::new_v4();
        let message = &session.messages[0];
        let mut header = session.clone();
        header.release_transcript();
        header.metadata_revision = 1;
        let window: waku_protocol::transcript::TranscriptWindow =
            serde_json::from_value(serde_json::json!({
                "sessionId": session_id,
                "revision": 1,
                "sessionHeader": header,
                "messageBase": 999,
                "messageCount": 1000,
                "entryCount": 1000,
                "hasMoreBefore": true,
                "entries": [{
                    "seq": 999,
                    "turnId": message.turn_id,
                    "afterMessage": 999,
                    "revision": 1,
                    "data": {"kind": "message", "message": message, "payloads": [
                        {"field": "content", "revision": 1, "bytes": 1073741824}
                    ]}
                }],
                "turns": session.turns,
            }))
            .unwrap();
        // A catalog projection may be stale. Opening must use the saved
        // settings that came with the page before enabling the composer.
        session.runtime_mode = RuntimeMode::default();
        session.model = None;
        let daemon = FakeDaemon::start_with_capabilities(
            dir,
            project,
            vec![session],
            boss_state(None, Vec::new()),
            true,
            true,
        );
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| match command {
            Command::ReadTranscriptWindow { request } if request.session_id == session_id => {
                use waku_protocol::transcript::TranscriptWindowTarget;
                let mut window = window.clone();
                match request.target {
                    TranscriptWindowTarget::Latest => assert!(request.defer_navigation),
                    TranscriptWindowTarget::Navigation => {
                        window.entries.clear();
                        window.navigation = Some(Vec::new());
                    }
                    _ => panic!("unexpected transcript request"),
                }
                Some(ResponseOutcome::Ok {
                    payload: ResponsePayload::TranscriptWindow { window },
                })
            }
            Command::CheckSubmission {
                last_turn_count,
                interrupted,
                ..
            } => {
                assert_eq!(*interrupted, orphaned);
                assert_eq!(*last_turn_count, 500);
                Some(checked_submission(
                    window.session_header.as_ref().unwrap(),
                    (!orphaned).then_some(runtime_id),
                    false,
                ))
            }
            Command::AttachSession => Some(ResponseOutcome::Ok {
                payload: ResponsePayload::SessionRuntime {
                    runtime_id: (!orphaned).then_some(runtime_id),
                    supports_steer: false,
                    supports_user_input_actions: false,
                },
            }),
            Command::Start { .. } => Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Started {
                    supports_steer: false,
                    supports_user_input_actions: false,
                },
            }),
            _ => None,
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, _, cx| {
            waku.transcript_scroll_positions.insert(
                session_id,
                TranscriptScrollPosition {
                    offset: ListOffset {
                        item_ix: 806,
                        offset_in_item: px(695.0),
                    },
                    tail_while_busy: false,
                    entry_id: None,
                },
            );
            waku.select_session(session_id, cx)
        });
        wait_for(vcx, &view, |waku| {
            waku.selected_session()
                .is_some_and(|session| session.id == session_id && session.detail_loaded)
        });
        read_app(vcx, &view, |waku| {
            let session = waku.selected_session().unwrap();
            assert!(
                waku.transcript_views
                    .get(&session_id)
                    .is_some_and(|view| view.has_more_before),
                "the selected task should still hold a transcript page"
            );
            assert_eq!(session.runtime_mode, RuntimeMode::FullAccess);
            assert_eq!(session.model.as_deref(), Some("saved-model"));
            assert_eq!(session.messages.len(), 1);
            assert!(matches!(
                waku.saved_transcript_landing(session_id),
                None | Some(TranscriptLanding::Tail)
            ));
        });
        wait_for(vcx, &view, |waku| {
            if orphaned {
                !waku.runtime_attach_pending.contains(&session_id)
            } else {
                waku.runtimes.contains_key(&session_id)
            }
        });
        // A stale page used to promote the task to a full history read.
        update_app(vcx, &view, |waku, _, cx| {
            waku.stale_task_details.insert(session_id);
            waku.ensure_session_loaded(session_id, cx);
        });
        wait_for(vcx, &view, |waku| {
            !waku.session_hydrations.contains(session_id)
                && waku.transcript_views.contains_key(&session_id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            if orphaned {
                waku.probes.insert(
                    waku_client::DaemonKey::Local,
                    vec![super::picker_probe(ProviderKind::Codex, "saved-model", &[], false)],
                );
            }
            waku.submit_composer_submission(ComposerSubmission::plain("Follow up".into()), cx);
        });
        wait_for(vcx, &view, |_| {
            daemon.commands_for(session_id).iter().any(|command| matches!(
                command, Command::PromptWithConfiguration { prompt, .. } if prompt == "Follow up"
            ))
        });
        read_app(vcx, &view, |waku| {
            let session = waku.selected_session().unwrap();
            assert_eq!(session.turns.last().unwrap().turn_count, 501);
            if orphaned {
                assert_eq!(session.turns[0].status, TurnStatus::Interrupted);
            }
            assert!(waku.transcript_views[&session_id].has_more_before);
        });
        update_app(vcx, &view, |waku, _, _| {
            waku.state.mark_session_dirty(session_id);
            waku.save();
        });
        assert!(!daemon.commands.lock().iter().any(|record| matches!(
            &record.command,
            Command::SaveTaskState { sessions, .. }
                if sessions.iter().any(|row| row.id == session_id && !row.messages.is_empty())
        )), "saving a page must not replace the stored history");
        assert!(!daemon.commands.lock().iter().any(|command| matches!(
            command.command,
            Command::HydrateSession { session_id: id } if id == session_id
        )));
    }

    #[gpui::test]
    fn jump_to_end_requests_latest_from_a_partial_transcript(cx: &mut gpui::TestAppContext) {
        use waku_protocol::transcript::{TranscriptWindow, TranscriptWindowTarget};

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.begin_turn("Earlier prompt");
        session.finish_active_turn(TurnStatus::Completed);
        session.begin_turn("Latest prompt");
        session.finish_active_turn(TurnStatus::Completed);
        let session_id = session.id;
        let earlier_id = session.messages[0].id;
        let latest_id = session.messages[1].id;
        let header = session.list_projection();
        let window = |message_index: usize, seq: i64, has_more_after: bool| -> TranscriptWindow {
            let message = &session.messages[message_index];
            serde_json::from_value(serde_json::json!({
                "sessionId": session_id,
                "revision": 1,
                "sessionHeader": header,
                "messageBase": seq,
                "messageCount": 1001,
                "entryCount": 1001,
                "hasMoreBefore": seq > 0,
                "hasMoreAfter": has_more_after,
                "entries": [{
                    "seq": seq,
                    "turnId": message.turn_id,
                    "afterMessage": seq,
                    "revision": 1,
                    "data": {"kind": "message", "message": message, "payloads": []}
                }],
                "turns": [&session.turns[message_index]],
            }))
            .unwrap()
        };
        let earlier = window(0, 0, true);
        let latest = window(1, 1000, false);
        let daemon = FakeDaemon::start_with_capabilities(
            dir,
            project,
            vec![session],
            boss_state(None, Vec::new()),
            true,
            true,
        );
        let fail_latest = AtomicBool::new(true);
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            if matches!(command, Command::AttachSession) {
                return Some(ResponseOutcome::Ok {
                    payload: ResponsePayload::SessionRuntime {
                        runtime_id: None,
                        supports_steer: false,
                        supports_user_input_actions: false,
                    },
                });
            }
            let Command::ReadTranscriptWindow { request } = command else {
                return None;
            };
            let window = match request.target {
                TranscriptWindowTarget::Around { entry_id } if entry_id == earlier_id => {
                    earlier.clone()
                }
                TranscriptWindowTarget::Latest => {
                    if fail_latest.swap(false, Ordering::Relaxed) {
                        return Some(ResponseOutcome::Error {
                            error: anyhow::anyhow!("latest page unavailable").into(),
                        });
                    }
                    latest.clone()
                }
                TranscriptWindowTarget::Navigation => {
                    let mut window = earlier.clone();
                    window.entries.clear();
                    window.navigation = Some(Vec::new());
                    window
                }
                _ => panic!("unexpected transcript request: {:?}", request.target),
            };
            Some(ResponseOutcome::Ok {
                payload: ResponsePayload::TranscriptWindow { window },
            })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, _, cx| {
            waku.transcript_scroll_positions.insert(
                session_id,
                TranscriptScrollPosition {
                    offset: ListOffset {
                        item_ix: 0,
                        offset_in_item: px(0.0),
                    },
                    tail_while_busy: false,
                    entry_id: Some(earlier_id),
                },
            );
            waku.select_session(session_id, cx);
        });
        wait_for(vcx, &view, |waku| {
            waku.transcript_views
                .get(&session_id)
                .is_some_and(|view| view.has_more_after)
        });

        click(vcx, "transcript-scroll-to-bottom");
        wait_for(vcx, &view, |waku| {
            waku.toast
                .as_ref()
                .is_some_and(|toast| toast.message == tr!("transcript.jump_to_end_failed"))
        });
        read_app(vcx, &view, |waku| {
            assert_eq!(
                waku.transcript_session().unwrap().messages[0].id,
                earlier_id
            );
        });

        click(vcx, "transcript-scroll-to-bottom");
        wait_for(vcx, &view, |waku| {
            !waku.transcript_views[&session_id].has_more_after
        });
        read_app(vcx, &view, |waku| {
            let session = waku.transcript_session().unwrap();
            assert_eq!(session.messages.len(), 1);
            assert_eq!(session.messages[0].id, latest_id);
            assert!(waku.transcript_views[&session_id].has_more_before);
            assert!(!waku.transcript_is_scrolled.get());
        });
    }

    #[gpui::test]
    fn worktree_archive_hands_off_then_returns_to_the_task_on_cancel(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::SessionActivationTransition;
        use waku_client::{WorkspaceOperation, WorkspaceResult};

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut source = AgentSession::new(project.id, ProviderKind::Codex);
        source.begin_turn("Archive this task");
        source.finish_active_turn(TurnStatus::Completed);
        source.workspace = SessionWorkspace::Worktree {
            path: dir.join("worktree"),
            name: "worktree".into(),
            branch: None,
            base_branch: None,
            adopted_by: None,
            borrowed: false,
        };
        let mut next = AgentSession::new(project.id, ProviderKind::Codex);
        next.begin_turn("Continue here");
        next.finish_active_turn(TurnStatus::Completed);
        let source_id = source.id;
        let next_id = next.id;
        let daemon = FakeDaemon::start(
            dir,
            project,
            vec![source, next],
            boss_state(None, Vec::new()),
        );
        *daemon.response_hook.lock() = Some(Arc::new(|_, command| match command {
            Command::Workspace {
                operation: WorkspaceOperation::InspectArchivePreview { .. },
            } => Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Workspace {
                    result: WorkspaceResult::ArchivePreview {
                        preview: Some(crate::git_commit::ArchivePreview {
                            unpushed_commits: vec!["Local commit".into()],
                            ..Default::default()
                        }),
                    },
                },
            }),
            _ => None,
        }));
        cx.update(crate::app::init_archive_dialog_keys);
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        wait_for(vcx, &view, |waku| {
            [source_id, next_id]
                .into_iter()
                .all(|id| waku.state.sessions.iter().any(|task| task.id == id))
        });
        update_app(vcx, &view, |waku, window, cx| {
            waku.request_session_activation(source_id, SessionActivationTransition::Visit, cx);
            waku.archive_session(source_id, window, cx);
            // The preview callback cannot run until this app update returns.
            assert!(waku.archive_preview_pending.contains(&source_id));
            assert_eq!(waku.state.selected_session, Some(next_id));
            assert!(
                waku.state
                    .session_mut(source_id)
                    .unwrap()
                    .archived_at
                    .is_none()
            );
        });
        wait_for(vcx, &view, |waku| waku.archive_dialog.is_some());
        // Deliver the deferred dialog focus without a platform frame loop.
        for _ in 0..2 {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx);
            });
        }
        vcx.simulate_keystrokes("escape");
        wait_for(vcx, &view, |waku| {
            waku.archive_dialog.is_none() && waku.state.selected_session == Some(source_id)
        });
        read_app(vcx, &view, |waku| {
            assert!(!waku.sidebar_task_archiving(&source_id));
            assert!(
                waku.state
                    .sessions
                    .iter()
                    .any(|task| task.id == source_id && task.archived_at.is_none())
            );
        });
    }

    #[gpui::test]
    fn single_task_archive_toast_undo_restores_and_reopens(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut task = AgentSession::new(project.id, ProviderKind::Codex);
        task.begin_turn("Archive this task");
        task.finish_active_turn(TurnStatus::Completed);
        let id = task.id;
        let daemon = FakeDaemon::start(dir, project, vec![task], boss_state(None, Vec::new()));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        wait_for(vcx, &view, |waku| {
            waku.state.sessions.iter().any(|task| task.id == id)
        });
        let toast = update_app(vcx, &view, |waku, window, cx| {
            assert_eq!(waku.toggle_session_pin(id, cx), Some(true));
            assert_eq!(waku.sidebar_archive_batch(id), None);
            waku.archive_session(id, window, cx);
            assert!(
                waku.state
                    .sessions
                    .iter()
                    .any(|task| task.id == id && task.archived_at.is_some())
            );
            waku.toast.as_ref().unwrap().id
        });
        click(vcx, selector(format!("toast-action-{toast}")));
        cx.executor().advance_clock(Duration::from_millis(200));
        vcx.run_until_parked();
        wait_for(vcx, &view, |waku| {
            waku.toast.as_ref().is_none_or(|current| current.id != toast)
                && waku.state.selected_session == Some(id)
                && waku.state.sessions.iter().any(|task| {
                    task.id == id && task.archived_at.is_none() && task.pinned_at.is_some()
                })
        });
    }

    #[gpui::test]
    fn floating_terminal_splits_fill_the_card(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let daemon = FakeDaemon::start(
            dir.clone(),
            project,
            Vec::new(),
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        let (anchor, right) = update_app(vcx, &view, |waku, window, cx| {
            let anchor = waku.create_terminal(dir, None, None, cx).unwrap();
            waku.open_docked_terminal(anchor, window, cx);
            let right = waku
                .split_terminal(
                    anchor,
                    super::super::terminals::STANDALONE_TERMINAL_MAX_PANES,
                    window,
                    cx,
                )
                .unwrap();
            (anchor, right)
        });

        let grid = |vcx: &mut VisualTestContext, pane| {
            vcx.update(|_, cx| {
                view.read(cx).right_panel_terminals[&pane]
                    .read(cx)
                    .painted_grid_bounds()
                    .expect("the terminal grid has painted")
            })
        };
        vcx.run_until_parked();
        let card = vcx.debug_bounds("docked-terminal-card").unwrap();
        let left_grid = grid(vcx, anchor);
        let right_grid = grid(vcx, right);
        for bounds in [left_grid, right_grid] {
            assert!(
                bounds.size.height > card.size.height - px(70.0),
                "each grid fills the card below its pane toolbar: {bounds:?} in {card:?}"
            );
            assert!((bounds.size.width - card.size.width / 2.0).abs() < px(35.0));
        }

        let lower = update_app(vcx, &view, |waku, window, cx| {
            let focus = waku.right_panel_terminals[&right].read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            waku.split_terminal_down_action(&crate::SplitTerminalDown, window, cx);
            let panes = waku.terminal_group_panes(anchor);
            assert_eq!(panes.len(), 3);
            panes[2]
        });
        vcx.run_until_parked();
        let upper_grid = grid(vcx, right);
        let lower_grid = grid(vcx, lower);
        let updated_left = grid(vcx, anchor);
        assert!((updated_left.size.width - left_grid.size.width).abs() < px(2.0));
        assert!((updated_left.size.height - left_grid.size.height).abs() < px(2.0));
        assert!(lower_grid.origin.y > upper_grid.origin.y + upper_grid.size.height);
        assert!((upper_grid.size.height - lower_grid.size.height).abs() < px(2.0));
        assert!(lower_grid.size.height > px(40.0));
    }

    #[gpui::test]
    fn close_shortcut_closes_focused_right_panel_terminal_or_hides_panel(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::RightPanelSurface;

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let session = AgentSession::new(project.id, ProviderKind::Codex);
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        vcx.update(|_, cx| crate::bind_keys(cx));
        update_app(vcx, &view, |waku, window, cx| {
            waku.state.selected_project = Some(project.id);
            waku.state.selected_session = Some(session.id);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session];
            waku.sync_right_panel_owner(cx);
            waku.open_right_panel_surface(RightPanelSurface::Files, cx);
            waku.refocus_composer(window, cx);
        });
        vcx.run_until_parked();
        vcx.simulate_keystrokes("secondary-w");
        vcx.run_until_parked();
        read_app(vcx, &view, |waku| {
            assert!(!waku.right_panel_visible);
            assert_eq!(
                waku.active_right_panel_surface(),
                Some(&RightPanelSurface::Files)
            );
        });

        let terminal_id = update_app(vcx, &view, |waku, _, cx| {
            let terminal_id = waku
                .create_terminal(
                    waku.state.projects[0].path.clone(),
                    waku.state.selected_session,
                    None,
                    cx,
                )
                .unwrap();
            waku.right_panel_active_surface = Some(waku.right_panel_surfaces.len() - 1);
            waku.set_right_panel_visible(true, cx);
            terminal_id
        });
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, window, cx| {
            let focus = waku.right_panel_terminals[&terminal_id]
                .read(cx)
                .focus_handle(cx);
            window.focus(&focus, cx);
        });
        vcx.simulate_keystrokes("secondary-w");
        vcx.run_until_parked();
        read_app(vcx, &view, |waku| {
            assert!(!waku.terminal_records.contains_key(&terminal_id));
            assert!(waku.right_panel_visible);
            assert_eq!(
                waku.active_right_panel_surface(),
                Some(&RightPanelSurface::Files)
            );
        });
    }

    #[gpui::test]
    fn close_shortcut_leaves_boss_request_while_turn_keeps_running(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_protocol::boss_chat::{Request, RequestStatus};

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.boss_managed = true;
        let origin = session.id;
        let mut coordinator = AgentSession::new(project.id, ProviderKind::Codex);
        coordinator.boss_managed = true;
        coordinator.detail_loaded = true;
        let turn_id = coordinator.begin_turn("Review the release");
        let coordinator_id = coordinator.id;
        let mut boss = boss_state(Some(origin), Vec::new());
        boss.chat_requests.push(Request {
            id: Uuid::new_v4(),
            project_id: Some(project.id),
            version: 1,
            status: RequestStatus::Active,
            boss_sessions: vec![coordinator_id],
            coordinator_session: Some(coordinator_id),
            coordinator_turns: Default::default(),
            recovery_prompts: Default::default(),
            internal_reports: Default::default(),
            handoff_turns: Default::default(),
            resumed_prompts: Default::default(),
            delegated_prompts: Default::default(),
            planning_sessions: Vec::new(),
            unconfirmed_turns: Default::default(),
            current_employees_from: 0,
            employees: Vec::new(),
        });
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone(), coordinator.clone()],
            boss,
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        vcx.update(|_, cx| crate::bind_keys(cx));
        update_app(vcx, &view, |waku, _, cx| waku.refresh_boss_states(cx));
        wait_for(vcx, &view, |waku| {
            waku.boss_ui.request_sessions.contains(&coordinator_id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.selected_project = Some(project.id);
            waku.state.selected_session = Some(session.id);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session, coordinator];
            waku.sync_right_panel_owner(cx);
            waku.select_session(coordinator_id, cx);
        });
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, window, cx| {
            assert_eq!(waku.active_boss_request_session(), Some(coordinator_id));
            assert!(!waku.right_panel_content_visible());
            waku.refocus_composer(window, cx);
        });

        vcx.simulate_keystrokes("secondary-w");
        wait_for(vcx, &view, |waku| waku.state.selected_session == Some(origin));
        read_app(vcx, &view, |waku| {
            assert!(!waku.right_panel_visible);
            let coordinator = waku
                .state
                .sessions
                .iter()
                .find(|session| session.id == coordinator_id)
                .unwrap();
            assert_eq!(coordinator.turns[0].id, turn_id);
            assert_eq!(coordinator.turns[0].status, TurnStatus::Running);
        });
    }

    #[gpui::test]
    fn floating_terminal_close_shortcut_keeps_the_other_pane(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let daemon = FakeDaemon::start(
            dir.clone(),
            project,
            Vec::new(),
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        vcx.update(|_, cx| crate::bind_keys(cx));

        for (close_anchor, use_menu) in [(false, false), (true, false), (false, true)] {
            let (closing, survivor) = update_app(vcx, &view, |waku, window, cx| {
                let anchor = waku.create_terminal(dir.clone(), None, None, cx).unwrap();
                waku.open_docked_terminal(anchor, window, cx);
                let pane = waku.split_terminal(anchor, 2, window, cx).unwrap();
                if close_anchor {
                    (anchor, pane)
                } else {
                    (pane, anchor)
                }
            });
            vcx.run_until_parked();
            update_app(vcx, &view, |waku, window, cx| {
                let focus = waku.right_panel_terminals[&closing]
                    .read(cx)
                    .focus_handle(cx);
                window.focus(&focus, cx);
            });
            if use_menu {
                vcx.update(|window, cx| window.dispatch_action(Box::new(crate::CloseWindow), cx));
            } else {
                vcx.simulate_keystrokes("secondary-w");
            }
            vcx.run_until_parked();
            update_app(vcx, &view, |waku, window, cx| {
                assert!(!waku.terminal_records.contains_key(&closing));
                assert_eq!(waku.docked_terminal, Some(survivor));
                assert_eq!(waku.terminal_group_panes(survivor), vec![survivor]);
                assert!(
                    waku.right_panel_terminals[&survivor]
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                );
                waku.close_terminal(survivor, cx);
            });
        }
    }

    #[gpui::test]
    fn close_idle_terminals_closes_restored_rows_and_rechecks_split_panes(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, dir) = isolated_env();
        let daemon = FakeDaemon::start(
            dir.clone(),
            Project::from_path(dir.clone()),
            Vec::new(),
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        let ids = std::array::from_fn(|_| Uuid::new_v4());
        let [restored, pinned, newly_pinned, idle, idle_pane, busy, busy_pane] = ids;

        update_app(vcx, &view, |waku, window, cx| {
            for id in ids {
                waku.register_terminal(id, None, Some(dir.clone()));
            }
            waku.terminal_records.get_mut(&pinned).unwrap().pinned = true;
            for (anchor, pane) in [(idle, idle_pane), (busy, busy_pane)] {
                waku.terminal_records.get_mut(&anchor).unwrap().panes = vec![pane];
                waku.terminal_records.get_mut(&pane).unwrap().pane_of = Some(anchor);
            }
            waku.request_close_idle_terminals(window, cx);
        });
        assert_eq!(
            cx.pending_prompt().unwrap().0,
            tr!("terminal.close_idle_confirm", count = 4)
        );

        update_app(vcx, &view, |waku, _, cx| {
            waku.toggle_terminal_pin(newly_pinned, cx);
            waku.right_panel_terminal_commands.insert(
                busy_pane,
                crate::persistence::CustomCommand::new("sleep 60".into()),
            );
            waku.spawn_terminal_entity(busy_pane, dir, cx);
            assert!(
                waku.right_panel_terminals[&busy_pane]
                    .read(cx)
                    .command_running()
            );
        });
        cx.simulate_prompt_answer(&tr!("terminal.close_idle_action"));
        vcx.run_until_parked();

        update_app(vcx, &view, |waku, window, cx| {
            let remaining = waku
                .sidebar_terminal_ids()
                .collect::<std::collections::HashSet<_>>();
            assert_eq!(remaining, [pinned, newly_pinned, busy].into());
            assert!(!waku.terminal_records.contains_key(&restored));
            assert!(!waku.terminal_records.contains_key(&idle_pane));
            assert_eq!(waku.terminal_group_panes(busy), vec![busy, busy_pane]);
            waku.request_close_idle_terminals(window, cx);
            waku.close_terminal(busy, cx);
        });
        assert!(!cx.has_pending_prompt());
    }

    #[gpui::test]
    fn image_preview_crop_replaces_the_provider_attachment(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.detail_loaded = true;
        let daemon = FakeDaemon::start(
            dir.clone(),
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        let cropped = dir.join("3.png");
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| match command {
            Command::StoreBlob { bytes, .. } => {
                let width = image::load_from_memory(bytes).unwrap().width();
                Some(ResponseOutcome::Ok {
                    payload: ResponsePayload::BlobStored {
                        reference: format!("blob://{width}"),
                        path: dir.join(format!("{width}.png")),
                    },
                })
            }
            _ => None,
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(4, 4)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        update_app(vcx, &view, |waku, _, cx| {
            cx.set_reduce_motion(true);
            super::super::init_image_preview_keys(cx);
            waku.state.selected_project = Some(project.id);
            waku.state.selected_session = Some(session.id);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session];
            waku.stage_pasted_attachments(
                &super::super::composer::ComposerCard::Main,
                vec![gpui::ClipboardEntry::Image(gpui::Image::from_bytes(
                    gpui::ImageFormat::PNG,
                    bytes.into_inner(),
                ))],
                cx,
            );
        });
        wait_for(vcx, &view, |waku| !waku.composer_attachments.is_empty());
        click(vcx, "composer-image-0");
        click(vcx, "image-crop-start");
        let stage = vcx.debug_bounds("image-crop-stage").unwrap();
        let center = stage.center();
        let right = point(center.x + stage.size.height / 2., center.y);
        let left = gpui::MouseButton::Left;
        vcx.simulate_mouse_down(right, left, gpui::Modifiers::none());
        vcx.simulate_mouse_move(center, Some(left), gpui::Modifiers::none());
        vcx.simulate_mouse_up(center, left, gpui::Modifiers::none());
        vcx.simulate_keystrokes("shift-right");
        click(vcx, "image-crop-apply");
        wait_for(vcx, &view, |waku| waku.image_preview.is_none());
        click(vcx, "composer-image-0");
        click(vcx, "image-crop-start");
        click(vcx, "image-crop-reset");
        vcx.simulate_keystrokes("escape escape");
        update_app(vcx, &view, |waku, _, cx| {
            assert!(waku.image_preview.is_none());
            let submission = waku.submission_with_attachments("", cx).unwrap();
            assert_eq!(submission.prompt, format!("@{}", cropped.display()));
            assert_eq!(submission.attachments[0].path, cropped);
            assert_eq!(
                submission.attachments[0].blob_reference.as_deref(),
                Some("blob://3")
            );
        });
    }

    #[gpui::test]
    fn file_drop_stages_and_restores_an_attachment_in_the_side_chat(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut parent = AgentSession::new(project.id, ProviderKind::Codex);
        parent.detail_loaded = true;
        let parent_id = parent.id;
        let source_path = dir.join("reference.txt");
        std::fs::write(&source_path, "side chat file").unwrap();
        let stored_path = dir.join("attachments/reference.txt");
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![parent.clone()],
            boss_state(None, Vec::new()),
        );
        *daemon.response_hook.lock() = Some(Arc::new({
            let stored_path = stored_path.clone();
            move |_, command| match command {
                Command::ImportAttachment { name, .. } if name == "reference.txt" => {
                    Some(ResponseOutcome::Ok {
                        payload: ResponsePayload::AttachmentStored {
                            attachment: waku_protocol::attachments::StoredAttachment {
                                reference: "attachment://reference.txt".into(),
                                path: stored_path.clone(),
                                name: name.clone(),
                                is_dir: false,
                            },
                        },
                    })
                }
                _ => None,
            }
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        let side_chat_id = update_app(vcx, &view, |waku, _, cx| {
            cx.set_reduce_motion(true);
            waku.state.selected_project = Some(project.id);
            waku.state.selected_session = Some(parent_id);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![parent];
            waku.sync_right_panel_owner(cx);
            let side_chat_id = waku.create_side_chat(parent_id, cx).unwrap();
            waku.open_right_panel_surface(
                super::super::RightPanelSurface::SideChat(side_chat_id),
                cx,
            );
            waku.right_panel_slide = None;
            side_chat_id
        });
        vcx.run_until_parked();
        let position = read_app(vcx, &view, |waku| {
            waku.side_chat_composers[&side_chat_id]
                .autocomplete
                .card_bounds_cell()
                .get()
                .expect("side chat composer")
                .center()
        });
        vcx.update(|window, app| {
            window.dispatch_event(
                gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Entered {
                    position,
                    paths: gpui::ExternalPaths(vec![source_path].into()),
                }),
                app,
            );
            window.dispatch_event(
                gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Submit { position }),
                app,
            );
        });
        wait_for(vcx, &view, |waku| {
            waku.side_chat_has_staged_content(side_chat_id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            assert!(waku.composer_attachments.is_empty());
            let submission = waku
                .side_chat_submission(side_chat_id, String::new(), cx)
                .expect("an attachment is sufficient to submit");
            assert_eq!(submission.attachments.len(), 1);
            assert_eq!(submission.attachments[0].path, stored_path);
            assert_eq!(submission.prompt, format!("@{}", stored_path.display()));
            assert_eq!(submission.display_content.as_deref(), Some(""));
            assert!(!waku.side_chat_has_staged_content(side_chat_id));
            waku.restore_composer_submission(side_chat_id, submission, cx);
            assert!(waku.composer_attachments.is_empty());
            assert_eq!(
                waku.side_chat_composers[&side_chat_id].attachments[0].path,
                stored_path
            );
        });
    }

    #[gpui::test]
    fn wireframe_feedback_stages_as_composer_context(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.begin_turn("Initial prompt");
        session.finish_active_turn(TurnStatus::Completed);
        session.detail_loaded = true;
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        let feedback = "Wireframe feedback: design.wireframe.html\n> Keep the sidebar visible.";
        let draft = "Update the layout.";
        update_app(vcx, &view, |waku, window, cx| {
            crate::input::init(cx);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session.clone()];
            waku.request_session_activation(
                session.id,
                super::super::SessionActivationTransition::Visit,
                cx,
            );
            waku.composer
                .update(cx, |input, cx| input.set_content(draft, cx));
            waku.refocus_composer(window, cx);
        });
        vcx.simulate_keystrokes("secondary-a");
        update_app(vcx, &view, |waku, _, cx| {
            waku.stage_wireframe_feedback(feedback.to_owned(), cx);
            waku.stage_wireframe_feedback(feedback.to_owned(), cx);
        });
        update_app(vcx, &view, |waku, _, cx| {
            let marker = crate::input::INLINE_ATOM_MARKER;
            assert_eq!(
                waku.composer.read(cx).content(cx),
                format!("{draft} {marker}")
            );
            let submission = waku.voice_pad_composer_submission(cx).unwrap();
            assert_eq!(submission.prompt, format!("{draft} {feedback}"));
            assert_eq!(submission.message_atoms.len(), 1);
            assert_eq!(
                submission.message_atoms[0].label,
                "Wireframe feedback (2 lines)"
            );
        });
    }

    #[gpui::test]
    fn composer_draft_picker_moves_only_the_chosen_draft(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.begin_turn("Initial prompt");
        session.finish_active_turn(TurnStatus::Completed);
        session.detail_loaded = true;
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, window, cx| {
            crate::input::init(cx);
            crate::app::init_drafts_keys(cx);
            crate::input::install_composer_enter_swap(true, cx);
            waku.state.projects = vec![project];
            let id = session.id;
            waku.state.sessions = vec![session];
            waku.request_session_activation(
                id,
                super::super::SessionActivationTransition::Visit,
                cx,
            );
            waku.refocus_composer(window, cx);
        });
        vcx.simulate_keystrokes("up");
        assert!(read_app(vcx, &view, |w| w.draft_picker.is_none()));
        update_app(vcx, &view, |w, window, cx| {
            w.composer
                .update(cx, |input, cx| input.set_content("restore me", cx));
            w.create_saved_draft(window, cx);
        });
        let saved = read_app(vcx, &view, |w| w.state.saved_drafts[0].clone());
        vcx.simulate_keystrokes("up backspace");
        assert!(read_app(vcx, &view, |w| w.state.saved_drafts.is_empty()));
        vcx.simulate_keystrokes("secondary-z");
        update_app(vcx, &view, |w, _, cx| {
            assert!(w.draft_picker.is_some());
            assert_eq!(w.state.saved_drafts.len(), 1);
            assert_eq!(w.state.saved_drafts[0], saved);
            assert_eq!(w.composer.read(cx).content(cx), "");
        });
        vcx.simulate_keystrokes("enter");
        assert!(read_app(vcx, &view, |w| w.state.saved_drafts.is_empty()));
        update_app(vcx, &view, |w, window, cx| {
            for text in [
                "oldest", "older", "third", "fourth", "fifth", "sixth", "newest",
            ] {
                w.composer
                    .update(cx, |input, cx| input.set_content(text, cx));
                w.create_saved_draft(window, cx);
            }
            assert_eq!(w.state.saved_drafts.len(), 7);
        });
        vcx.simulate_keystrokes("up");
        assert!(read_app(vcx, &view, |w| w.draft_picker.is_some()));
        vcx.simulate_keystrokes("down");
        assert!(read_app(vcx, &view, |w| w.draft_picker.is_none()));
        vcx.simulate_keystrokes("up escape");
        assert!(read_app(vcx, &view, |w| w.draft_picker.is_none()));
        vcx.simulate_keystrokes("up x");
        update_app(vcx, &view, |w, _, cx| {
            assert!(w.draft_picker.is_none());
            assert_eq!(w.composer.read(cx).content(cx), "x");
            assert_eq!(w.state.saved_drafts.len(), 7);
        });
        vcx.simulate_keystrokes("backspace up up up up up up up down enter");
        update_app(vcx, &view, |w, _, cx| {
            assert!(w.draft_picker.is_none());
            assert_eq!(w.composer.read(cx).content(cx), "older");
            assert_eq!(w.state.saved_drafts.len(), 6);
            assert_eq!(w.state.saved_drafts[0].draft.text, "newest");
        });
        vcx.simulate_keystrokes("up");
        assert!(read_app(vcx, &view, |w| w.draft_picker.is_none()));
    }

    // Exercises actual clipboard/key dispatch and task draft switching, without screenshots.
    #[gpui::test]
    fn composer_chips_copy_between_tasks_and_survive_undo(cx: &mut gpui::TestAppContext) {
        use crate::input::INLINE_ATOM_MARKER as M;
        use waku_ui::clipboard::{ChipContent, ClipboardAtom};
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        let sessions: Vec<_> = (0..2)
            .map(|_| {
                let mut session = AgentSession::new(project.id, ProviderKind::Codex);
                session.begin_turn("Initial prompt");
                session.finish_active_turn(TurnStatus::Completed);
                session.detail_loaded = true;
                session
            })
            .collect();
        let ids = [sessions[0].id, sessions[1].id];
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            sessions.clone(),
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        let payload = ChipContent {
            text: format!("é {M} and {M} with {M}"),
            atoms: vec![
                (
                    3,
                    ClipboardAtom::PastedText {
                        text: "  first\nsecond\n".into(),
                        category: Some("Pasted code".into()),
                    },
                ),
                (
                    11,
                    ClipboardAtom::SessionRef {
                        session_id: ids[0],
                        title: "Source task".into(),
                    },
                ),
                (
                    20,
                    ClipboardAtom::Reference {
                        kind: waku_protocol::model::AtomRefKind::Project,
                        name: "Project".into(),
                        target: "/tmp/project".into(),
                    },
                ),
            ],
        };
        // Compute offsets from Unicode marker positions, as the clipboard writer does.
        let payload = ChipContent {
            atoms: payload
                .text
                .match_indices(M)
                .map(|(offset, _)| offset)
                .zip(payload.atoms.into_iter().map(|(_, atom)| atom))
                .collect(),
            text: payload.text,
        };
        let item = payload
            .clone()
            .clipboard_item("ordinary clipboard fallback".into());
        update_app(vcx, &view, |waku, window, cx| {
            crate::input::init(cx);
            waku.state.projects = vec![project];
            waku.state.sessions = sessions;
            waku.request_session_activation(
                ids[0],
                super::super::SessionActivationTransition::Visit,
                cx,
            );
            waku.refocus_composer(window, cx);
            cx.write_to_clipboard(item);
        });
        vcx.simulate_keystrokes("secondary-v");
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.composer.read(cx).content(cx), payload.text);
            assert_eq!(waku.composer_inline_atoms.len(), 3);
        });
        vcx.simulate_keystrokes("secondary-a secondary-c");
        update_app(vcx, &view, |waku, window, cx| {
            let copied = ChipContent::from_clipboard(&cx.read_from_clipboard().unwrap()).unwrap();
            assert_eq!(copied.text, payload.text);
            assert_eq!(copied.atoms, payload.atoms);
            waku.request_session_activation(
                ids[1],
                super::super::SessionActivationTransition::Visit,
                cx,
            );
            assert_eq!(waku.state.selected_session, Some(ids[1]));
            assert!(waku.composer.read(cx).content(cx).is_empty());
            waku.refocus_composer(window, cx);
        });
        vcx.simulate_keystrokes("secondary-v");
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.composer.read(cx).content(cx), payload.text);
            assert_eq!(waku.composer_inline_atoms.len(), 3);
        });
        vcx.simulate_keystrokes("secondary-a secondary-x secondary-v");
        vcx.simulate_keystrokes("secondary-z");
        update_app(vcx, &view, |waku, _, cx| {
            assert!(waku.composer.read(cx).content(cx).is_empty());
            assert!(waku.composer_inline_atoms.is_empty());
        });
        vcx.simulate_keystrokes("secondary-shift-z");
        vcx.simulate_keystrokes("secondary-a secondary-c");
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.composer_inline_atoms.len(), 3);
            let copied = ChipContent::from_clipboard(&cx.read_from_clipboard().unwrap()).unwrap();
            assert_eq!(copied.atoms, payload.atoms);
            // Replacing the same markers must replace their hidden payloads too.
            let mut replacement = copied;
            replacement.atoms[0].1 = ClipboardAtom::PastedText {
                text: "replacement".into(),
                category: None,
            };
            cx.write_to_clipboard(replacement.clipboard_item("replacement fallback".into()));
        });
        vcx.simulate_keystrokes("secondary-v secondary-z secondary-c");
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.composer_inline_atoms.len(), 3);
            let copied = ChipContent::from_clipboard(&cx.read_from_clipboard().unwrap()).unwrap();
            assert_eq!(copied.atoms, payload.atoms);
        });
    }

    #[gpui::test]
    fn completed_worktree_turn_offers_land_only_in_an_empty_suggestion_row(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::status_markers::StatusSuggestedAction;
        use waku_client::workspace::{WorkspaceOperation, WorkspaceResult};

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        let worktree = dir.join("task-worktree");
        std::fs::create_dir_all(&project.path).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.workspace = SessionWorkspace::Worktree {
            path: worktree.clone(),
            name: "task-worktree".into(),
            branch: Some("task".into()),
            base_branch: Some("main".into()),
            adopted_by: None,
            borrowed: false,
        };
        let session_id = session.id;
        let turn_id = session.begin_turn("Commit the change");
        let (_, turn_count) = session.finish_active_turn(TurnStatus::Completed).unwrap();
        attach_changed_files(&mut session, Vec::new());
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        let expected_path = worktree.clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            let Command::Workspace {
                operation: WorkspaceOperation::InspectTurnLand {
                    cwd,
                    session_id: id,
                    turn_count: count,
                    base,
                },
            } = command else {
                return None;
            };
            assert_eq!((cwd, *id, *count), (&expected_path, session_id, turn_count));
            assert_eq!(base.as_deref(), Some("main"));
            Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Workspace {
                    result: WorkspaceResult::Bool { value: true },
                },
            })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.selected_session = Some(session_id);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session];
            waku.state.status_markers_enabled = true;
            waku.state.action_predictions_enabled = true;
            waku.turn_status_suggestions.insert(turn_id, Vec::new());
            waku.refresh_turn_land_suggestion(cx);
        });
        let deadline = Instant::now() + Duration::from_secs(15);
        while !update_app(vcx, &view, |waku, _, cx| waku.action_suggestion_row_visible(cx)) {
            assert!(Instant::now() < deadline, "Land suggestion did not appear");
            std::thread::sleep(Duration::from_millis(10));
            vcx.run_until_parked();
        }
        update_app(vcx, &view, |waku, window, cx| {
            assert!(waku.render_action_suggestion(window, cx).is_some());
            waku.turn_status_suggestions
                .insert(turn_id, vec![StatusSuggestedAction::FixErrors]);
            assert!(waku.render_action_suggestion(window, cx).is_some());
            waku.state.disabled_suggested_actions.insert("land".into());
            assert!(waku.action_suggestion_row_visible(cx), "Fix Errors takes priority");
            waku.turn_status_suggestions.insert(turn_id, Vec::new());
            assert!(!waku.accept_displayed_suggestion(cx));
            waku.state.disabled_suggested_actions.remove("land");
            assert!(waku.accept_displayed_suggestion(cx));
        });
        wait_for(vcx, &view, |_| {
            daemon.commands.lock().iter().any(|record| matches!(
                &record.command,
                Command::Workspace {
                    operation: WorkspaceOperation::Land { cwd, base, .. }
                        | WorkspaceOperation::StartLanding { cwd, base, .. },
                } if cwd == &worktree && base.as_deref() == Some("main")
            ))
        });
    }

    #[gpui::test]
    fn boss_git_panel_follows_summons_and_project_picker(cx: &mut gpui::TestAppContext) {
        use super::super::RightPanelSurface;
        use crate::{ConfirmProjectSwitch, SelectLastProject};
        use waku_client::{DaemonKey, WorkspaceOperation};
        use waku_protocol::boss_chat::{Request, RequestStatus};

        let (_env, daemon, view, vcx, _, ids) = two_employee_app(cx);
        let first = ids.project.clone();
        let second = Project::from_path(first.path.with_file_name("other-project"));
        update_app(vcx, &view, |waku, window, cx| {
            waku.state.git_panel_enabled = true;
            waku.state.boss_experiment_enabled = true;
            waku.state.projects = vec![first.clone(), second.clone()];
            waku.sync_right_panel_owner(cx);
            waku.set_git_panel_visible(true, window, cx);
            assert_eq!(
                waku.active_right_panel_surface(),
                Some(&RightPanelSurface::Git)
            );
            assert!(waku.git_panel.is_none());

            let state = waku.boss_ui.states.get_mut(&DaemonKey::Local).unwrap();
            for (sequence, (id, project)) in [(ids.first, &first), (ids.second, &second)]
                .into_iter()
                .enumerate()
            {
                let mut employee = employee_record(id, ids.boss, "Worker", "Work");
                employee.ticket = Some(
                    serde_json::from_value(serde_json::json!({
                        "sequence": sequence,
                        "generation": 1,
                        "provider": "codex",
                        "model": "test",
                        "prompt": "Work",
                        "project": project.path,
                    }))
                    .unwrap(),
                );
                state.employees.retain(|employee| employee.session_id != id);
                state.employees.push(employee);
                state.chat_requests.push(Request {
                    id: Uuid::new_v4(),
                    project_id: None,
                    version: 1,
                    status: RequestStatus::Active,
                    boss_sessions: Vec::new(),
                    coordinator_session: None,
                    coordinator_turns: Default::default(),
                    recovery_prompts: Default::default(),
                    internal_reports: Default::default(),
                    handoff_turns: Default::default(),
                    resumed_prompts: Default::default(),
                    delegated_prompts: Default::default(),
                    planning_sessions: Vec::new(),
                    unconfirmed_turns: Default::default(),
                    current_employees_from: 0,
                    employees: vec![id],
                });
            }
            waku.sync_boss_git_panel(cx);
        });
        wait_for(vcx, &view, |waku| {
            waku.git_panel.as_ref().is_some_and(|panel| panel.workspace == second.path)
                && daemon.commands.lock().iter().any(|record| matches!(
                    &record.command,
                    Command::Workspace { operation: WorkspaceOperation::InspectGitPanel { cwd, .. } }
                        if cwd == &second.path
                ))
        });
        update_app(vcx, &view, |waku, window, cx| {
            waku.open_boss_git_project_switcher(window, cx);
            assert!(waku.project_switcher.is_open());
            waku.select_last_project_action(&SelectLastProject, window, cx);
            waku.confirm_project_switch_action(&ConfirmProjectSwitch, window, cx);
        });
        wait_for(vcx, &view, |waku| {
            waku.git_panel.as_ref().is_some_and(|panel| panel.workspace == first.path)
                && daemon.commands.lock().iter().any(|record| matches!(
                    &record.command,
                    Command::Workspace { operation: WorkspaceOperation::InspectGitPanel { cwd, .. } }
                        if cwd == &first.path
                ))
        });
        update_app(vcx, &view, |waku, window, cx| {
            waku.state.projects.clear();
            waku.sync_boss_git_panel(cx);
            assert!(waku.git_panel.is_none());
            assert!(waku.resolve_git_panel_workspace(cx).is_none());
            waku.open_boss_git_project_switcher(window, cx);
            assert!(!waku.project_switcher.is_open());
        });
    }

    #[gpui::test]
    fn git_panel_renders_during_queued_landing(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let session = AgentSession::new(project.id, ProviderKind::Codex);
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, window, cx| {
            let session_id = session.id;
            waku.state.selected_session = Some(session_id);
            waku.state.projects = vec![project.clone()];
            waku.state.sessions = vec![session];
            waku.open_git_panel(window, cx);
            waku.action_suggestion = Some(super::super::action_predictions::ActionSuggestion {
                prediction_id: Some(Uuid::new_v4()),
                session_id,
                turn_id: None,
                action: "land",
                base: None,
                preempts_status: false,
            });
            assert!(waku.render_action_suggestion(window, cx).is_some());
            let workspace = waku.selected_workspace_path().unwrap().to_path_buf();
            waku.start_queued_landing(
                workspace,
                Some("main".into()),
                waku_client::git::PullStrategy::Rebase,
                true,
                cx,
            );
            // Render before a daemon reply can settle the request.
            assert!(waku.git_panel.is_some());
            assert_eq!(waku.landing_operations.len(), 1);
            waku.git_panel_pane_content(window, cx);
            assert!(waku.render_action_suggestion(window, cx).is_none());
            assert!(!waku.action_suggestion_row_visible(cx));
            assert!(!waku.accept_displayed_suggestion(cx));
        });
    }

    #[gpui::test]
    fn switching_from_landing_task_shows_unloaded_destination_immediately(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_client::workspace::WorkspaceResult;

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let worktree = dir.join("landing-worktree");
        std::fs::create_dir(&worktree).unwrap();
        let mut source = AgentSession::new(project.id, ProviderKind::Codex);
        source.workspace = SessionWorkspace::Worktree {
            path: worktree.clone(),
            name: "landing-worktree".into(),
            branch: Some("task".into()),
            base_branch: Some("main".into()),
            adopted_by: None,
            borrowed: false,
        };
        let destination = AgentSession::new(project.id, ProviderKind::Codex);
        let source_id = source.id;
        let destination_id = destination.id;
        let daemon = FakeDaemon::start_with_task_views(
            dir,
            project.clone(),
            vec![source.clone(), destination.clone()],
            boss_state(None, Vec::new()),
            true,
        );
        *daemon.response_hook.lock() = Some(Arc::new(|_, command| {
            if matches!(
                command,
                Command::Workspace {
                    operation: waku_client::WorkspaceOperation::LandingJob { .. }
                }
            ) {
                return Some(ResponseOutcome::Ok {
                    payload: ResponsePayload::Workspace {
                        result: WorkspaceResult::LandingJob { job: None },
                    },
                });
            }
            None
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.selected_session = Some(source_id);
            waku.state.projects = vec![project.clone()];
            waku.state.sessions = vec![source, destination.list_projection()];
            waku.start_queued_landing(
                worktree,
                Some("main".into()),
                waku_client::git::PullStrategy::Rebase,
                true,
                cx,
            );
            let id = *waku.landing_operations.keys().next().unwrap();

            // Switch before either the destination hydration or the landing
            // can update the app.
            waku.select_session(destination_id, cx);
            assert_eq!(waku.transcript_session_id(), Some(destination_id));
            assert!(waku.pending_session_activation.is_some_and(|pending| {
                pending.session_id == destination_id && pending.show_loading
            }));
            assert!(waku.landing_operations.contains_key(&id));

            waku.finish_git_panel_op(
                id,
                Ok(WorkspaceResult::Land {
                    outcome: waku_client::git::LandOutcome::Landed {
                        base: "main".into(),
                        commits: Vec::new(),
                        ahead: 1,
                    },
                }),
                cx,
            );
            assert_eq!(waku.transcript_session_id(), Some(destination_id));
            let source = waku
                .state
                .sessions
                .iter()
                .find(|s| s.id == source_id)
                .unwrap();
            let receipt = source
                .messages
                .iter()
                .find(|message| message.id == id)
                .unwrap();
            assert!(matches!(
                &receipt.notice,
                Some(TranscriptNotice::Landed { .. })
            ));
            assert!(waku.selected_session().unwrap().messages.is_empty());
        });
        wait_for(vcx, &view, |_| {
            let commands = daemon.commands.lock();
            let settled: Vec<_> = commands
                .iter()
                .filter_map(|record| match &record.command {
                    Command::SaveLandingReceipt { settled, .. } if record.session_id == source_id => {
                        Some(*settled)
                    }
                    _ => None,
                })
                .collect();
            if settled.len() < 2 {
                return false;
            }
            assert_eq!(settled, [false, true]);
            assert!(!commands.iter().any(|record| matches!(
                &record.command,
                Command::SaveTaskState { sessions, .. }
                    if sessions.iter().any(|session| session.id == source_id && !session.messages.is_empty())
            )));
            true
        });
    }

    #[gpui::test]
    fn git_panel_prefetches_nearby_previews_and_pages_only_after_scrolling(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_client::git::CommitEntry;
        use waku_client::workspace::{WorkspaceOperation, WorkspaceResult};

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let session = AgentSession::new(project.id, ProviderKind::Codex);
        let id = session.id;
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        *daemon.response_hook.lock() = Some(Arc::new(|_, command| {
            let Command::Workspace { operation } = command else {
                return None;
            };
            let entry = |index: usize| CommitEntry {
                sha: format!("{index:040x}"),
                short_sha: format!("{index:07x}"),
                subject: format!("Commit {index}"),
                body: String::new(),
                author: "Author".into(),
                author_email: String::new(),
                authored_at: 0,
                additions: 0,
                deletions: 0,
            };
            let result = match operation {
                WorkspaceOperation::InspectGitPanel { .. } => WorkspaceResult::GitPanel {
                    snapshot: Some(Default::default()),
                },
                WorkspaceOperation::ListCommits {
                    skip,
                    limit,
                    metadata_only: Some(true),
                    ..
                } => {
                    let count = if *skip == 0 { *limit } else { 1 };
                    WorkspaceResult::Commits {
                        entries: (*skip..*skip + count).map(|index| entry(index)).collect(),
                    }
                }
                WorkspaceOperation::CommitEntry { sha, .. } => WorkspaceResult::CommitEntry {
                    entry: CommitEntry {
                        additions: 42,
                        ..entry(usize::from_str_radix(sha, 16).unwrap())
                    },
                },
                _ => return None,
            };
            Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Workspace { result },
            })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, window, cx| {
            crate::ui::menu::init(cx);
            waku_ui::input::init(cx);
            cx.set_reduce_motion(true);
            waku.state.git_panel_enabled = true;
            waku.state.selected_project = Some(project.id);
            waku.state.selected_session = Some(id);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session];
            waku.sync_right_panel_owner(cx);
            waku.set_git_panel_visible(true, window, cx);
        });
        wait_for(vcx, &view, |waku| {
            waku.git_panel
                .as_ref()
                .is_some_and(|panel| !panel.commits.is_empty())
        });
        for _ in 0..3 {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.simulate_next_frame(cx));
        }
        let requests = || {
            daemon
                .commands
                .lock()
                .iter()
                .filter_map(|record| match &record.command {
                    Command::Workspace {
                        operation: WorkspaceOperation::CommitEntry { sha, .. },
                    } => Some(usize::from_str_radix(sha, 16).unwrap()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let row = vcx.debug_bounds("git-panel-commit-2").unwrap();
        vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(requests().is_empty());
        cx.executor().advance_clock(Duration::from_millis(400));
        wait_for(vcx, &view, |_| requests().len() >= 5);
        assert_eq!(requests(), [2, 1, 3, 0, 4]);

        // Move down one row without advancing the hover timer. Only the new
        // edge of the window should require another lookup.
        let next = vcx.debug_bounds("git-panel-commit-3").unwrap();
        vcx.simulate_mouse_move(next.center(), None, gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(read_app(vcx, &view, |waku| {
            waku.git_panel_commit_hover
                .as_ref()
                .is_some_and(|hover| hover.open && hover.sha == format!("{:040x}", 3))
        }));
        wait_for(vcx, &view, |_| requests().len() >= 6);
        assert_eq!(requests(), [2, 1, 3, 0, 4, 5]);

        let first_page = update_app(vcx, &view, |waku, _, cx| {
            let panel = waku.git_panel.as_ref().unwrap();
            assert!(!panel.commits_loading && !panel.commits_exhausted);
            let scroll = &panel.commits_scroll;
            let bottom = scroll.max_offset().y;
            assert!(bottom > gpui::px(0.0));
            scroll.set_offset(gpui::point(gpui::px(0.0), -bottom));
            cx.notify();
            panel.commits.len()
        });
        wait_for(vcx, &view, |waku| {
            waku.git_panel
                .as_ref()
                .is_some_and(|panel| panel.commits_exhausted && panel.commits.len() == first_page + 1)
        });
    }

    #[gpui::test]
    fn git_panel_browses_draft_bases_without_switching_the_checkout(cx: &mut gpui::TestAppContext) {
        use super::super::SessionWorkspace;
        use waku_client::git::{BranchEntry, BranchSnapshot, CommitEntry};
        use waku_client::workspace::{WorkspaceOperation, WorkspaceResult};

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let draft = |branch: &str| SessionWorkspace::NewWorktree {
            base_branch: Some(branch.to_owned()),
        };
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.workspace = draft("main");
        let id = session.id;
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        *daemon.response_hook.lock() = Some(Arc::new(|_, command| {
            let Command::Workspace { operation } = command else {
                return None;
            };
            let result = match operation {
                WorkspaceOperation::InspectBranches { cwd } => WorkspaceResult::Branches {
                    snapshot: Some(BranchSnapshot {
                        repository: cwd.clone(),
                        current: Some("local".into()),
                        branches: vec![BranchEntry {
                            name: "other".into(),
                            checked_out_elsewhere: true,
                            last_commit_at: None,
                        }],
                        detached_head: None,
                        default_branch: None,
                        remote_default: None,
                        origin_url: None,
                        upstream: None,
                        additions: 1,
                        deletions: 0,
                        can_pull: false,
                    }),
                },
                WorkspaceOperation::InspectGitPanel { .. } => WorkspaceResult::GitPanel {
                    snapshot: Some(Default::default()),
                },
                WorkspaceOperation::ListCommits { .. } => WorkspaceResult::Commits {
                    entries: Vec::new(),
                },
                WorkspaceOperation::ListBaseCommits {
                    base: Some(base), ..
                } => WorkspaceResult::Commits {
                    entries: vec![CommitEntry {
                        sha: "1".repeat(40),
                        short_sha: "1".repeat(7),
                        subject: base.clone(),
                        body: String::new(),
                        author: "Author".into(),
                        author_email: String::new(),
                        authored_at: 0,
                        additions: 0,
                        deletions: 0,
                    }],
                },
                _ => return None,
            };
            Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Workspace { result },
            })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, window, cx| {
            crate::ui::menu::init(cx);
            waku_ui::input::init(cx);
            cx.set_reduce_motion(true);
            waku.state.git_panel_enabled = true;
            waku.state.selected_project = Some(project.id);
            waku.state.selected_session = Some(id);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session];
            waku.sync_right_panel_owner(cx);
            waku.set_git_panel_visible(true, window, cx);
        });
        let showing = |waku: &Waku, branch: &str| {
            waku.git_panel.as_ref().is_some_and(|panel| {
                panel.snapshot.is_none()
                    && panel
                        .commits
                        .first()
                        .is_some_and(|entry| entry.subject == branch)
            })
        };
        wait_for(vcx, &view, |waku| {
            showing(waku, "main") && waku.selected_branch_snapshot().is_some()
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        assert!(vcx.debug_bounds("git-panel").is_some());
        let menu = update_app(vcx, &view, |waku, window, cx| {
            let menu = waku.menu_handle("git-preview-branch", cx);
            window.focus(menu.trigger_focus_handle(), cx);
            menu
        });
        vcx.simulate_keystrokes("enter");
        // Dropdowns focus the card two frames after the trigger opens.
        for _ in 0..2 {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.simulate_next_frame(cx));
        }
        assert!(menu.is_open());
        vcx.update(|window, _| assert!(menu.focus_handle().is_focused(window)));
        vcx.simulate_keystrokes("end");
        vcx.simulate_keystrokes("enter");
        assert!(!menu.is_open());
        wait_for(vcx, &view, |waku| showing(waku, "other"));
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.selected_session().unwrap().workspace, draft("main"));
            assert!(waku.choose_workspace_branch("dev".into(), cx));
        });
        wait_for(vcx, &view, |waku| showing(waku, "dev"));
        update_app(vcx, &view, |waku, _, cx| {
            waku.select_workspace_for(id, SessionWorkspace::Local, cx);
        });
        wait_for(vcx, &view, |waku| {
            waku.git_panel
                .as_ref()
                .is_some_and(|panel| panel.snapshot.is_some())
        });
    }

    #[gpui::test]
    fn git_panel_shortcuts_navigate_history_search_and_commit_overview(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::{RightPanelSurface, ToggleGitPanel, render::MainScreen};
        use waku_client::git::CommitEntry;
        use waku_client::workspace::{
            CommitSearchScope, ReviewDiffData, ReviewDiffSource, WorkspaceOperation, WorkspaceResult,
        };

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.push_message(MessageRole::User, "Inspect the commit history");
        let original_session_id = session.id;
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        *daemon.response_hook.lock() = Some(Arc::new(|_, command| {
            let Command::Workspace { operation } = command else {
                return None;
            };
            let result = match operation {
                WorkspaceOperation::InspectGitPanel { .. } => WorkspaceResult::GitPanel {
                    snapshot: Some(Default::default()),
                },
                WorkspaceOperation::ListCommits { .. }
                | WorkspaceOperation::ListBaseCommits { .. } => WorkspaceResult::Commits {
                    entries: vec![CommitEntry {
                        sha: "0123456789abcdef0123456789abcdef01234567".into(),
                        short_sha: "01234567".into(),
                        subject: "Add a file".into(),
                        body: String::new(),
                        author: "Author".into(),
                        author_email: String::new(),
                        authored_at: 0,
                        additions: 0,
                        deletions: 0,
                    }],
                },
                WorkspaceOperation::SearchCommits {
                    query,
                    scope: CommitSearchScope::File { path },
                    offset: 0,
                    ..
                } if path == "src/main.rs" && query.is_empty() => WorkspaceResult::CommitSearch {
                    entries: Vec::new(),
                    next_offset: None,
                },
                WorkspaceOperation::SearchCommits {
                    query,
                    scope: CommitSearchScope::Head,
                    offset: 0,
                    ..
                } if query == "older" => WorkspaceResult::CommitSearch {
                    entries: ["1", "2"]
                        .map(|sha| CommitEntry {
                            sha: sha.repeat(40),
                            short_sha: sha.repeat(7),
                            subject: "Older result".into(),
                            body: String::new(),
                            author: "Author".into(),
                            author_email: String::new(),
                            authored_at: 0,
                            additions: 0,
                            deletions: 0,
                        })
                        .into(),
                    next_offset: None,
                },
                WorkspaceOperation::CommitDiff { .. } => WorkspaceResult::ReviewDiff {
                    data: ReviewDiffData {
                        source: ReviewDiffSource::Commit,
                        numstat: String::new(),
                        patch: String::new(),
                        complete_context: true,
                    },
                },
                _ => return None,
            };
            Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Workspace { result },
            })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, window, cx| {
            cx.bind_keys([
                gpui::KeyBinding::new("secondary-alt-g", ToggleGitPanel, None),
                gpui::KeyBinding::new("secondary-w", crate::CloseWindow, None),
            ]);
            waku_ui::input::init(cx);
            super::super::git_panel::init(cx);
            cx.set_reduce_motion(true);
            waku.state.git_panel_enabled = true;
            waku.state.selected_project = Some(project.id);
            waku.state.selected_session = Some(session.id);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session];
            waku.sync_right_panel_owner(cx);
            waku.open_right_panel_surface(RightPanelSurface::Files, cx);
            waku.refocus_composer(window, cx);
        });
        vcx.run_until_parked();
        read_app(vcx, &view, |waku| {
            assert!(waku.right_panel_visible);
            assert_eq!(
                waku.active_right_panel_surface(),
                Some(&RightPanelSurface::Files)
            );
        });
        vcx.simulate_keystrokes("secondary-alt-g");
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        update_app(vcx, &view, |waku, window, cx| {
            assert!(waku.right_panel_visible);
            assert_eq!(
                waku.active_right_panel_surface(),
                Some(&RightPanelSurface::Git)
            );
            assert!(waku.right_panel_focus.contains_focused(window, cx));
            waku.refocus_composer(window, cx);
        });
        vcx.simulate_keystrokes("secondary-alt-g");
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        update_app(vcx, &view, |waku, window, cx| {
            assert!(!waku.right_panel_visible);
            assert!(waku.composer_focus(cx).is_focused(window));
        });
        vcx.simulate_keystrokes("secondary-alt-g");
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        update_app(vcx, &view, |waku, window, cx| {
            assert!(waku.right_panel_visible);
            assert_eq!(
                waku.active_right_panel_surface(),
                Some(&RightPanelSurface::Git)
            );
            assert!(waku.right_panel_focus.contains_focused(window, cx));
        });

        wait_for(vcx, &view, |waku| {
            waku.git_panel
                .as_ref()
                .is_some_and(|panel| !panel.commits.is_empty())
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        assert!(vcx.debug_bounds("git-clean-panel").is_some());
        update_app(vcx, &view, |waku, window, cx| {
            window.focus(
                &waku.transcript_control_focus("git-panel-top-resize-handle", cx),
                cx,
            );
        });
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("git-clean-panel").is_none());
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("git-clean-panel").is_some());
        click(vcx, "git-panel-commit-0");
        let overview = vcx.debug_bounds("git-panel-commit-view").unwrap();
        let panel = vcx.debug_bounds("git-panel").unwrap();
        assert!(overview.size.width > px(0.0));
        assert!(overview.origin.x + overview.size.width <= panel.origin.x + px(1.0));

        vcx.simulate_keystrokes("secondary-alt-g");
        vcx.run_until_parked();
        read_app(vcx, &view, |waku| {
            assert!(!waku.right_panel_visible);
            assert_eq!(waku.main_screen(false), MainScreen::GitCommitOverview);
        });
        vcx.simulate_keystrokes("secondary-alt-g");
        vcx.run_until_parked();
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        update_app(vcx, &view, |waku, window, cx| {
            assert!(waku.right_panel_visible);
            assert!(waku.right_panel_focus.contains_focused(window, cx));
            assert_eq!(
                waku.active_right_panel_surface(),
                Some(&RightPanelSurface::Git)
            );
        });
        vcx.simulate_keystrokes("escape");
        assert_eq!(
            read_app(vcx, &view, |waku| waku.main_screen(false)),
            MainScreen::Session
        );

        vcx.simulate_keystrokes("secondary-f");
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        vcx.simulate_input("older");
        vcx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(200));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.simulate_next_frame(cx));
            if vcx.debug_bounds("git-search-result-1").is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "search results did not appear");
            std::thread::sleep(Duration::from_millis(10));
        }
        let row = vcx.debug_bounds("git-search-result-1").unwrap();
        vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
        vcx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(400));
        vcx.run_until_parked();
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        let preview = vcx.debug_bounds("git-panel-commit-preview").unwrap();
        assert!((preview.right() - row.left()).abs() <= px(1.0));
        let copy = vcx.debug_bounds("git-panel-copy-commit-hash").unwrap();
        vcx.simulate_mouse_move(copy.center(), None, gpui::Modifiers::none());
        vcx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(200));
        click(vcx, "git-panel-copy-commit-hash");
        vcx.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text(),
                Some("2".repeat(40))
            );
        });
        read_app(vcx, &view, |waku| {
            assert!(waku.git_panel_commit_diff.is_none());
        });

        vcx.simulate_keystrokes("down enter");
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        read_app(vcx, &view, |waku| {
            assert_eq!(
                waku.git_panel_commit_diff.as_ref().unwrap().sha,
                "2".repeat(40)
            );
        });
        for (key, sha) in [("up", "1"), ("down", "2")] {
            vcx.simulate_keystrokes(key);
            vcx.run_until_parked();
            read_app(vcx, &view, |waku| {
                assert_eq!(
                    waku.git_panel_commit_diff.as_ref().unwrap().sha,
                    sha.repeat(40)
                );
            });
        }
        vcx.simulate_keystrokes("escape");
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        assert!(vcx.debug_bounds("git-search-result-1").is_some());
        vcx.simulate_keystrokes("escape");
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        assert!(vcx.debug_bounds("git-panel-commit-0").is_some());

        click(vcx, "git-panel-commit-0");
        update_app(vcx, &view, |waku, window, cx| {
            assert_eq!(waku.main_screen(false), MainScreen::GitCommitOverview);
            window.focus(&waku.git_tab_focus(cx), cx);
        });
        vcx.simulate_keystrokes("secondary-w");
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, window, cx| {
            assert_eq!(waku.main_screen(false), MainScreen::Session);
            assert!(waku.right_panel_visible);
            assert!(waku.git_tab_focus(cx).is_focused(window));
        });
        vcx.simulate_keystrokes("secondary-w");
        vcx.run_until_parked();
        read_app(vcx, &view, |waku| assert!(!waku.right_panel_visible));

        update_app(vcx, &view, |waku, window, cx| {
            waku.show_git_history(Some("src/main.rs".into()), window, cx);
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        assert!(vcx.debug_bounds("git-history-path").is_some());
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("git-panel-commit-0").is_some());

        vcx.update(|_, cx| crate::bind_keys(cx));
        for lose_focus in [false, true] {
            for shortcut in [
                "secondary-b",
                "secondary-alt-b",
                "secondary-w",
                "secondary-n",
            ] {
                update_app(vcx, &view, |waku, _, cx| {
                    if waku.state.selected_session != Some(original_session_id) {
                        waku.select_session(original_session_id, cx);
                    }
                });
                vcx.run_until_parked();
                update_app(vcx, &view, |waku, window, cx| {
                    assert_eq!(waku.state.selected_session, Some(original_session_id));
                    if waku.git_panel_commit_diff.is_some() {
                        waku.close_git_commit_overview(window, cx);
                    }
                    waku.set_git_panel_visible(true, window, cx);
                    waku.composer
                        .update(cx, |input, cx| input.set_content("Keep this draft", cx));
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string("Pasted text".into()));
                });
                wait_for(vcx, &view, |waku| {
                    waku.git_panel
                        .as_ref()
                        .is_some_and(|panel| !panel.commits.is_empty())
                });
                for _ in 0..2 {
                    vcx.update(|window, cx| {
                        window.draw(cx).clear(cx);
                        window.simulate_next_frame(cx);
                    });
                }
                click(vcx, "git-panel-commit-0");
                read_app(vcx, &view, |waku| {
                    assert_eq!(
                        waku.main_screen(false),
                        MainScreen::GitCommitOverview,
                        "open commit before {shortcut}, blur requested: {lose_focus}"
                    );
                });
                vcx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    if lose_focus {
                        window.blur(cx);
                        window.draw(cx).clear(cx);
                        window.draw(cx).clear(cx);
                    }
                });
                update_app(vcx, &view, |waku, window, cx| {
                    assert_eq!(waku.main_screen(false), MainScreen::GitCommitOverview);
                    assert!(
                        waku.git_commit_overview_focus(cx).is_focused(window),
                        "commit overview focus before {shortcut}, after blur: {lose_focus}"
                    );
                });
                vcx.simulate_event(gpui::KeyDownEvent {
                    keystroke: gpui::Keystroke {
                        key: "x".into(),
                        key_char: Some("x".into()),
                        modifiers: gpui::Modifiers::none(),
                    },
                    is_held: false,
                    prefer_character_input: false,
                });
                vcx.simulate_keystrokes("secondary-v enter secondary-enter");
                let sidebar_was_visible = update_app(vcx, &view, |waku, _, cx| {
                    assert_eq!(waku.composer.read(cx).content(cx), "Keep this draft");
                    waku.sidebar_visible
                });
                vcx.simulate_keystrokes(shortcut);
                vcx.run_until_parked();
                read_app(vcx, &view, |waku| match shortcut {
                    "secondary-b" => assert_ne!(waku.sidebar_visible, sidebar_was_visible),
                    "secondary-alt-b" => assert!(!waku.right_panel_visible),
                    "secondary-w" => assert_eq!(waku.main_screen(false), MainScreen::Session),
                    "secondary-n" => {
                        assert_ne!(waku.state.selected_session, Some(original_session_id))
                    }
                    _ => unreachable!(),
                });
            }
        }
    }

    // Deliver late snapshots explicitly so the ordering is deterministic.
    #[gpui::test]
    fn send_from_latest_turn_supersedes_saved_landing(cx: &mut gpui::TestAppContext) {
        use super::super::TranscriptRowKind;

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        for prompt in ["First", "Second", "Latest"] {
            session.begin_turn(prompt);
            session.finish_active_turn(TurnStatus::Completed);
        }
        session.detail_loaded = true;
        // Skip the async runtime preflight so this test controls snapshot order.
        session.incognito = true;
        let id = session.id;
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor.clone());
        update_app(vcx, &view, |waku, _, cx| {
            for compact in [false, true] {
                waku.state.projects = vec![project.clone()];
                waku.state.sessions = vec![session.clone()];
                waku.state.selected_session = Some(id);
                waku.state.transcript_keep_scroll_on_send = true;
                waku.state.transcript_compact_on_send = compact;
                waku.reset_visible_state();
                waku.reset_transcript_rows(waku.transcript_row_count());
                let parked = ListOffset {
                    item_ix: 0,
                    offset_in_item: px(7.0),
                };
                waku.transcript_landing =
                    Some((id, super::super::TranscriptLanding::Position(parked)));
                let latest_row = waku
                    .transcript_row_kinds
                    .borrow()
                    .iter()
                    .position(|row| *row == TranscriptRowKind::Message(2))
                    .unwrap();
                waku.active_transcript_rows().scroll_to(ListOffset {
                    item_ix: latest_row,
                    offset_in_item: px(10.0),
                });
                waku.transcript_is_scrolled.set(true);
                assert!(waku.transcript_watches_latest_turn());
                let runtime = attach_runtime(waku, &supervisor, id, Uuid::new_v4());
                waku.runtimes.insert(id, runtime);
                waku.submit_submission_for_session(
                    id,
                    ComposerSubmission::plain("Next".into()),
                    cx,
                );
                assert_eq!(waku.state.sessions[0].turns.len(), 4);
                let sent_row = waku
                    .transcript_row_kinds
                    .borrow()
                    .iter()
                    .position(|row| *row == TranscriptRowKind::Message(3))
                    .unwrap();
                assert!(waku.active_transcript_rows().logical_scroll_top().item_ix >= sent_row);
                let sent_anchor = waku.transcript_anchor.get();
                assert_eq!(sent_anchor.is_some(), !compact);
                assert_eq!(waku.transcript_anchor_following.get(), !compact);
                // Supply the space a frame reserved before the snapshot arrived.
                let reserved = if compact { Pixels::ZERO } else { px(400.0) };
                waku.transcript_anchor_end_space.set(reserved);
                let mut reply = waku.state.sessions[0].clone();
                reply.push_message(MessageRole::Assistant, "Short reply");
                let mut runtime = waku.runtimes.remove(&id).unwrap();
                for snapshot in [session.clone(), reply] {
                    waku.handle_driver_event(
                        id,
                        &mut runtime,
                        DriverEvent::TaskViewSnapshot {
                            session: Box::new(snapshot),
                            detail: true,
                            settle: false,
                        },
                        false,
                        cx,
                    );
                    assert_eq!(waku.transcript_anchor.get(), sent_anchor);
                    assert_eq!(waku.transcript_anchor_following.get(), !compact);
                    assert_eq!(waku.transcript_anchor_end_space.get(), reserved);
                    if compact {
                        assert_eq!(
                            waku.active_transcript_rows().logical_scroll_top().item_ix,
                            waku.active_transcript_rows().item_count(),
                        );
                    } else {
                        let top = waku.active_transcript_rows().logical_scroll_top();
                        assert_eq!(top.item_ix, sent_row);
                        assert_eq!(top.offset_in_item, Pixels::ZERO);
                    }
                }
            }
        });
    }

    #[gpui::test]
    fn boss_chat_navigation_switches_before_daemon_replies(cx: &mut gpui::TestAppContext) {
        cx.skip_drawing();
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut boss_chat = AgentSession::new(project.id, ProviderKind::Codex);
        boss_chat.boss_managed = true;
        boss_chat.detail_loaded = true;
        let mut task = AgentSession::new(project.id, ProviderKind::Codex);
        task.begin_turn("A task outside Boss chat");
        task.finish_active_turn(TurnStatus::Completed);
        task.detail_loaded = true;
        let (boss_id, task_id) = (boss_chat.id, task.id);
        let mut boss = boss_state(Some(boss_id), Vec::new());
        boss.identity.id = project.id;
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![boss_chat.clone(), task.clone()],
            boss.clone(),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, _, cx| {
            let key = waku_client::DaemonKey::Local;
            waku.boss_ui.projects.insert(project.id, project.clone());
            waku.state.projects = vec![project];
            waku.state.sessions = vec![boss_chat, task.list_projection()];
            waku.state.selected_session = Some(task_id);
            waku.state.boss_experiment_enabled = true;
            waku.boss_ui.states.insert(key, boss);

            waku.chat_with_boss(key, cx);
            assert_eq!(waku.state.selected_session, Some(boss_id));

            waku.select_session(task_id, cx);
            assert_eq!(waku.state.selected_session, Some(task_id));
            assert!(!waku.selected_session().unwrap().detail_loaded);
        });
        wait_for(vcx, &view, |waku| {
            waku.state.selected_session == Some(task_id)
                && waku.selected_session().unwrap().detail_loaded
        });
    }

    #[gpui::test]
    fn new_task_shortcut_uses_the_active_task_project_and_can_open_boss_chat(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("task-project"));
        let focused_project = Project::from_path(dir.join("focused-project"));
        let mut task = AgentSession::new(project.id, ProviderKind::Codex);
        task.begin_turn("A regular task");
        task.finish_active_turn(TurnStatus::Completed);
        task.detail_loaded = true;
        let task_id = task.id;
        let boss_project = Project::from_path(dir.join("boss-project"));
        let mut boss_chat = AgentSession::new(boss_project.id, ProviderKind::Codex);
        boss_chat.boss_managed = true;
        boss_chat.detail_loaded = true;
        let boss_id = boss_chat.id;
        let mut boss = boss_state(None, Vec::new());
        boss.identity.id = boss_project.id;
        let daemon = FakeDaemon::start(dir, project.clone(), vec![task.clone()], boss.clone());
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| match command {
            Command::Boss {
                operation: waku_client::boss::BossOperation::Open { .. },
            } => Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Boss {
                    result: waku_client::boss::BossResult::Session {
                        session: Box::new(boss_chat.clone()),
                        project: Box::new(boss_project.clone()),
                    },
                },
            }),
            _ => None,
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        let project_id = project.id;
        update_app(vcx, &view, |waku, window, cx| {
            crate::bind_keys(cx);
            waku.state.boss_experiment_enabled = true;
            waku.boss_ui
                .states
                .insert(waku_client::DaemonKey::Local, boss);
            waku.state.sessions = vec![task];
            waku.state.projects = vec![project, focused_project.clone()];
            waku.state.selected_session = Some(task_id);
            waku.state.selected_project = Some(project_id);
            waku.focus_project(focused_project.id, cx);
            window.focus(&waku.composer_focus(cx), cx);
            cx.notify();
        });

        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.simulate_keystrokes("secondary-n");
        read_app(vcx, &view, |waku| {
            let draft = waku.selected_session().unwrap();
            assert_eq!(draft.project_id, project_id);
            assert_ne!(draft.id, task_id);
            assert!(!draft.has_started());
        });

        vcx.simulate_keystrokes("secondary-n");
        wait_for(vcx, &view, |waku| waku.project_switcher.is_open());
        for _ in 0..2 {
            vcx.update(|window, cx| window.simulate_next_frame(cx));
            vcx.run_until_parked();
        }
        vcx.simulate_input("Boss");
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |waku| {
            waku.state.selected_session == Some(boss_id)
        });
    }

    #[gpui::test]
    fn boss_project_switcher_attaches_context_to_one_submission(cx: &mut gpui::TestAppContext) {
        cx.skip_drawing();
        let (_env, dir) = isolated_env();
        let boss_project = Project::from_path(dir.clone());
        let project = Project::from_path(dir.join("project"));
        let mut boss_chat = AgentSession::new(boss_project.id, ProviderKind::Codex);
        boss_chat.boss_managed = true;
        boss_chat.detail_loaded = true;
        let boss_id = boss_chat.id;
        let mut boss = boss_state(Some(boss_id), Vec::new());
        boss.identity.id = boss_project.id;
        let daemon = FakeDaemon::start(
            dir,
            boss_project.clone(),
            vec![boss_chat.clone()],
            boss.clone(),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, window, cx| {
            waku.state.boss_experiment_enabled = true;
            waku.state.boss_project_context_shortcut = true;
            waku.provider_detection_checked_at.clear();
            waku.boss_ui.states.insert(waku_client::DaemonKey::Local, boss);
            waku.boss_ui.projects.insert(boss_project.id, boss_project);
            waku.state.projects = vec![project.clone()];
            waku.state.sessions = vec![boss_chat];
            waku.state.selected_session = Some(boss_id);
            waku.composer
                .update(cx, |input, cx| input.set_content("What changed?", cx));

            waku.switch_project_forward_action(&crate::SwitchProjectForward, window, cx);
            waku.confirm_project_switch_action(&crate::ConfirmProjectSwitch, window, cx);
            assert_eq!(waku.state.selected_session, Some(boss_id));
        });
        update_app(vcx, &view, |waku, _, cx| {
            let prompt = waku.composer.read(cx).content(cx).to_owned();
            let submission = waku.submission_with_attachments(&prompt, cx).unwrap();
            let payload = format!("[project \"project\" (path: {})]", project.path.display());
            assert_eq!(submission.prompt, format!("What changed? {payload}"));
            assert_eq!(submission.message_atoms[0].payload, payload);
            assert!(waku.composer_inline_atoms.is_empty());
        });
    }

    // Headless state/navigation regression; no screenshots or visual assertions.
    #[gpui::test]
    fn empty_enter_resumes_idle_counsel(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.boss_managed = true;
        session.detail_loaded = true;
        let id = session.id;
        let runtime_id = Uuid::new_v4();
        let mut boss = boss_state(None, Vec::new());
        boss.counsel.session_id = Some(id);
        let daemon = FakeDaemon::start(dir, project.clone(), vec![session.clone()], boss.clone());
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            let payload = match command {
                Command::GetSettings => ResponsePayload::Settings {
                    settings: DaemonSettings {
                        boss_experiment_enabled: true,
                        counsel_experiment_enabled: true,
                        ..Default::default()
                    },
                },
                Command::AttachSession => ResponsePayload::SessionRuntime {
                    runtime_id: Some(runtime_id),
                    supports_steer: true,
                    supports_user_input_actions: true,
                },
                _ => return None,
            };
            Some(ResponseOutcome::Ok { payload })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor.clone());
        update_app(vcx, &view, |waku, window, cx| {
            crate::input::init(cx);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session];
            waku.probes.insert(
                waku_client::DaemonKey::Local,
                vec![crate::model::ProviderProbe {
                    provider: ProviderKind::Codex,
                    installed: true,
                    path: Some("controlled-provider".into()),
                    models: Vec::new(),
                    agent_presets: Vec::new(),
                }],
            );
            waku.state.boss_experiment_enabled = true;
            waku.state.counsel_experiment_enabled = true;
            waku.boss_ui.states.insert(waku_client::DaemonKey::Local, boss);
            let runtime = attach_runtime(waku, &supervisor, id, runtime_id);
            waku.runtimes.insert(id, runtime);
            waku.request_session_activation(
                id,
                super::super::SessionActivationTransition::Visit,
                cx,
            );
            waku.refocus_composer(window, cx);
        });
        let review_sent = || {
            daemon.commands_for(id).iter().any(|command| match command {
                Command::Prompt { prompt, hidden, .. }
                | Command::PromptWithConfiguration { prompt, hidden, .. } => {
                    *hidden && prompt == waku_protocol::counsel::COUNSEL_REVIEW_PROMPT
                }
                _ => false,
            })
        };
        assert!(!review_sent());
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |_| review_sent());
    }

    #[gpui::test]
    fn counsel_and_boss_composers_discover_and_route_clear(cx: &mut gpui::TestAppContext) {
        use crate::query::Query;
        use waku_client::boss::BossOperation;
        use waku_protocol::counsel::CounselOperation;

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut boss_chat = AgentSession::new(project.id, ProviderKind::Codex);
        boss_chat.boss_managed = true;
        boss_chat.detail_loaded = true;
        let mut counsel = AgentSession::new(project.id, ProviderKind::Codex);
        counsel.boss_managed = true;
        counsel.detail_loaded = true;
        let mut employee = AgentSession::new(project.id, ProviderKind::Codex);
        employee.detail_loaded = true;
        let (boss_id, counsel_id, employee_id) = (boss_chat.id, counsel.id, employee.id);
        let sessions = vec![boss_chat, counsel, employee];
        let mut boss = boss_state(Some(boss_id), Vec::new());
        boss.identity.id = project.id;
        boss.counsel.session_id = Some(counsel_id);
        boss.counsel.identity = Some(waku_client::boss::BossIdentity {
            id: Uuid::new_v4(),
            name: "Test Counsel".into(),
            avatar_seed: String::new(),
            avatar_style: Default::default(),
        });
        let daemon = FakeDaemon::start(dir.clone(), project.clone(), sessions.clone(), boss.clone());
        *daemon.response_hook.lock() = Some(Arc::new(|_, command| {
            matches!(command, Command::GetSettings).then(|| ResponseOutcome::Ok {
                payload: ResponsePayload::Settings {
                    settings: DaemonSettings {
                        boss_experiment_enabled: true,
                        counsel_experiment_enabled: true,
                        ..Default::default()
                    },
                },
            })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, _, cx| {
            crate::input::init(cx);
            waku.state.projects = vec![project];
            waku.state.sessions = sessions;
            waku.state.boss_experiment_enabled = true;
            waku.state.counsel_experiment_enabled = true;
            waku.boss_ui.states.insert(waku_client::DaemonKey::Local, boss);
        });
        for id in [counsel_id, boss_id, employee_id] {
            update_app(vcx, &view, |waku, _, cx| {
                waku.request_session_activation(
                    id,
                    super::super::SessionActivationTransition::Visit,
                    cx,
                );
            });
            wait_for(vcx, &view, |waku| waku.composer_session_id() == Some(id));
            update_app(vcx, &view, |waku, _, cx| {
                let session = waku.transcript_session().unwrap();
                let (cwd, _) = waku.mention_files_key(session).unwrap();
                let command_key = (session.provider, cwd, None);
                waku.slash_commands.clear();
                let Query::Missing(token) = waku.slash_commands.read(&command_key) else {
                    panic!("expected a fresh command index");
                };
                assert!(waku.slash_commands.fulfill(token, Vec::new()));
                waku.refresh_composer_sources(cx);
                let managed = id != employee_id;
                assert_eq!(
                    waku.slash_command_index.iter().any(|command| command.name == "clear"),
                    managed,
                );
                assert_eq!(waku.execute_local_composer_command("/clear", cx), managed);
            });
            if id != employee_id {
                wait_for(vcx, &view, |_| {
                    daemon.commands_for(Uuid::nil()).iter().any(|command| match command {
                        Command::Boss {
                            operation: BossOperation::Counsel {
                                action: CounselOperation::Clear { session_id },
                            },
                        } => id == counsel_id && *session_id == id,
                        Command::Boss { operation: BossOperation::Clear } => id == boss_id,
                        _ => false,
                    })
                });
            }
        }
        drop(daemon);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn provider_switch_takes_focus_from_the_active_window(cx: &mut gpui::TestAppContext) {
        use super::super::provider_switch_dialog::{
            ConfirmProviderSwitchDialog, DismissProviderSwitchDialog,
        };

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.begin_turn("Start the task");
        session.finish_active_turn(TurnStatus::Completed);
        session.detail_loaded = true;
        let session_id = session.id;
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, window, cx| {
            super::super::provider_switch_dialog::init(cx);
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session];
            waku.request_session_activation(
                session_id,
                super::super::SessionActivationTransition::Visit,
                cx,
            );
            waku.refocus_composer(window, cx);
            // Run in a window update, just like a picker click or key action.
            waku.choose_model(
                ProviderKind::Claude,
                "test-model".into(),
                None,
                false,
                window,
                cx,
            );
            assert!(waku.provider_switch_dialog.is_some());
        });
        // Headless tests have no platform frame loop to deliver the two
        // deferred-focus callbacks.
        for _ in 0..2 {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx);
            });
        }
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(
                window
                    .context_stack()
                    .iter()
                    .any(|context| context.contains("ProviderSwitchDialog")),
                "the dialog must own keyboard focus after opening"
            );
            let theme = crate::theme::Theme::current(cx);
            for action in [
                &ConfirmProviderSwitchDialog as &dyn gpui::Action,
                &DismissProviderSwitchDialog,
            ] {
                assert!(
                    super::super::modal_shortcut::hint(
                        action,
                        "ProviderSwitchDialog",
                        &theme,
                        window,
                        cx,
                    )
                    .is_some(),
                    "the focused provider dialog must show the active shortcut for {}",
                    action.name(),
                );
            }
        });
        vcx.simulate_keystrokes("escape");
        update_app(vcx, &view, |waku, window, cx| {
            assert!(waku.provider_switch_dialog.is_none());
            assert_eq!(waku.state.sessions[0].provider, ProviderKind::Codex);
            assert!(waku.composer_focus(cx).is_focused(window));
        });
    }

    // Headless state/navigation regression; no screenshots or visual assertions.
    #[gpui::test]
    fn recent_transcripts_follow_visit_order_and_release_older_data(cx: &mut gpui::TestAppContext) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            Vec::new(),
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        update_app(vcx, &view, |waku, _, cx| {
            let sessions: Vec<_> = (0..30)
                .map(|index| {
                    let mut session = AgentSession::new(project.id, ProviderKind::Codex);
                    for turn in 0..if index == 0 { 20 } else { 1 } {
                        session.begin_turn(format!("Prompt {index}/{turn}"));
                        session.finish_active_turn(TurnStatus::Completed);
                    }
                    session.detail_loaded = true;
                    session.incognito = index == 29;
                    session.updated_at = index;
                    session
                })
                .collect();
            let ids: Vec<_> = sessions.iter().map(|session| session.id).collect();
            waku.state.projects = vec![project];
            waku.state.sessions = sessions;
            waku.state.selected_session = None;
            assert_eq!(waku.state.recent_transcript_limit, 3);
            waku.viewed_transcripts.clear();
            for id in &ids[..4] {
                waku.remember_transcript_visit(*id);
            }
            waku.transcript_scroll_positions.insert(
                ids[0],
                TranscriptScrollPosition {
                    offset: ListOffset {
                        item_ix: 3,
                        offset_in_item: px(7.0),
                    },
                    tail_while_busy: false,
                    entry_id: None,
                },
            );
            // Reopening an older task changes visit order, regardless of updated_at.
            waku.remember_transcript_visit(ids[1]);
            waku.state.selected_session = Some(ids[3]);
            assert_eq!(
                waku.viewed_transcripts,
                VecDeque::from([ids[1], ids[3], ids[2]])
            );
            waku.settings_page = Some(super::super::SettingsPage::General);
            assert!(!waku.task_detail_visible(ids[1]));
            assert!(waku.task_detail_interested(ids[1]));
            assert!(!waku.task_detail_interested(ids[0]));
            waku.settings_page = None;
            // Deserialize a persisted baseline so dirty-save protection cannot
            // accidentally make this pass instead of the viewed-task pins.
            waku.state = serde_json::from_value(serde_json::to_value(&waku.state).unwrap()).unwrap();
            waku.trim_resident_transcripts();
            assert!(
                waku.state.sessions[1..4]
                    .iter()
                    .all(|session| session.detail_loaded)
            );
            assert!(
                !waku.state.sessions[0].detail_loaded && !waku.state.sessions[4].detail_loaded,
                "older visits and unvisited background data release"
            );
            assert!(
                waku.state.sessions[29].detail_loaded,
                "incognito content has no disk copy to reload"
            );
            let parked = waku.transcript_scroll_positions[&ids[0]];
            assert_eq!(parked.offset.item_ix, 3);
            assert_eq!(parked.offset.offset_in_item, px(7.0));
            assert!(
                !waku.transcript_scroll_positions.contains_key(&ids[1]),
                "tail visits need no saved offset"
            );
            // Even a stale resident opens synchronously; its refresh keeps the
            // transcript visible while control settings remain unavailable.
            waku.stale_task_details.insert(ids[1]);
            waku.navigate_to_session(ids[1], super::super::SessionActivationTransition::Visit, cx);
            assert_eq!(waku.state.selected_session, Some(ids[1]));
            assert!(waku.pending_session_activation.is_none());
            let selected = waku.selected_session().unwrap();
            assert!(selected.detail_loaded);
            assert!(!waku.session_detail_is_ready(selected));
            waku.set_recent_transcript_limit(0, cx);
            assert!(waku.viewed_transcripts.is_empty());
            assert!(
                waku.state.sessions[1].detail_loaded,
                "selected task stays resident"
            );
            assert!(!waku.state.sessions[2].detail_loaded);
            assert!(!waku.state.sessions[3].detail_loaded);
            assert!(!waku.task_detail_interested(ids[3]));
        });
    }

    #[gpui::test]
    fn recent_transcripts_stream_in_background_without_stopping_evicted_runtime(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.begin_turn("Background prompt");
        session.status = SessionStatus::Working;
        session.detail_loaded = true;
        let id = session.id;
        // Keep the daemon catalog consistent with the controlled runtime: startup's
        // asynchronous catalog refresh must not report this task as deleted.
        let daemon = FakeDaemon::start_with_task_views(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
            true,
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor.clone());
        let runtime_id = Uuid::new_v4();
        update_app(vcx, &view, |waku, _, _| {
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session.clone()];
            waku.state.selected_session = None;
            waku.remember_transcript_visit(id);
            let mut runtime = attach_runtime(waku, &supervisor, id, runtime_id);
            runtime.detail_visible = Some(true);
            waku.runtimes.insert(id, runtime);
            assert!(!waku.task_detail_visible(id));
            waku.sync_task_views();
        });
        wait_for(vcx, &view, |_| {
            daemon.commands.lock().iter().any(|record| {
                record.session_id == id
                    && matches!(record.command, Command::SetTaskView { detail: true, .. })
            })
        });
        daemon.send_event(
            id,
            runtime_id,
            1,
            waku_protocol::event_to_wire(DriverEvent::TextDelta("Still working".into())).unwrap(),
        );
        wait_for(vcx, &view, |waku| {
            waku.state.sessions.iter().any(|session| {
                session.id == id
                    && session
                        .messages
                        .iter()
                        .any(|message| message.content == "Still working")
            })
        });
        update_app(vcx, &view, |waku, _, cx| {
            assert!(
                waku.message_markdown.borrow().is_empty(),
                "offscreen output is not parsed"
            );
            waku.set_recent_transcript_limit(0, cx);
            assert!(
                waku.state.sessions[0].detail_loaded,
                "wait for ordered hide acknowledgement"
            );
        });
        wait_for(vcx, &view, |_| {
            daemon
                .commands
                .lock()
                .iter()
                .rev()
                .find(|record| {
                    record.session_id == id && matches!(record.command, Command::SetTaskView { .. })
                })
                .is_some_and(|record| {
                    matches!(record.command, Command::SetTaskView { detail: false, .. })
                })
        });
        daemon.send_event(
            id,
            runtime_id,
            2,
            waku_protocol::event_to_wire(DriverEvent::TaskViewSnapshot {
                session: Box::new(session.list_projection()),
                detail: false,
                settle: false,
            })
            .unwrap(),
        );
        wait_for(vcx, &view, |waku| !waku.state.sessions[0].detail_loaded);
        read_app(vcx, &view, |waku| {
            assert!(
                waku.runtimes.contains_key(&id),
                "eviction preserves the runtime attachment"
            );
        });
        assert!(
            !daemon
                .commands
                .lock()
                .iter()
                .any(|record| record.session_id == id
                    && matches!(record.command, Command::Cancel | Command::CloseSession))
        );
    }

    fn pending_permission(request_id: &str) -> PendingPermission {
        PendingPermission {
            request_id: request_id.into(),
            title: format!("Allow command {request_id}?"),
            title_i18n: None,
            detail: "rm -rf ./build".into(),
            detail_i18n: None,
            options: vec![
                PermissionOption {
                    id: "allow".into(),
                    label: "Allow".into(),
                    label_i18n: None,
                    allow: true,
                },
                PermissionOption {
                    id: "deny".into(),
                    label: "Deny".into(),
                    label_i18n: None,
                    allow: false,
                },
            ],
        }
    }

    /// A full-detail employee session with a running turn, so its provider
    /// events pass the turn-output gate once hydrated.
    fn employee_session(id: Uuid, project_id: Uuid) -> AgentSession {
        let mut session = AgentSession::new(project_id, ProviderKind::Codex);
        session.id = id;
        session.boss_managed = true;
        session.detail_loaded = true;
        session.begin_turn("do the job");
        session.status = SessionStatus::Working;
        session
    }

    fn employee_record(
        session_id: Uuid,
        supervisor_id: Uuid,
        name: &str,
        job_title: &str,
    ) -> waku_client::boss::BossEmployee {
        waku_client::boss::BossEmployee {
            number: None,
            controller_id: None,
            purpose: None,
            assignment_kind: Default::default(),
            plan_binding: None,
            plan_readiness: None,
            plan_blockers: Vec::new(),
            session_id,
            supervisor_id,
            identity: waku_client::boss::BossIdentity {
                id: session_id,
                name: name.into(),
                avatar_seed: String::new(),
                avatar_style: Default::default(),
            },
            job_title: job_title.into(),
            persona_id: Uuid::new_v4(),
            work_goal: waku_client::boss::EmployeeGoal::Actor,
            created_at: Some(1),
            icon: None,
            permissions: Default::default(),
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
            state: waku_client::boss::EmployeeLifecycle::Working.into(),
            ticket: None,
            queued_at: None,
            request_id: None,
            request_fingerprint: None,
            plan_id: None,
            item_id: None,
            assignment: None,
        }
    }

    /// A runtime bound to the fake daemon through the production
    /// `RemoteDriverControl`, so card answers surface as recorded wire
    /// commands on the exact session/runtime pair.
    fn attach_runtime(
        _waku: &Waku,
        supervisor: &DaemonSupervisor,
        session_id: Uuid,
        runtime_id: Uuid,
    ) -> SessionRuntime {
        // A dead wake channel keeps the driver's foreground wake edge out
        // of the deterministic scheduler; `drain_event_pump` is driven
        // directly in tests.
        let (dead_wake, _dead_rx) = smol::channel::bounded(1);
        let (events, receiver) = crate::driver::event_channel(dead_wake);
        let driver = crate::driver::attach_remote(
            supervisor.clone(),
            supervisor.client(),
            session_id,
            runtime_id,
            true,
            true,
            None,
            events,
        )
        .unwrap();
        SessionRuntime {
            driver,
            options_generation: Uuid::nil(),
            options_in_flight: None,
            options_deferred: false,
            events: receiver,
            pending_events: VecDeque::new(),
            pending_steers: VecDeque::new(),
            stream_phase: None,
            detail_visible: None,
            pending_reasoning_newlines: 0,
            stream_remeasure_pending: false,
            pending_permission: None,
            pending_daemon_request: None,
            pending_user_input: None,
            pending_computer_approval: None,
            computer_use_previews: Vec::new(),
            computer_session_grants: HashSet::new(),
            last_driver_error: None,
            last_active_at: Instant::now(),
            last_background_refresh_at: Instant::now(),
            sandbox_setup: None,
        }
    }

    fn update_app<R>(
        vcx: &mut VisualTestContext,
        view: &Entity<Waku>,
        f: impl FnOnce(&mut Waku, &mut gpui::Window, &mut gpui::Context<Waku>) -> R,
    ) -> R {
        vcx.update(|window, app| view.update(app, |waku, cx| f(waku, window, cx)))
    }

    fn read_app<R>(
        vcx: &mut VisualTestContext,
        view: &Entity<Waku>,
        f: impl FnOnce(&Waku) -> R,
    ) -> R {
        vcx.update(|_, app| f(view.read(app)))
    }

    /// Pump frames and tasks until `predicate` holds or the wall-clock
    /// budget ends — real threads deliver socket traffic asynchronously.
    #[track_caller]
    fn wait_for(
        vcx: &mut VisualTestContext,
        view: &Entity<Waku>,
        predicate: impl Fn(&Waku) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            // The foreground pump never wakes under the test scheduler —
            // drain its queues inline so sync, hydrate, and driver edges
            // still land.
            update_app(vcx, view, |waku, _, cx| {
                waku.drain_event_pump(cx);
                cx.notify();
            });
            if read_app(vcx, view, &predicate) {
                return;
            }
            assert!(Instant::now() < deadline, "condition not met in time");
            std::thread::sleep(Duration::from_millis(10));
            vcx.run_until_parked();
        }
    }

    #[gpui::test]
    fn a_queued_steer_keeps_its_transcript_identity_through_attachment(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.begin_turn("inspect the project");
        session.detail_loaded = true;
        session.status = SessionStatus::Connecting;
        let session_id = session.id;
        let runtime_id = Uuid::new_v4();
        let daemon = FakeDaemon::start(
            dir,
            project,
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor.clone());
        let queued_id = update_app(vcx, &view, |waku, _, cx| {
            waku.state.sessions = vec![session];
            waku.runtime_attach_pending.insert(session_id);
            for prompt in ["cancel this", "keep this"] {
                waku.steer_session_submission(
                    session_id,
                    ComposerSubmission::plain(prompt.into()),
                    cx,
                );
            }
            let queued = &waku.state.sessions[0].queued_messages;
            let (cancel, keep) = (queued[0].id, queued[1].id);
            let preview = waku.state.sessions[0].messages.last().unwrap();
            assert_eq!(preview.id, keep);
            assert_eq!(preview.content, "keep this");
            assert_eq!(preview.turn_id, None);
            waku.remove_queued_message(session_id, cancel, cx);
            let runtime = attach_runtime(waku, &supervisor, session_id, runtime_id);
            waku.runtimes.insert(session_id, runtime);
            waku.runtime_attach_pending.remove(&session_id);
            waku.drain_driver_events(cx);
            assert!(waku.runtimes[&session_id].pending_steers.is_empty());
            keep
        });
        daemon.send_event(
            session_id,
            runtime_id,
            1,
            waku_protocol::event_to_wire(DriverEvent::TurnStarted).unwrap(),
        );
        wait_for(vcx, &view, |_| {
            daemon
                .commands_for(session_id)
                .iter()
                .any(|command| matches!(command, Command::Steer { .. }))
        });
        let delivered: Vec<_> = daemon
            .commands_for(session_id)
            .into_iter()
            .filter_map(|command| match command {
                Command::Steer {
                    prompt,
                    queued_message,
                    ..
                } => Some((prompt, queued_message.unwrap().id)),
                _ => None,
            })
            .collect();
        assert_eq!(delivered, [(String::from("keep this"), queued_id)]);
        daemon.send_event(
            session_id,
            runtime_id,
            2,
            waku_protocol::event_to_wire(DriverEvent::SteerAccepted {
                submission_id: Some(queued_id),
                message: "keep this".into(),
                sent_by_task: None,
                hidden: false,
                report_trigger: None,
            })
            .unwrap(),
        );
        wait_for(vcx, &view, |waku| {
            waku.state.sessions.iter().any(|session| {
                session.id == session_id
                    && session.queued_messages.is_empty()
                    && session
                        .messages
                        .iter()
                        .any(|message| message.id == queued_id && message.turn_id.is_some())
            })
        });
    }

    #[gpui::test]
    fn runtime_owner_check_requires_confirmation_after_history_change(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut cached = AgentSession::new(project.id, ProviderKind::Claude);
        for prompt in ["retained first", "retained second", "removed third"] {
            cached.begin_turn(prompt);
            cached.mark_active_turn_provider_started();
            cached.finish_active_turn(TurnStatus::Completed);
        }
        cached.detail_loaded = true;
        cached.provider_cursor = Some(crate::model::ProviderResumeCursor::Claude {
            session_id: Uuid::new_v4().to_string(),
            resume_at: None,
        });
        let session_id = cached.id;
        let removed_turn = cached.turns[2].id;
        let mut canonical = cached.clone();
        canonical.turns.truncate(2);
        canonical
            .messages
            .retain(|message| message.turn_id != Some(removed_turn));
        canonical.history_generation = 1;
        canonical.provider_cursor = Some(crate::model::ProviderResumeCursor::Claude {
            session_id: Uuid::new_v4().to_string(),
            resume_at: None,
        });
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![canonical.clone()],
            boss_state(None, Vec::new()),
        );
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            matches!(command, Command::CheckSubmission { .. })
                .then(|| checked_submission(&canonical, None, true))
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor.clone());
        let obsolete_runtime = Uuid::new_v4();
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.sessions = vec![cached];
            waku.state.selected_session = Some(session_id);
            waku.state.selected_project = Some(project.id);
            let runtime = attach_runtime(waku, &supervisor, session_id, obsolete_runtime);
            waku.runtimes.insert(session_id, runtime);
            // Its old response is still in flight when the user sends again.
            let identity =
                waku_protocol::TurnCheckpointIdentity::for_turn(&waku.state.sessions[0], 3)
                    .unwrap();
            waku.checkpoint_captures_in_flight
                .insert((session_id, identity));
            waku.submit_submission_for_session(
                session_id,
                ComposerSubmission::plain("new user action".into()),
                cx,
            );
        });
        wait_for(vcx, &view, |waku| {
            !waku.runtime_submission_checks.contains_key(&session_id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.composer.read(cx).content(cx), "new user action");
            assert!(waku.state.sessions[0].queued_messages.is_empty());
            assert!(
                daemon
                    .commands_for(session_id)
                    .iter()
                    .all(|command| !matches!(
                        command,
                        Command::Prompt { .. } | Command::PromptWithConfiguration { .. }
                    ))
            );
        });
    }

    fn owner_check_app(
        cx: &mut gpui::TestAppContext,
        fail: bool,
    ) -> (
        parking_lot::MutexGuard<'static, ()>,
        FakeDaemon,
        Entity<Waku>,
        &'static mut VisualTestContext,
        Uuid,
    ) {
        let (env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut session = AgentSession::new(project.id, ProviderKind::Claude);
        session.begin_turn("completed");
        session.mark_active_turn_provider_started();
        session.finish_active_turn(TurnStatus::Completed);
        session.detail_loaded = true;
        let id = session.id;
        let runtime_id = Uuid::new_v4();
        let daemon = FakeDaemon::start(
            dir,
            project.clone(),
            vec![session.clone()],
            boss_state(None, Vec::new()),
        );
        let canonical = session.clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            matches!(command, Command::CheckSubmission { .. }).then(|| {
                if fail {
                    ResponseOutcome::Error {
                        error: anyhow::anyhow!("owner lookup failed").into(),
                    }
                } else {
                    checked_submission(&canonical, Some(runtime_id), false)
                }
            })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor.clone());
        update_app(vcx, &view, |waku, _, _| {
            waku.state.sessions = vec![session];
            waku.state.selected_session = Some(id);
            waku.state.selected_project = Some(project.id);
            let runtime = attach_runtime(waku, &supervisor, id, runtime_id);
            waku.runtimes.insert(id, runtime);
            // A valid owner's pending checkpoint should still hold sends.
            let identity =
                waku_protocol::TurnCheckpointIdentity::for_turn(&waku.state.sessions[0], 1)
                    .unwrap();
            waku.checkpoint_captures_in_flight.insert((id, identity));
        });
        (env, daemon, view, vcx, id)
    }

    #[gpui::test]
    fn runtime_owner_check_failure_preserves_multiple_user_messages(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, view, vcx, id) = owner_check_app(cx, true);
        update_app(vcx, &view, |waku, _, cx| {
            for text in ["first unsent", "second unsent"] {
                waku.submit_submission_for_session(id, ComposerSubmission::plain(text.into()), cx);
            }
        });
        wait_for(vcx, &view, |waku| {
            !waku.runtime_submission_checks.contains_key(&id)
        });
        read_app(vcx, &view, |waku| {
            assert!(waku.pending_transcript_prompts(id).next().is_none());
            let saved: Vec<_> = waku
                .state
                .saved_drafts
                .iter()
                .filter(|draft| draft.project_id == waku.state.sessions[0].project_id)
                .collect();
            assert_eq!(saved.len(), 2);
            // Full immutable composer drafts, including their prompt text, survive.
            let saved = serde_json::to_string(&saved).unwrap();
            assert!(saved.find("first unsent").unwrap() < saved.find("second unsent").unwrap());
            assert!(waku.state.sessions[0].queued_messages.is_empty());
            assert!(daemon.commands_for(id).iter().all(|command| !matches!(
                command,
                Command::Prompt { .. } | Command::PromptWithConfiguration { .. }
            )));
        });
    }

    #[gpui::test]
    fn runtime_owner_check_preserves_send_time_model_and_newer_selection(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, daemon, view, vcx, id) = owner_check_app(cx, false);
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.sessions[0].model = Some("send-time model".into());
            waku.submit_submission_for_session(
                id,
                ComposerSubmission::plain("keep my message".into()),
                cx,
            );
            // Both actions happen before the lookup's UI completion can run.
            waku.state.sessions[0].model = Some("new selection".into());
            waku.apply_session_options(id, cx);
            // Catalog synchronization must model the new selection too;
            // this test isolates a lookup finishing after an options change.
            daemon.sessions.lock()[0].model = Some("new selection".into());
        });
        wait_for(vcx, &view, |waku| {
            !waku.runtime_submission_checks.contains_key(&id)
        });
        read_app(vcx, &view, |waku| {
            assert_eq!(
                waku.state.sessions[0].model.as_deref(),
                Some("new selection")
            );
            let queued = &waku.state.sessions[0].queued_messages;
            assert_eq!(queued.len(), 1);
            assert_eq!(queued[0].content, "keep my message");
            assert_eq!(
                queued[0]
                    .configuration
                    .as_ref()
                    .unwrap()
                    .options
                    .model
                    .as_deref(),
                Some("send-time model")
            );
            assert!(daemon.commands_for(id).iter().all(|command| !matches!(
                command,
                Command::Prompt { .. } | Command::PromptWithConfiguration { .. }
            )));
        });
    }

    #[gpui::test]
    fn runtime_owner_check_rechecks_turn_completion_and_stop_wins(cx: &mut gpui::TestAppContext) {
        for stop in [false, true] {
            let (_env, daemon, view, vcx, id) = owner_check_app(cx, false);
            update_app(vcx, &view, |waku, _, cx| {
                waku.state.sessions[0].status = SessionStatus::Working;
                waku.submit_submission_for_session(
                    id,
                    ComposerSubmission::plain("after turn".into()),
                    cx,
                );
                waku.state.sessions[0].status = SessionStatus::Idle;
            });
            wait_for(vcx, &view, |waku| {
                waku.runtime_submission_checks
                    .get(&id)
                    .is_some_and(|check| check.retries == 1)
            });
            read_app(vcx, &view, |waku| {
                assert_eq!(waku.pending_transcript_prompts(id).count(), 1)
            });
            if stop {
                update_app(vcx, &view, |waku, _, cx| waku.cancel_session_turn(id, cx));
            }
            vcx.run_until_parked();
            cx.executor().advance_clock(Duration::from_secs(1));
            if stop {
                assert_eq!(
                    daemon
                        .commands_for(id)
                        .iter()
                        .filter(|command| matches!(command, Command::CheckSubmission { .. }))
                        .count(),
                    1
                );
            }
            wait_for(vcx, &view, |waku| {
                !waku.runtime_submission_checks.contains_key(&id)
            });
            update_app(vcx, &view, |waku, _, cx| {
                if stop {
                    assert_eq!(waku.composer.read(cx).content(cx), "after turn");
                    assert!(waku.state.sessions[0].queued_messages.is_empty());
                } else {
                    assert_eq!(
                        waku.state.sessions[0].queued_messages[0].content,
                        "after turn"
                    );
                }
            });
        }
    }

    #[gpui::test]
    fn runtime_owner_check_reattaches_equivalent_runtime(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, view, vcx, id) = owner_check_app(cx, false);
        let replacement = Uuid::new_v4();
        let canonical = daemon.sessions.lock()[0].clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| match command {
            Command::CheckSubmission { .. } => {
                Some(checked_submission(&canonical, Some(replacement), true))
            }
            Command::AttachSession => Some(ResponseOutcome::Ok {
                payload: ResponsePayload::SessionRuntime {
                    runtime_id: Some(replacement),
                    supports_steer: false,
                    supports_user_input_actions: false,
                },
            }),
            _ => None,
        }));
        update_app(vcx, &view, |waku, _, cx| {
            waku.submit_submission_for_session(
                id,
                ComposerSubmission::plain("same task".into()),
                cx,
            );
        });
        wait_for(vcx, &view, |waku| {
            waku.runtimes
                .get(&id)
                .and_then(|runtime| runtime.driver.daemon_runtime_id())
                == Some(replacement)
        });
        read_app(vcx, &view, |waku| {
            assert!(
                waku.state.sessions[0]
                    .queued_messages
                    .iter()
                    .any(|message| message.content == "same task")
                    || waku.state.sessions[0]
                        .messages
                        .iter()
                        .any(|message| message.content == "same task")
            );
        });
    }

    #[gpui::test]
    fn runtime_owner_check_retains_draft_when_permissions_or_workspace_change(
        cx: &mut gpui::TestAppContext,
    ) {
        for workspace_changed in [false, true] {
            let (_env, daemon, view, vcx, id) = owner_check_app(cx, false);
            update_app(vcx, &view, |waku, _, cx| {
                waku.submit_submission_for_session(
                    id,
                    ComposerSubmission::plain("review me".into()),
                    cx,
                );
                let session = &mut waku.state.sessions[0];
                if workspace_changed {
                    session.project_id = Uuid::new_v4();
                } else {
                    session.runtime_mode = waku_protocol::model::RuntimeMode::FullAccess;
                }
            });
            wait_for(vcx, &view, |waku| {
                !waku.runtime_submission_checks.contains_key(&id)
            });
            update_app(vcx, &view, |waku, _, cx| {
                assert_eq!(waku.composer.read(cx).content(cx), "review me");
                assert!(waku.state.sessions[0].queued_messages.is_empty());
                assert!(daemon.commands_for(id).iter().all(|command| !matches!(
                    command,
                    Command::Prompt { .. } | Command::PromptWithConfiguration { .. }
                )));
            });
        }
    }

    #[gpui::test]
    fn runtime_owner_check_keeps_current_owner_and_send_order(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, view, vcx, id) = owner_check_app(cx, false);
        update_app(vcx, &view, |waku, _, cx| {
            for text in ["first follow up", "second follow up"] {
                let mut submission = ComposerSubmission::plain(text.into());
                submission.attachments.push(MessageAttachment {
                    path: PathBuf::from(text),
                    mention: text.into(),
                    name: text.into(),
                    is_dir: false,
                    is_image: false,
                    blob_reference: None,
                    pasted_text_preview: None,
                    session_id: None,
                });
                waku.submit_submission_for_session(id, submission, cx);
            }
        });
        wait_for(vcx, &view, |waku| {
            !waku.runtime_submission_checks.contains_key(&id)
        });
        read_app(vcx, &view, |waku| {
            let session = &waku.state.sessions[0];
            assert_eq!(session.history_generation, 0);
            assert_eq!(session.turns.len(), 1);
            assert_eq!(
                session
                    .queued_messages
                    .iter()
                    .map(|message| message.content.as_str())
                    .collect::<Vec<_>>(),
                ["first follow up", "second follow up"]
            );
            for queued in &session.queued_messages {
                assert_eq!(queued.attachments[0].name, queued.content);
            }
            assert_eq!(
                daemon
                    .commands_for(id)
                    .iter()
                    .filter(|command| matches!(command, Command::CheckSubmission { .. }))
                    .count(),
                1
            );
            assert!(daemon.commands_for(id).iter().all(|command| !matches!(
                command,
                Command::Prompt { .. } | Command::PromptWithConfiguration { .. }
            )));
        });
    }

    #[gpui::test]
    fn runtime_owner_check_stop_discards_late_reply_without_cancelling_next_send(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, daemon, view, vcx, id) = owner_check_app(cx, false);
        update_app(vcx, &view, |waku, _, cx| {
            waku.submit_submission_for_session(
                id,
                ComposerSubmission::plain("cancelled message".into()),
                cx,
            );
            waku.cancel_session_turn(id, cx);
            waku.submit_submission_for_session(
                id,
                ComposerSubmission::plain("later message".into()),
                cx,
            );
        });
        wait_for(vcx, &view, |waku| {
            !waku.runtime_submission_checks.contains_key(&id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.composer.read(cx).content(cx), "cancelled message");
            assert_eq!(
                waku.state.sessions[0]
                    .queued_messages
                    .iter()
                    .map(|message| message.content.as_str())
                    .collect::<Vec<_>>(),
                ["later message"]
            );
            assert!(
                daemon
                    .commands_for(id)
                    .iter()
                    .any(|command| matches!(command, Command::Cancel))
            );
            assert!(daemon.commands_for(id).iter().all(|command| !matches!(
                command,
                Command::Prompt { .. } | Command::PromptWithConfiguration { .. }
            )));
        });
    }

    #[gpui::test]
    fn runtime_owner_check_does_not_create_persistent_incognito_recovery(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, daemon, view, vcx, id) = owner_check_app(cx, true);
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.sessions[0].incognito = true;
            waku.state.sessions[0].status = SessionStatus::Working;
            {
                let mut sessions = daemon.sessions.lock();
                sessions[0].incognito = true;
                sessions[0].status = SessionStatus::Working;
            }
            for text in ["private first", "private second"] {
                waku.submit_submission_for_session(id, ComposerSubmission::plain(text.into()), cx);
            }
            assert!(!waku.runtime_submission_checks.contains_key(&id));
            assert!(waku.state.saved_drafts.is_empty());
            assert!(waku.state.remote_submission_drafts.is_empty());
            assert_eq!(waku.state.sessions[0].queued_messages.len(), 2);
            assert!(daemon.commands_for(id).iter().all(|command| !matches!(
                command,
                Command::Prompt { .. } | Command::PromptWithConfiguration { .. } | Command::AttachSession
            )));
        });
    }

    /// A boss chat with two live employees, served through the fake
    /// daemon's catalog and boss document — the roster lands through the
    /// same task-state/boss sync the production client uses.
    struct TwoEmployees {
        boss: Uuid,
        first: Uuid,
        first_runtime: Uuid,
        second: Uuid,
        second_runtime: Uuid,
        project: Project,
    }

    fn two_employee_app(
        cx: &mut gpui::TestAppContext,
    ) -> (
        parking_lot::MutexGuard<'static, ()>,
        FakeDaemon,
        Entity<Waku>,
        &'static mut VisualTestContext,
        DaemonSupervisor,
        TwoEmployees,
    ) {
        let (env, dir) = isolated_env();
        let ids = TwoEmployees {
            boss: Uuid::new_v4(),
            first: Uuid::new_v4(),
            first_runtime: Uuid::new_v4(),
            second: Uuid::new_v4(),
            second_runtime: Uuid::new_v4(),
            project: Project::from_path(PathBuf::from("/tmp/waku-test-project")),
        };
        let sessions = vec![
            {
                let mut session = AgentSession::new(ids.project.id, ProviderKind::Codex);
                session.id = ids.boss;
                session.boss_managed = true;
                session.detail_loaded = true;
                // An empty boss chat renders the empty-state hero, not the
                // transcript pane — a turn keeps the pinned strip's host
                // mounted, the same shape a supervising chat has.
                session.begin_turn("supervise the crew");
                session
            },
            employee_session(ids.first, ids.project.id),
            employee_session(ids.second, ids.project.id),
        ];
        let roster = {
            let mut state = boss_state(Some(ids.boss), Vec::new());
            state.employees = vec![
                employee_record(ids.first, ids.boss, "Ana", "Qualify the feature"),
                employee_record(ids.second, ids.boss, "Bruno", "Review the diff"),
            ];
            state
        };
        let daemon = FakeDaemon::start(dir, ids.project.clone(), sessions, roster);
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor.clone());
        // The boss sync delivers the roster; the catalog merge delivers
        // the sessions. Both are prerequisites for employee cards.
        wait_for(vcx, &view, |waku| {
            waku.boss_ui
                .states
                .values()
                .any(|state| state.employees.len() == 2)
                && waku
                    .state
                    .sessions
                    .iter()
                    .any(|session| session.id == ids.first)
        });
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.selected_session = Some(ids.boss);
            for session_id in [ids.boss, ids.first, ids.second] {
                waku.ensure_session_loaded(session_id, cx);
            }
            for (session_id, runtime_id) in [
                (ids.first, ids.first_runtime),
                (ids.second, ids.second_runtime),
            ] {
                let runtime = attach_runtime(waku, &supervisor, session_id, runtime_id);
                waku.runtimes.insert(session_id, runtime);
            }
            cx.notify();
        });
        // Hydrated detail is what lifts the transcript's loading gate —
        // and what lets provider asks pass the turn-output gate.
        wait_for(vcx, &view, |waku| {
            waku.state
                .sessions
                .iter()
                .filter(|session| [ids.boss, ids.first, ids.second].contains(&session.id))
                .all(|session| session.detail_loaded)
        });
        (env, daemon, view, vcx, supervisor, ids)
    }

    /// Real frames render `render_employee_requests`; the card buttons
    /// carry debug selectors for bounds lookup.
    fn card_painted(vcx: &mut VisualTestContext, selector: &'static str) -> bool {
        vcx.run_until_parked();
        vcx.debug_bounds(selector).is_some()
    }

    fn click(vcx: &mut VisualTestContext, selector: &'static str) {
        vcx.run_until_parked();
        let bounds = vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("no painted element for {selector}"));
        vcx.simulate_click(bounds.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
    }

    fn selector(text: String) -> &'static str {
        Box::leak(text.into_boxed_str())
    }

    #[gpui::test]
    fn boss_chat_commit_link_uses_the_reply_project(cx: &mut gpui::TestAppContext) {
        use super::super::git_panel::TranscriptCommitDetail;
        use waku_client::DaemonKey;
        use waku_client::workspace::{
            ReviewDiffData, ReviewDiffSource, WorkspaceOperation, WorkspaceResult,
        };
        use waku_protocol::boss_chat::{Appearance, Event, EventContent};

        let (_env, daemon, view, vcx, _, _) = two_employee_app(cx);
        let project = Project::from_path(PathBuf::from("/tmp/boss-reply-commit-project"));
        let project_path = project.path.clone();
        let sha = "abcdef1234567890abcdef1234567890abcdef12";
        let subject = "Fix the reply project's build";
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            let Command::Workspace { operation } = command else {
                return None;
            };
            let result = match operation {
                WorkspaceOperation::ResolveReferenceWorkspace { context }
                    if context.project_root == project_path =>
                {
                    WorkspaceResult::ReferenceWorkspace {
                        path: project_path.clone(),
                    }
                }
                WorkspaceOperation::CommitEntry {
                    cwd,
                    sha: requested,
                } if *cwd == project_path && (requested == &sha[..7] || requested == sha) => {
                    WorkspaceResult::CommitEntry {
                        entry: waku_client::git::CommitEntry {
                            sha: sha.into(),
                            short_sha: sha[..7].into(),
                            subject: subject.into(),
                            body: String::new(),
                            author: "Developer".into(),
                            author_email: String::new(),
                            authored_at: 0,
                            additions: 1,
                            deletions: 0,
                        },
                    }
                }
                WorkspaceOperation::CommitDiff {
                    cwd,
                    sha: requested,
                } if *cwd == project_path && requested == sha => WorkspaceResult::ReviewDiff {
                    data: ReviewDiffData {
                        source: ReviewDiffSource::Commit,
                        numstat: String::new(),
                        patch: String::new(),
                        complete_context: true,
                    },
                },
                _ => return None,
            };
            Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Workspace { result },
            })
        }));
        let id = Uuid::new_v4();
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.boss_experiment_enabled = true;
            waku.state.boss_intro_dismissed = true;
            waku.state.git_panel_enabled = false;
            let project_id = project.id;
            waku.boss_ui.projects.insert(project_id, project.clone());
            let state = waku.boss_ui.states.get_mut(&DaemonKey::Local).unwrap();
            state.chat_events.push(Event {
                id,
                request_id: Uuid::new_v4(),
                created_at: unix_time() * 1000,
                project_id: Some(project_id),
                task_id: None,
                outcome_id: None,
                parent_id: None,
                content: EventContent::Answer {
                    text: format!("Fixed in `{}`.", &sha[..7]),
                    intent: None,
                },
            });
            state.chat_timeline.events.insert(id);
            state.chat_appearances.push(Appearance {
                id,
                event_id: id,
                group_id: id,
                repeated_context: false,
                priority_after: None,
                priority_before: None,
            });
            state.revision += 1;
            waku.sync_right_panel_owner(cx);
            cx.notify();
        });
        let reference = crate::model::ReferenceContext {
            project_root: project.path.clone(),
            worktree: None,
        }
        .encode_reference(&sha[..7]);
        wait_for(vcx, &view, |waku| {
            matches!(
                waku.transcript_commit_details.get(&reference),
                Some(TranscriptCommitDetail::Ready(entry, path))
                    if entry.subject == subject && path == &project.path
            )
        });
        let position = read_app(vcx, &view, |waku| {
            let registry = waku.transcript_selection.registry.borrow();
            registry
                .entries()
                .iter()
                .find_map(|entry| {
                    let (range, _) = entry
                        .commit_refs
                        .iter()
                        .find(|(_, key)| key == &reference)?;
                    crate::md::render::text_range_bounds(&entry.geometry, range)
                        .first()
                        .map(|bounds| bounds.center())
                })
                .expect("Boss Chat commit link has text bounds")
        });
        vcx.simulate_mouse_move(position, None, gpui::Modifiers::none());
        vcx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(400));
        wait_for(vcx, &view, |waku| {
            waku.transcript_commit_hover
                .as_ref()
                .is_some_and(|hover| hover.open && hover.sha == reference)
        });

        vcx.simulate_click(position, gpui::Modifiers::none());
        wait_for(vcx, &view, |waku| {
            waku.right_panel_diff_snapshot.is_some()
                && waku.right_panel_diff_commit.as_ref().is_some_and(|commit| {
                    commit.sha == sha
                        && commit.workspace == project.path
                        && commit.daemon == Some(DaemonKey::Local)
                })
        });
    }

    #[gpui::test]
    fn boss_commits_tab_searches_subjects_and_opens_landed_review(cx: &mut gpui::TestAppContext) {
        use super::super::{RightPanelSurface, SessionActivationTransition};
        use gpui::Focusable;
        use waku_client::workspace::{
            ReviewDiffData, ReviewDiffSource, WorkspaceOperation, WorkspaceResult,
        };
        use waku_protocol::landing::SubmittedCommit;

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let project_id = project.id;
        let mut boss = AgentSession::new(project_id, ProviderKind::Codex);
        boss.boss_managed = true;
        let boss_id = boss.id;
        let review_path = dir.join("landed");
        let review_sha = "2".repeat(40);
        let remote_id = Uuid::new_v4();
        let remote_key = waku_client::DaemonKey::Remote(remote_id);
        let daemon = FakeDaemon::start(
            dir.clone(),
            project.clone(),
            vec![boss],
            boss_state(Some(boss_id), Vec::new()),
        );
        let local_path = review_path.clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            matches!(command, Command::ListSubmittedCommits).then(|| ResponseOutcome::Ok {
                payload: ResponsePayload::SubmittedCommits {
                    commits: vec![SubmittedCommit {
                        project_id,
                        project_name: "Local project".into(),
                        workspace: local_path.clone(),
                        task_id: None,
                        submitted_at: unix_time(),
                        sha: "1".repeat(40),
                        subject: "Local update".into(),
                        body: String::new(),
                        additions: 1,
                        deletions: 0,
                        web_url: None,
                    }],
                },
            })
        }));
        let remote = FakeDaemon::start(dir, project, Vec::new(), boss_state(None, Vec::new()));
        let recorded_path = review_path.clone();
        let recorded_sha = review_sha.clone();
        *remote.response_hook.lock() = Some(Arc::new(move |_, command| {
            let payload = match command {
                Command::ListSubmittedCommits => ResponsePayload::SubmittedCommits {
                    commits: vec![SubmittedCommit {
                        project_id,
                        project_name: "Landed project".into(),
                        workspace: recorded_path.clone(),
                        task_id: None,
                        submitted_at: unix_time() - 28 * 24 * 60 * 60,
                        sha: recorded_sha.clone(),
                        subject: "Preserve release filters".into(),
                        body: "Body-only search term".into(),
                        additions: 42,
                        deletions: 5,
                        web_url: None,
                    }],
                },
                Command::Workspace {
                    operation: WorkspaceOperation::CommitDiff { cwd, sha },
                } => {
                    assert_eq!(cwd, &recorded_path);
                    assert_eq!(sha, &recorded_sha);
                    ResponsePayload::Workspace {
                        result: WorkspaceResult::ReviewDiff {
                            data: ReviewDiffData {
                                source: ReviewDiffSource::Commit,
                                numstat: String::new(),
                                patch: String::new(),
                                complete_context: true,
                            },
                        },
                    }
                }
                _ => return None,
            };
            Some(ResponseOutcome::Ok { payload })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let remote_supervisor =
            DaemonSupervisor::connect(&remote.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        wait_for(vcx, &view, |waku| {
            !waku.boss_ui.states.is_empty() && waku.state.sessions.iter().any(|s| s.id == boss_id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            crate::input::init(cx);
            crate::ui::menu::init(cx);
            crate::ui::project_picker::init(cx);
            waku.daemons.add_remote(remote_id, remote_supervisor);
            waku.state.boss_intro_dismissed = true;
            waku.request_session_activation(boss_id, SessionActivationTransition::Visit, cx);
            assert_eq!(
                waku.right_panel_surfaces[..3],
                [
                    RightPanelSurface::Goals,
                    RightPanelSurface::Resources,
                    RightPanelSurface::BossCommits,
                ]
            );
            waku.set_right_panel_visible(true, cx);
            waku.right_panel_slide = None;
            waku.right_panel_width = 600.0;
            waku.right_panel_rendered_width = 600.0;
        });

        click(vcx, "boss-commits-tab");
        assert_eq!(
            read_app(vcx, &view, |waku| waku
                .active_right_panel_surface()
                .cloned()),
            Some(RightPanelSurface::BossCommits),
        );
        wait_for(vcx, &view, |waku| {
            waku.boss_commit_result_count() == Some(2)
        });
        update_app(vcx, &view, |waku, window, cx| {
            window.focus(&waku.boss_commits_search.read(cx).focus_handle(cx), cx);
        });
        vcx.simulate_keystrokes("b o d y");
        assert_eq!(
            read_app(vcx, &view, Waku::boss_commit_result_count),
            Some(0)
        );
        vcx.simulate_keystrokes("secondary-a f i l t e r s");
        assert_eq!(
            read_app(vcx, &view, Waku::boss_commit_result_count),
            Some(1)
        );

        let row = selector(format!(
            "boss-commit-{remote_key:?}-{project_id}-{review_sha}"
        ));
        click(vcx, row);
        wait_for(vcx, &view, |waku| waku.right_panel_diff_snapshot.is_some());
        read_app(vcx, &view, |waku| {
            assert_eq!(
                waku.active_right_panel_surface(),
                Some(&RightPanelSurface::Diff)
            );
            let commit = waku.right_panel_diff_commit.as_ref().unwrap();
            assert_eq!(commit.sha, review_sha);
            assert_eq!(commit.workspace, review_path);
            assert_eq!(commit.daemon, Some(remote_key));
        });

        click(vcx, "boss-commits-tab");
        assert_eq!(
            read_app(vcx, &view, Waku::boss_commit_result_count),
            Some(1)
        );
        update_app(vcx, &view, |waku, window, cx| {
            window.focus(&waku.boss_commits_search.read(cx).focus_handle(cx), cx);
            assert_eq!(waku.boss_commits_search.read(cx).content(), "filters");
        });
        vcx.simulate_keystrokes("tab");
        update_app(vcx, &view, |waku, window, cx| {
            let project = waku.project_picker_handle("boss-commits-project", cx);
            assert!(project.menu().trigger_focus_handle().is_focused(window));
        });
        vcx.simulate_keystrokes("tab");
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |waku| {
            waku.active_right_panel_surface() == Some(&RightPanelSurface::Diff)
        });
    }

    #[gpui::test]
    fn boss_task_handoff_opens_employee_chat(cx: &mut gpui::TestAppContext) {
        use super::super::{NavigationLocation, RightPanelSurface, SessionActivationTransition};
        use waku_client::boss::{BossOperation, BossResult};
        use waku_protocol::boss::BossTaskHandoff;

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut boss = AgentSession::new(project.id, ProviderKind::Codex);
        boss.boss_managed = true;
        let mut employee = AgentSession::new(project.id, ProviderKind::Codex);
        employee.boss_managed = true;
        let archived_at = unix_time();
        employee.archived_at = Some(archived_at);
        let employee_id = employee.id;
        let boss_id = boss.id;
        let row = BossTaskHandoff {
            session_id: employee_id,
            project_id: project.id,
            project_name: "goddard".into(),
            job_title: "Fix project filters".into(),
            outcome: None,
            stopped_at: unix_time().saturating_sub(42 * 60),
            workspace_unavailable: false,
        };
        let daemon = FakeDaemon::start(
            dir,
            project,
            vec![boss, employee],
            boss_state(Some(boss_id), Vec::new()),
        );
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            matches!(
                command,
                Command::Boss {
                    operation: BossOperation::TaskHandoffs
                }
            )
            .then(|| ResponseOutcome::Ok {
                payload: ResponsePayload::Boss {
                    result: BossResult::TaskHandoffs {
                        rows: vec![row.clone()],
                    },
                },
            })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        wait_for(vcx, &view, |waku| {
            !waku.boss_ui.states.is_empty()
                && waku
                    .state
                    .sessions
                    .iter()
                    .any(|session| session.id == employee_id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            cx.set_reduce_motion(true);
            waku.request_session_activation(boss_id, SessionActivationTransition::Visit, cx);
            waku.open_right_panel_surface(RightPanelSurface::Goals, cx);
            let saved_tab = waku.right_panel_active_surface.unwrap() + 1;
            waku.right_panel_surfaces
                .insert(saved_tab, RightPanelSurface::SideChat(employee_id));
            waku.right_panel_active_surface = Some(saved_tab);
            waku.remove_legacy_boss_panel_tabs(cx);
            assert_eq!(
                waku.active_right_panel_surface(),
                Some(&RightPanelSurface::Goals)
            );
            assert!(
                waku.state
                    .sessions
                    .iter()
                    .any(|session| session.id == employee_id)
            );
            waku.right_panel_slide = None;
        });
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        update_app(vcx, &view, |waku, window, cx| {
            let key = waku.boss_chat_key().unwrap();
            let focus = &waku.boss_ui.task_handoffs[&key].mode_focus.as_ref().unwrap()[1];
            window.focus(focus, cx);
        });
        vcx.simulate_keystrokes("enter");
        assert!(read_app(vcx, &view, |waku| {
            let key = waku.boss_chat_key().unwrap();
            waku.boss_ui.task_handoffs[&key].selected
        }));

        let employee_row = selector(format!("boss-handoff-{employee_id}"));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !card_painted(vcx, employee_row) {
            vcx.update(|window, cx| window.simulate_next_frame(cx));
            assert!(
                Instant::now() < deadline,
                "handoff row did not appear (request sent: {})",
                daemon.commands.lock().iter().any(|record| matches!(
                    record.command,
                    Command::Boss { operation: BossOperation::TaskHandoffs }
                )),
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        update_app(vcx, &view, |waku, window, cx| {
            let key = waku.boss_chat_key().unwrap();
            let focus = &waku.boss_ui.task_handoffs[&key].row_focus[&employee_id];
            window.focus(focus, cx);
        });
        vcx.simulate_keystrokes("enter");
        read_app(vcx, &view, |waku| {
            assert_eq!(waku.state.selected_session, Some(employee_id));
            assert_eq!(
                waku.selected_session()
                    .and_then(|session| session.archived_at),
                Some(archived_at)
            );
            assert!(
                !waku
                    .right_panel_surfaces
                    .contains(&RightPanelSurface::SideChat(employee_id))
            );
            assert_eq!(
                waku.session_navigation.back_target(),
                Some(NavigationLocation::Task(boss_id))
            );
        });
    }

    #[gpui::test]
    fn boss_tasks_open_original_coordinator_for_stale_blocked_outcome(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::{NavigationLocation, RightPanelSurface, SessionActivationTransition};
        use waku_client::boss::{
            Assignment, AssignmentSettle, AssignmentVerdict, BossOutcome, EmployeeLifecycle,
        };

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut boss = AgentSession::new(project.id, ProviderKind::Codex);
        boss.boss_managed = true;
        boss.begin_turn("Check the outcome");
        let mut employee = AgentSession::new(project.id, ProviderKind::Codex);
        employee.boss_managed = true;
        let mut coordinator = AgentSession::new(project.id, ProviderKind::Codex);
        coordinator.boss_managed = true;
        let original_prompt = "Check release packaging";
        coordinator.begin_turn(original_prompt);
        coordinator.finish_active_turn(TurnStatus::Completed);
        coordinator.archived_at = Some(unix_time());
        let mut later_coordinator = AgentSession::new(project.id, ProviderKind::Codex);
        later_coordinator.boss_managed = true;
        let coordinator_id = coordinator.id;
        let employee_id = employee.id;
        let boss_id = boss.id;
        let stale = unix_time() - 11 * 24 * 60 * 60;
        let outcome_id = Uuid::new_v4();
        let mut retired = employee_record(employee_id, boss_id, "Ana", "Verify the result");
        retired.state = EmployeeLifecycle::Expired.into();
        retired.expired_at = Some(stale);
        retired.blocker = Some("Provider unavailable".into());
        retired.assignment = Some(Assignment {
            outcome_id,
            delivery: None,
            after_success: String::new(),
            finishes_outcome: true,
            prerequisites: Vec::new(),
        });
        let mut outcome: BossOutcome = serde_json::from_value(serde_json::json!({
            "id": outcome_id,
            "outcome": "Verify the release",
            "reminderCoordinator": coordinator_id,
            "createdAt": stale,
            "lastActivityAt": stale,
            "assignments": [{
                "session": employee_id,
                "generation": 1,
                "identity": retired.identity.clone(),
                "assignedAt": stale
            }]
        }))
        .unwrap();
        outcome.assignments[0].settled = Some(AssignmentSettle {
            verdict: AssignmentVerdict::Failed,
            cause: None,
            blocked: true,
            at: Some(stale),
        });
        let mut state = boss_state(Some(boss_id), Vec::new());
        state.chat_requests.push(
            serde_json::from_value(serde_json::json!({
                "id": Uuid::new_v4(),
                "projectId": project.id,
                "version": 1,
                "status": "blocked",
                "bossSessions": [coordinator_id],
                "coordinatorSession": coordinator_id,
                "employees": []
            }))
            .unwrap(),
        );
        state.chat_requests.push(
            serde_json::from_value(serde_json::json!({
                "id": Uuid::new_v4(),
                "projectId": project.id,
                "version": 1,
                "status": "blocked",
                "bossSessions": [later_coordinator.id],
                "coordinatorSession": later_coordinator.id,
                "employees": [employee_id]
            }))
            .unwrap(),
        );
        state.retired_employees = Arc::new(vec![retired]);
        state.outcomes.push(outcome);
        let daemon = FakeDaemon::start(
            dir,
            project,
            vec![boss, employee, coordinator, later_coordinator],
            state,
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        wait_for(vcx, &view, |waku| {
            waku.boss_ui
                .outcome_rows
                .values()
                .flat_map(|rows| rows.iter())
                .any(|row| row.outcome.id == outcome_id && row.attention)
                && waku
                    .state
                    .sessions
                    .iter()
                    .any(|session| session.id == employee_id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            cx.set_reduce_motion(true);
            waku.request_session_activation(boss_id, SessionActivationTransition::Visit, cx);
            waku.open_right_panel_surface(RightPanelSurface::Goals, cx);
            waku.right_panel_slide = None;
        });
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        update_app(vcx, &view, |waku, window, cx| {
            let key = waku.boss_chat_key().unwrap();
            assert!(
                !waku
                    .boss_ui
                    .goals_focus_handles
                    .contains_key(&(key, outcome_id))
            );
            window.focus(waku.boss_ui.goals_old_focus.as_ref().unwrap(), cx);
        });
        vcx.simulate_keystrokes("enter");
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        assert!(read_app(vcx, &view, |waku| {
            let key = waku.boss_chat_key().unwrap();
            waku.boss_ui
                .goals_focus_handles
                .contains_key(&(key, outcome_id))
        }));
        vcx.simulate_keystrokes("space");
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        assert!(!read_app(vcx, &view, |waku| {
            let key = waku.boss_chat_key().unwrap();
            waku.boss_ui
                .goals_focus_handles
                .contains_key(&(key, outcome_id))
        }));
        vcx.simulate_keystrokes("enter");
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        update_app(vcx, &view, |waku, window, cx| {
            let key = waku.boss_chat_key().unwrap();
            let focus = &waku.boss_ui.goals_focus_handles[&(key, outcome_id)];
            window.focus(focus, cx);
        });
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |waku| {
            waku.transcript_session().is_some_and(|session| {
                session.id == coordinator_id && waku.session_detail_is_ready(session)
            })
        });
        read_app(vcx, &view, |waku| {
            assert_eq!(waku.active_boss_request_session(), Some(coordinator_id));
            assert!(!waku.right_panel_content_visible());
            let session = waku.transcript_session().unwrap();
            assert!(session.archived_at.is_some());
            assert!(
                session
                    .messages
                    .iter()
                    .any(|message| message.content == original_prompt)
            );
            assert_eq!(
                waku.session_navigation.back_target(),
                Some(NavigationLocation::Task(boss_id))
            );
        });
        assert!(daemon.commands_for(Uuid::nil()).iter().any(|command| matches!(
            command,
            Command::HydrateSession { session_id } if *session_id == coordinator_id
        )));
    }

    #[gpui::test]
    fn auto_start_records_the_started_model_after_a_route_or_fallback(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::model::ProviderProbe;
        use waku_protocol::routing::{RouteDecision, RouteTarget};

        cx.skip_drawing();
        let (_env, directory) = isolated_env();
        let project = Project::from_path(directory.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let daemon = FakeDaemon::start(
            directory,
            project.clone(),
            Vec::new(),
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        for (routed_provider, expected_model, expected_reason) in [
            (ProviderKind::Codex, "routed-model", "class-map"),
            (
                ProviderKind::Claude,
                "draft-model",
                "routed-provider-unavailable",
            ),
        ] {
            let mut session = AgentSession::new(project.id, ProviderKind::Codex);
            session.auto_route = true;
            session.model = Some("draft-model".into());
            session.begin_turn("First prompt");
            let session_id = session.id;
            *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
                let payload = match command {
                    Command::RouteTask { .. } => ResponsePayload::RouteDecision {
                        decision: RouteDecision {
                            target: RouteTarget {
                                provider: routed_provider,
                                model: Some("routed-model".into()),
                                effort: None,
                            },
                            class: None,
                            applied_class: None,
                            class_confidence: None,
                            phased: false,
                            reason: "class-map".into(),
                            backend: None,
                            eval_latency_ms: None,
                        },
                    },
                    Command::SaveTaskState { sessions, .. } => {
                        let session = sessions.iter().find(|session| session.id == session_id)?;
                        assert!(session.auto_route);
                        assert!(session.route_decision.is_none());
                        assert_eq!(session.model.as_deref(), Some(expected_model));
                        ResponsePayload::TaskStateSaved {
                            sessions: sessions.clone(),
                        }
                    }
                    Command::Start { options } => {
                        assert_eq!(options.model.as_deref(), Some(expected_model));
                        ResponsePayload::Started {
                            supports_steer: false,
                            supports_user_input_actions: false,
                        }
                    }
                    _ => return None,
                };
                Some(ResponseOutcome::Ok { payload })
            }));
            let plan = update_app(vcx, &view, |waku, _, _| {
                waku.probes.insert(
                    waku_client::DaemonKey::Local,
                    vec![ProviderProbe {
                        provider: ProviderKind::Codex,
                        installed: true,
                        path: Some("controlled-provider".into()),
                        models: Vec::new(),
                        agent_presets: Vec::new(),
                    }],
                );
                waku.route_start_plan_for_session(
                    &session,
                    "First prompt".into(),
                    &project,
                    project.path.clone(),
                )
                .unwrap()
            });
            let (started, driver) = plan
                .route_and_start(
                    project.path.clone(),
                    &None,
                    Some((project.clone(), session)),
                )
                .unwrap();
            assert_eq!(
                started.decision.target.model.as_deref(),
                Some(expected_model)
            );
            assert_eq!(started.decision.reason, expected_reason);
            driver.handle.close();
        }
    }

    fn model_selection_app(
        cx: &mut gpui::TestAppContext,
        skip_drawing: bool,
    ) -> (
        parking_lot::MutexGuard<'static, ()>,
        FakeDaemon,
        DaemonSupervisor,
        Entity<Waku>,
        &'static mut VisualTestContext,
        Uuid,
        Uuid,
    ) {
        if skip_drawing {
            cx.skip_drawing();
        }
        let (env, directory) = isolated_env();
        let project = Project::from_path(directory.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let mut session = AgentSession::new(project.id, ProviderKind::Claude);
        let session_id = session.id;
        session.model = Some("previous-model".into());
        let daemon = FakeDaemon::start(
            directory,
            project.clone(),
            vec![session],
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor.clone());
        wait_for(vcx, &view, |waku| {
            waku.state.sessions.iter().any(|s| s.id == session_id)
        });
        // Private tasks have no durable catalog row. The fixture's session
        // model tracks provider execution; publishing it as saved metadata
        // would turn an old activation into a spurious user selection.
        let catalog_project = project.clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            matches!(command, Command::LoadTaskState).then(|| ResponseOutcome::Ok {
                payload: ResponsePayload::TaskState {
                    projects: vec![catalog_project.clone()],
                    sessions: Vec::new(),
                    default_cwd: catalog_project.path.clone(),
                    projectless_root: waku_client::projectless::workspace_root(),
                },
            })
        }));
        let runtime_id = Uuid::new_v4();
        update_app(vcx, &view, |waku, _, _| {
            let session = waku.state.session_mut(session_id).unwrap();
            session.detail_loaded = true;
            // These command/state checks leave Git checkpoint behavior to its
            // existing tests; no filesystem dependency controls their schedule.
            session.incognito = true;
            session.auto_route = false;
            waku.state.selected_session = Some(session_id);
            waku.state.selected_project = Some(project.id);
            waku.model_picker_target = super::super::model_picker::ModelPickerTarget::Composer;
            let runtime = attach_runtime(waku, &supervisor, session_id, runtime_id);
            waku.runtimes.insert(session_id, runtime);
        });
        (env, daemon, supervisor, view, vcx, session_id, runtime_id)
    }

    #[gpui::test]
    fn agent_created_task_does_not_replace_new_task_defaults(cx: &mut gpui::TestAppContext) {
        let (_env, _daemon, _supervisor, view, vcx, session_id, _) = model_selection_app(cx, true);
        check_new_task_defaults(view, vcx, session_id, false);
    }

    #[gpui::test]
    fn boss_chat_does_not_replace_new_task_defaults(cx: &mut gpui::TestAppContext) {
        let (_env, _daemon, _supervisor, view, vcx, session_id, _) = model_selection_app(cx, true);
        check_new_task_defaults(view, vcx, session_id, true);
    }

    fn check_new_task_defaults(
        view: Entity<Waku>,
        vcx: &mut VisualTestContext,
        session_id: Uuid,
        boss: bool,
    ) {
        update_app(vcx, &view, |waku, window, cx| {
            waku.state.last_provider = ProviderKind::Codex;
            waku.state.last_model = Some("user-model".into());
            waku.state.last_reasoning_effort = Some("low".into());
            let session = waku.state.session_mut(session_id).unwrap();
            session.agent_created = !boss;
            session.boss_managed = boss;

            waku.state.selected_session = None;
            waku.select_session(session_id, cx);
            assert_eq!(waku.state.selected_session, Some(session_id));
            assert_eq!(waku.state.last_model.as_deref(), Some("user-model"));
            waku.choose_model(
                ProviderKind::Claude,
                "agent-model".into(),
                None,
                false,
                window,
                cx,
            );
            waku.set_reasoning_effort("high".into(), cx);

            let session = waku
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .unwrap();
            assert_eq!(session.model.as_deref(), Some("agent-model"));
            assert_eq!(session.reasoning_effort.as_deref(), Some("high"));
            assert_eq!(waku.state.last_provider, ProviderKind::Codex);
            assert_eq!(waku.state.last_model.as_deref(), Some("user-model"));
            assert_eq!(waku.state.last_reasoning_effort.as_deref(), Some("low"));

            let project_id = session.project_id;
            waku.state
                .remember_project_runtime_mode(project_id, RuntimeMode::Ask);
            let session = waku.state.session_mut(session_id).unwrap();
            session.incognito = false;
            session.runtime_mode = RuntimeMode::FullAccess;
            session.begin_turn("Start delegated work");
            let mut runtime = waku.runtimes.remove(&session_id).unwrap();
            waku.handle_driver_event(session_id, &mut runtime, DriverEvent::TurnStarted, true, cx);
            waku.runtimes.insert(session_id, runtime);

            let draft = waku.state.new_session(project_id, waku.state.last_provider);
            assert_eq!(draft.runtime_mode, RuntimeMode::Ask);
            assert_eq!(draft.model.as_deref(), Some("user-model"));
            assert_eq!(draft.reasoning_effort.as_deref(), Some("low"));
        });
    }

    #[gpui::test]
    fn working_indicator_follows_live_and_finished_tool_calls(cx: &mut gpui::TestAppContext) {
        use waku_client::persistence::ToolCallVisibility;

        let (_env, _daemon, _supervisor, view, vcx, session_id, _) = model_selection_app(cx, true);
        update_app(vcx, &view, |waku, _, _| {
            waku.state.tool_call_visibility = ToolCallVisibility::ShowAll;
            let session = waku.state.session_mut(session_id).unwrap();
            session.begin_turn("Check status");
            session.status = SessionStatus::Working;
            push_transcript_activity(
                session,
                ActivityItem::new(None, ActivityKind::Command, "git status", None, false),
                true,
            );
            for complete in [false, true] {
                let session = waku.state.session_mut(session_id).unwrap();
                session.transcript_blocks[0].activities[0].complete = complete;
                assert!(waku.selected_transcript_row_kinds().ends_with(&[
                    TranscriptRowKind::TurnBlock(0),
                    TranscriptRowKind::WorkingIndicator,
                ]));
            }
        });
    }

    #[gpui::test]
    fn delayed_provider_activation_cannot_replace_a_newer_selected_model(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, daemon, _supervisor, view, vcx, session_id, runtime_id) =
            model_selection_app(cx, true);
        update_app(vcx, &view, |waku, window, cx| {
            waku.choose_model(
                ProviderKind::Claude,
                "selected-model".into(),
                None,
                false,
                window,
                cx,
            );
        });
        wait_for(vcx, &view, |waku| {
            waku.runtimes
                .get(&session_id)
                .is_some_and(|runtime| runtime.options_in_flight.is_none())
        });
        // An activation from the preceding turn can arrive after a newer
        // selection is accepted for the next turn. It is effective-state
        // evidence, not a new user choice.
        daemon.send_event(
            session_id,
            runtime_id,
            1,
            waku_client::event_to_wire(DriverEvent::ConfigActivated {
                generation: 1,
                revision: 1,
                boundary: waku_protocol::model::ConfigActivationBoundary::NextTurn,
                provider: Some("claude".into()),
                model: Some("previous-model".into()),
                reasoning_effort: None,
            })
            .unwrap(),
        );
        wait_for(vcx, &view, |waku| {
            waku.state
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .is_some_and(|session| session.config_activation.is_some())
        });
        update_app(vcx, &view, |waku, _, cx| {
            waku.submit_submission_for_session(
                session_id,
                ComposerSubmission::plain("keep the model I selected".into()),
                cx,
            );
        });
        wait_for(vcx, &view, |_| {
            daemon
                .commands
                .lock()
                .iter()
                .any(|record| record.executed_prompt)
        });
        let commands = daemon.commands.lock();
        let prompt = commands
            .iter()
            .find(|record| record.executed_prompt)
            .unwrap();
        assert_eq!(
            prompt.model_at_execution.as_deref(),
            Some("selected-model"),
            "a delayed provider activation erased the newer user selection"
        );
    }

    #[gpui::test]
    fn selected_model_precedes_an_immediate_prompt(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, _supervisor, view, vcx, session_id, _) = model_selection_app(cx, true);
        update_app(vcx, &view, |waku, window, cx| {
            let began = Instant::now();
            waku.choose_model(
                ProviderKind::Claude,
                "selected-model".into(),
                None,
                false,
                window,
                cx,
            );
            waku.submit_submission_for_session(
                session_id,
                ComposerSubmission::plain("use my selected model".into()),
                cx,
            );
            assert!(began.elapsed() < Duration::from_millis(250));
            let session = waku
                .state
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap();
            assert_eq!(session.model.as_deref(), Some("selected-model"));
            let queued = session
                .queued_messages
                .first()
                .expect("waiting prompt was not admitted");
            assert_eq!(
                queued
                    .configuration
                    .as_ref()
                    .unwrap()
                    .options
                    .model
                    .as_deref(),
                Some("selected-model")
            );
            assert!(
                !daemon
                    .commands
                    .lock()
                    .iter()
                    .any(|record| record.executed_prompt)
            );
        });
        wait_for(vcx, &view, |_| {
            daemon
                .commands
                .lock()
                .iter()
                .any(|record| record.session_id == session_id && record.executed_prompt)
        });
        let commands = daemon.commands.lock();
        let prompt = commands
            .iter()
            .find(|record| record.session_id == session_id && record.executed_prompt)
            .unwrap();
        assert_eq!(
            prompt.model_at_execution.as_deref(),
            Some("selected-model"),
            "accepted prompt used stale settings"
        );
    }

    #[gpui::test]
    fn selected_model_survives_ordinary_task_owner_validation(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, _supervisor, view, vcx, session_id, runtime_id) =
            model_selection_app(cx, true);
        let canonical = daemon.sessions.lock()[0].clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            if matches!(command, Command::CheckSubmission { .. }) {
                return Some(checked_submission(&canonical, Some(runtime_id), false));
            }
            matches!(command, Command::AttachSession).then(|| ResponseOutcome::Ok {
                payload: ResponsePayload::SessionRuntime {
                    runtime_id: Some(runtime_id),
                    supports_steer: false,
                    supports_user_input_actions: false,
                },
            })
        }));
        let preview_id = update_app(vcx, &view, |waku, window, cx| {
            waku.state.session_mut(session_id).unwrap().incognito = false;
            waku.choose_model(ProviderKind::Claude, "selected-model".into(), None, false, window, cx);
            waku.submit_submission_for_session(
                session_id,
                ComposerSubmission::plain("validate the owner and my chosen model".into()),
                cx,
            );
            let preview = waku.pending_transcript_prompts(session_id).next().unwrap();
            assert_eq!(
                preview.visible_content(),
                "validate the owner and my chosen model"
            );
            assert!(waku.selected_transcript_row_kinds().ends_with(&[
                TranscriptRowKind::PendingPrompt(preview.id),
                TranscriptRowKind::WorkingIndicator,
            ]));
            assert!(
                !daemon
                    .commands
                    .lock()
                    .iter()
                    .any(|record| record.executed_prompt)
            );
            preview.id
        });
        wait_for(vcx, &view, |_| {
            daemon
                .commands
                .lock()
                .iter()
                .any(|record| record.executed_prompt)
        });
        read_app(vcx, &view, |waku| {
            assert!(waku.pending_transcript_prompts(session_id).next().is_none());
            let session = waku
                .state
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap();
            let user_messages: Vec<_> = session
                .messages
                .iter()
                .filter(|message| message.role == MessageRole::User)
                .collect();
            assert_eq!(user_messages.len(), 1);
            assert_eq!(user_messages[0].id, preview_id);
        });
        let commands = daemon.commands.lock();
        let executions: Vec<_> = commands.iter().filter(|record| record.executed_prompt).collect();
        assert_eq!(executions.len(), 1);
        assert_eq!(executions[0].model_at_execution.as_deref(), Some("selected-model"));
    }

    #[gpui::test]
    fn queued_follow_up_is_visible_before_daemon_ack(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, _supervisor, view, vcx, session_id, _) = model_selection_app(cx, true);
        let message_id = update_app(vcx, &view, |waku, _, cx| {
            let session = waku.state.session_mut(session_id).unwrap();
            session.incognito = false;
            session.begin_turn("active prompt");
            session.status = SessionStatus::Working;
            // This test uses a saved task. Keep the daemon's catalog in
            // sync so a refresh cannot prune the formerly private fixture.
            daemon.sessions.lock()[0] = session.clone();
            *daemon.response_hook.lock() = None;
            assert!(!waku.queued_messages_visible());

            waku.enqueue_follow_up_submission(
                session_id,
                ComposerSubmission::plain("this should show immediately".into()),
                cx,
            );
            let session = waku
                .state
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap();
            assert!(session.queued_messages.is_empty());
            assert!(waku.queued_messages_visible());
            waku.pending_desktop_queue_writes[&session_id][0].id
        });
        wait_for(vcx, &view, |waku| {
            !waku.pending_desktop_queue_writes.contains_key(&session_id)
        });
        read_app(vcx, &view, |waku| {
            let session = waku
                .state
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap();
            assert_eq!(session.queued_messages.len(), 1);
            assert_eq!(session.queued_messages[0].id, message_id);
            assert!(waku.queued_messages_visible());
        });
    }

    #[gpui::test]
    fn queued_follow_up_edit_before_ack_preserves_existing_draft(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, _supervisor, view, vcx, session_id, _) = model_selection_app(cx, true);
        update_app(vcx, &view, |waku, window, cx| {
            let session = waku.state.session_mut(session_id).unwrap();
            session.incognito = false;
            session.begin_turn("active prompt");
            session.status = SessionStatus::Working;
            daemon.sessions.lock()[0] = session.clone();
            *daemon.response_hook.lock() = None;
            waku.enqueue_follow_up_submission(
                session_id,
                ComposerSubmission::plain("edit me".into()),
                cx,
            );
            let id = waku.pending_desktop_queue_writes[&session_id][0].id;
            waku.composer.update(cx, |input, cx| input.set_content("keep me", cx));
            waku.edit_queued_message(session_id, id, window, cx);
            waku.edit_queued_message(session_id, id, window, cx);
        });
        wait_for(vcx, &view, |waku| !waku.queued_messages_visible());
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.composer.read(cx).content(cx), "edit me");
            assert_eq!(waku.state.saved_drafts[0].draft.text, "keep me");
        });
    }

    #[gpui::test]
    fn hidden_task_sends_queued_follow_up_after_natural_completion(cx: &mut gpui::TestAppContext) {
        cx.skip_drawing();
        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.auto_route = false;
        session.begin_turn("First prompt");
        session.mark_active_turn_provider_started();
        session.status = SessionStatus::Working;
        let session_id = session.id;
        let follow_up = "Follow-up while away";
        let mut queued = QueuedMessage::new(follow_up);
        queued.durable = true;
        session.queued_messages.push(queued);
        // The test owns runtime attachment. An idle catalog row keeps the
        // startup refresh from independently subscribing to the same runtime.
        let mut catalog_session = session.list_projection();
        catalog_session.status = SessionStatus::Idle;
        let daemon = FakeDaemon::start_with_task_views(
            dir,
            project.clone(),
            vec![catalog_session],
            boss_state(None, Vec::new()),
            true,
        );
        let runtime_id = Uuid::new_v4();
        let canonical = daemon.sessions.lock()[0].clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            if matches!(command, Command::CheckSubmission { .. }) {
                return Some(checked_submission(&canonical, Some(runtime_id), false));
            }
            matches!(command, Command::AttachSession).then(|| ResponseOutcome::Ok {
                payload: ResponsePayload::SessionRuntime {
                    runtime_id: Some(runtime_id),
                    supports_steer: false,
                    supports_user_input_actions: false,
                },
            })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor.clone());
        update_app(vcx, &view, |waku, _, _| {
            waku.state.projects = vec![project];
            waku.state.sessions = vec![session.clone()];
            waku.state.selected_session = None;
            waku.state.recent_transcript_limit = 0;
            let mut runtime = attach_runtime(waku, &supervisor, session_id, runtime_id);
            runtime.detail_visible = Some(true);
            waku.runtimes.insert(session_id, runtime);
            assert!(!waku.task_detail_interested(session_id));
        });
        wait_for(vcx, &view, |_| {
            daemon.commands.lock().iter().any(|record| {
                record.session_id == session_id
                    && matches!(record.command, Command::SetTaskView { detail: false, .. })
            })
        });
        let mut hidden_session = session.list_projection();
        hidden_session.turns = session.turns.clone();
        hidden_session.queued_messages = session.queued_messages.clone();
        let hidden = waku_protocol::event_to_wire(DriverEvent::TaskViewSnapshot {
            session: Box::new(hidden_session),
            detail: false,
            settle: false,
        })
        .unwrap();
        daemon.send_event(session_id, runtime_id, 1, hidden);
        wait_for(vcx, &view, |waku| {
            waku.runtimes[&session_id].detail_visible == Some(false)
        });
        assert!(
            !daemon
                .commands
                .lock()
                .iter()
                .any(|record| record.executed_prompt),
            "the follow-up must wait for the current turn to finish"
        );

        session.finish_active_turn(TurnStatus::Completed);
        session.status = SessionStatus::Idle;
        let mut finish = waku_protocol::event_to_wire(DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        })
        .unwrap();
        finish.payload["taskSnapshot"] = serde_json::to_value(session).unwrap();
        daemon.send_event(session_id, runtime_id, 2, finish);
        wait_for(vcx, &view, |_| {
            daemon.commands.lock().iter().any(|record| {
                record.session_id == session_id
                    && record.runtime_id == runtime_id
                    && record.executed_prompt
                    && matches!(&record.command, Command::Prompt { prompt, .. }
                        | Command::PromptWithConfiguration { prompt, .. } if prompt == follow_up)
            })
        });
    }

    #[gpui::test]
    fn stopped_turn_keeps_follow_ups_until_explicit_steer_finishes(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, _supervisor, view, vcx, session_id, runtime_id) =
            model_selection_app(cx, true);
        let mut parked = QueuedMessage::new("keep this queued");
        parked.durable = true;
        let steer = QueuedMessage::new("send this first");
        let steer_id = steer.id;
        update_app(vcx, &view, |waku, _, cx| {
            let session = waku.state.session_mut(session_id).unwrap();
            session.begin_turn("active prompt");
            session.mark_active_turn_provider_started();
            session.status = SessionStatus::Working;
            assert!(append_queued_steer_preview(session, &steer));
            session.queued_messages = vec![parked, steer];
            waku.cancel_session_turn(session_id, cx);
            assert!(waku.session_is_draining_cancel(session_id));
        });
        let finish = || {
            waku_client::event_to_wire(DriverEvent::TurnFinished {
                success: true,
                summary: None,
                summary_i18n: None,
            })
            .unwrap()
        };
        daemon.send_event(session_id, runtime_id, 1, finish());
        wait_for(vcx, &view, |waku| {
            !waku.session_is_draining_cancel(session_id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            waku.drain_queued_message(session_id, cx);
            let session = waku.state.session_mut(session_id).unwrap();
            assert_eq!(
                session.turns.last().unwrap().status,
                TurnStatus::Interrupted
            );
            assert_eq!(session.queued_messages.len(), 2);
            assert!(session.messages.iter().all(|message| message.id != steer_id));
            assert_eq!(session.status, SessionStatus::Idle);
            waku.steer_queued_message(session_id, steer_id, cx);
        });
        let sent_count = || {
            daemon
                .commands
                .lock()
                .iter()
                .filter(|record| record.executed_prompt)
                .count()
        };
        wait_for(vcx, &view, |waku| {
            sent_count() == 1
                && waku.state.sessions.iter().any(|session| {
                    session.id == session_id
                        && session
                            .messages
                            .iter()
                            .any(|message| message.content == "send this first")
                        && session.queued_messages.len() == 1
                })
        });
        daemon.send_event(session_id, runtime_id, 2, finish());
        wait_for(vcx, &view, |waku| {
            sent_count() == 2
                && waku.state.sessions.iter().any(|session| {
                    session.id == session_id
                        && session
                            .messages
                            .iter()
                            .any(|message| message.content == "keep this queued")
                        && session.queued_messages.is_empty()
                })
        });
    }

    #[gpui::test]
    fn empty_enter_resumes_a_stopped_turn_before_queued_follow_ups(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, _supervisor, view, vcx, session_id, runtime_id) =
            model_selection_app(cx, false);
        update_app(vcx, &view, |waku, window, cx| {
            crate::input::init(cx);
            let session = waku.state.session_mut(session_id).unwrap();
            session.begin_turn("active prompt");
            session.mark_active_turn_provider_started();
            session.status = SessionStatus::Working;
            session.queued_messages.push(QueuedMessage::new("follow up"));
            waku.cancel_session_turn(session_id, cx);
            waku.refocus_composer(window, cx);
        });
        vcx.simulate_keystrokes("enter");
        let finish = || {
            waku_client::event_to_wire(DriverEvent::TurnFinished {
                success: true,
                summary: None,
                summary_i18n: None,
            })
            .unwrap()
        };
        daemon.send_event(session_id, runtime_id, 1, finish());
        let sent_prompts = || {
            daemon
                .commands_for(session_id)
                .into_iter()
                .filter_map(|command| match command {
                    Command::Prompt { prompt, hidden, .. }
                    | Command::PromptWithConfiguration { prompt, hidden, .. } => {
                        Some((prompt, hidden))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        wait_for(vcx, &view, |_| !sent_prompts().is_empty());
        assert_eq!(sent_prompts(), [(CONTINUE_PROMPT.into(), true)]);
        read_app(vcx, &view, |waku| {
            let session = &waku.state.sessions[0];
            assert_eq!(session.queued_messages.len(), 1);
            assert_eq!(session.queued_messages[0].content, "follow up");
        });
        daemon.send_event(session_id, runtime_id, 2, finish());
        wait_for(vcx, &view, |_| sent_prompts().len() == 2);
        assert_eq!(sent_prompts()[1], ("follow up".into(), false));
    }

    #[gpui::test]
    fn queued_prompts_keep_the_configuration_selected_for_each(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, _supervisor, view, vcx, session_id, runtime_id) =
            model_selection_app(cx, true);
        update_app(vcx, &view, |waku, window, cx| {
            for (model, prompt) in [
                ("first-model", "first prompt"),
                ("latest-model", "second prompt"),
            ] {
                waku.choose_model(ProviderKind::Claude, model.into(), None, false, window, cx);
                waku.submit_submission_for_session(
                    session_id,
                    ComposerSubmission::plain(prompt.into()),
                    cx,
                );
            }
            let session = waku
                .state
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap();
            let models: Vec<_> = session
                .queued_messages
                .iter()
                .map(|q| {
                    q.configuration
                        .as_ref()
                        .unwrap()
                        .options
                        .model
                        .as_deref()
                        .unwrap()
                })
                .collect();
            assert_eq!(models, ["first-model", "latest-model"]);
        });
        wait_for(vcx, &view, |_| {
            daemon
                .commands
                .lock()
                .iter()
                .filter(|record| record.executed_prompt)
                .count()
                == 1
        });
        daemon.send_event(
            session_id,
            runtime_id,
            1,
            waku_client::event_to_wire(DriverEvent::TurnStarted).unwrap(),
        );
        wait_for(vcx, &view, |waku| {
            waku.state
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap()
                .turns
                .last()
                .unwrap()
                .provider_turn_started
        });
        daemon.send_event(
            session_id,
            runtime_id,
            2,
            waku_client::event_to_wire(DriverEvent::TurnFinished {
                success: true,
                summary: None,
                summary_i18n: None,
            })
            .unwrap(),
        );
        wait_for(vcx, &view, |_| {
            daemon
                .commands
                .lock()
                .iter()
                .filter(|record| record.executed_prompt)
                .count()
                == 2
        });
        let commands = daemon.commands.lock();
        let executions: Vec<_> = commands
            .iter()
            .filter(|record| record.executed_prompt)
            .map(|record| record.model_at_execution.as_deref().unwrap())
            .collect();
        assert_eq!(executions, ["first-model", "latest-model"]);
        assert_eq!(
            daemon
                .sessions
                .lock()
                .iter()
                .find(|s| s.id == session_id)
                .unwrap()
                .model
                .as_deref(),
            Some("latest-model")
        );
    }

    #[gpui::test]
    fn rejected_prompt_configuration_fails_without_stale_execution(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, _supervisor, view, vcx, session_id, _) = model_selection_app(cx, true);
        daemon
            .reject_configured_prompts
            .store(true, Ordering::Release);
        update_app(vcx, &view, |waku, window, cx| {
            waku.choose_model(
                ProviderKind::Claude,
                "selected-model".into(),
                None,
                false,
                window,
                cx,
            );
            waku.submit_submission_for_session(
                session_id,
                ComposerSubmission::plain("retain my prompt".into()),
                cx,
            );
            waku.choose_model(ProviderKind::Claude, "latest-model".into(), None, false, window, cx);
        });
        wait_for(vcx, &view, |waku| {
            waku.state
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap()
                .turns
                .last()
                .is_some_and(|turn| turn.status == TurnStatus::Failed)
        });
        read_app(vcx, &view, |waku| {
            let session = waku
                .state
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap();
            assert_eq!(session.model.as_deref(), Some("latest-model"));
            assert!(
                session
                    .messages
                    .iter()
                    .any(|m| m.role == MessageRole::User && m.content == "retain my prompt")
            );
            assert!(
                session
                    .messages
                    .iter()
                    .any(|m| m.content.contains("fixture rejected the selected settings"))
            );
        });
        assert!(
            !daemon
                .commands
                .lock()
                .iter()
                .any(|record| record.executed_prompt),
            "a rejected configuration ran a stale prompt"
        );
        let configured = daemon
            .commands_for(session_id)
            .into_iter()
            .filter(|command| matches!(command, Command::PromptWithConfiguration { .. }))
            .count();
        assert_eq!(configured, 1, "a refused prompt was retried automatically");
    }
    #[gpui::test(iterations = 30)]
    fn rapid_model_changes_preserve_the_latest_selection(cx: &mut gpui::TestAppContext) {
        cx.skip_drawing();
        let (_env, directory) = isolated_env();
        let project = Project::from_path(directory.join("project"));
        std::fs::create_dir_all(&project.path).unwrap();
        let mut session = AgentSession::new(project.id, ProviderKind::Claude);
        let session_id = session.id;
        session.model = Some("previous-model".into());
        session.detail_loaded = true;
        let daemon = FakeDaemon::start(
            directory,
            project,
            vec![session],
            boss_state(None, Vec::new()),
        );
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test-token".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor.clone());
        wait_for(vcx, &view, |waku| {
            waku.state.sessions.iter().any(|s| s.id == session_id)
        });
        update_app(vcx, &view, |waku, _, cx| {
            let runtime = attach_runtime(waku, &supervisor, session_id, Uuid::new_v4());
            waku.runtimes.insert(session_id, runtime);
            let began = Instant::now();
            for model in ["middle-model", "latest-model"] {
                waku.state.session_mut(session_id).unwrap().model = Some(model.into());
                waku.apply_session_options_with_rush_resume(session_id, None, cx);
            }
            assert!(began.elapsed() < Duration::from_millis(250));
            assert_eq!(
                waku.state
                    .sessions
                    .iter()
                    .find(|s| s.id == session_id)
                    .unwrap()
                    .model
                    .as_deref(),
                Some("latest-model")
            );
        });
        wait_for(vcx, &view, |_| {
            daemon
                .commands_for(session_id)
                .iter()
                .filter(|command| matches!(command, Command::ApplyOptions { .. }))
                .count()
                == 2
        });
        // This same-connection reply is a read-loop barrier after both updates.
        // It observes their completed server state without waiting for a model
        // value that would hide an obsolete final configuration.
        supervisor
            .client()
            .request(Uuid::nil(), Uuid::nil(), Command::GetDaemonStats)
            .unwrap();
        let order: Vec<_> = daemon
            .commands_for(session_id)
            .into_iter()
            .filter_map(|command| match command {
                Command::ApplyOptions { options } => options.model,
                _ => None,
            })
            .collect();
        eprintln!("model-update wire order={order:?}");
        let sessions = daemon.sessions.lock();
        assert_eq!(
            sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap()
                .model
                .as_deref(),
            Some("latest-model"),
            "an obsolete update changed the runtime after the latest selection"
        );
    }

    #[gpui::test]
    fn rushed_sidebar_group_updates_when_rush_is_toggled(cx: &mut gpui::TestAppContext) {
        use super::super::sidebar::SidebarGroup;

        let (_env, _daemon, _supervisor, view, vcx, session_id, _) = model_selection_app(cx, true);
        update_app(vcx, &view, |waku, _, cx| {
            let session = waku.state.session_mut(session_id).unwrap();
            session.begin_turn("Rushed task");
            session.pinned_at = Some(unix_time());
            session.service_tier = Some("fast".into());

            let mut pinned = AgentSession::new(session.project_id, ProviderKind::Claude);
            pinned.begin_turn("Pinned task");
            pinned.pinned_at = Some(unix_time());
            waku.state.sessions.push(pinned);

            let row = SidebarRow::Session(session_id);
            let rushed_header = SidebarRow::Header(SidebarGroup::Rushed);
            let pinned_header = SidebarRow::Header(SidebarGroup::Pinned);
            for grouping in [
                crate::persistence::SidebarGrouping::Date,
                crate::persistence::SidebarGrouping::Project,
            ] {
                waku.state.sidebar_grouping = grouping;
                let rows = waku.sidebar_rows_cached();
                assert!(!rows.contains(&rushed_header));
                assert!(rows.contains(&row));

                waku.toggle_rush(session_id, cx);
                let rows = waku.sidebar_rows_cached();
                let rushed = rows
                    .iter()
                    .position(|entry| *entry == rushed_header)
                    .unwrap();
                let pinned = rows
                    .iter()
                    .position(|entry| *entry == pinned_header)
                    .unwrap();
                assert_eq!(rows[rushed + 1], row);
                assert_eq!(pinned, rushed + 3);
                assert_eq!(rows.iter().filter(|entry| **entry == row).count(), 1);

                waku.toggle_rush(session_id, cx);
                let rows = waku.sidebar_rows_cached();
                assert!(!rows.contains(&rushed_header));
                let pinned = rows
                    .iter()
                    .position(|entry| *entry == pinned_header)
                    .unwrap();
                assert!(rows[pinned + 1..pinned + 3].contains(&row));
            }
        });
    }

    #[gpui::test]
    fn rush_task_width_ignores_the_covered_right_panel(cx: &mut gpui::TestAppContext) {
        let (_env, _daemon, view, vcx, _supervisor, _ids) = two_employee_app(cx);
        for window_width in [1280.0, 720.0] {
            vcx.simulate_resize(size(px(window_width), px(800.0)));
            update_app(vcx, &view, |waku, window, _| {
                waku.sidebar_rendered_width = 252.0;
                waku.right_panel_rendered_width = 0.0;
                let closed_width = waku.rush_task_width(window);
                assert_eq!(closed_width, window_width - 252.0);
                for panel_width in [280.0, 420.0] {
                    waku.right_panel_rendered_width = panel_width;
                    assert_eq!(waku.rush_task_width(window), closed_width);
                }

                waku.sidebar_rendered_width = 0.0;
                let max_width = window_width - 72.0 - f32::from(crate::theme::hairline()) * 2.0;
                assert_eq!(waku.rush_task_width(window), max_width);
            });
        }
    }

    #[gpui::test]
    fn daemon_recovery_keeps_transcript_bounds_and_only_surfaces_outages(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_client::DaemonStatus;

        let (_env, _daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.selected_project = Some(ids.project.id);
            waku.state.selected_session = Some(ids.first);
            waku.reset_visible_state();
            waku.reset_transcript_rows(waku.transcript_row_count());
            cx.notify();
        });
        vcx.run_until_parked();
        let bounds = vcx.debug_bounds("task-transcript").unwrap();
        for (status, reconnect, restart) in [
            (DaemonStatus::Recovering, false, false),
            (DaemonStatus::Unreachable, true, false),
            (DaemonStatus::Degraded, true, true),
            (DaemonStatus::Connected, false, false),
        ] {
            update_app(vcx, &view, |waku, _, cx| {
                waku.local_daemon_status = status;
                cx.notify();
            });
            vcx.run_until_parked();
            assert_eq!(
                vcx.debug_bounds("task-transcript"),
                Some(bounds),
                "{status:?}"
            );
            assert_eq!(vcx.debug_bounds("daemon-reconnect").is_some(), reconnect);
            assert_eq!(vcx.debug_bounds("daemon-restart").is_some(), restart);
        }
    }

    #[gpui::test]
    fn rush_task_page_answers_the_foreground_task_and_restores_the_covered_draft(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, daemon, view, vcx, supervisor, ids) = two_employee_app(cx);
        let focus = update_app(vcx, &view, |waku, window, cx| {
            waku.state.selected_project = Some(ids.project.id);
            waku.state.selected_session = Some(ids.first);
            let task = waku.state.session_mut(ids.first).unwrap();
            task.messages[0].content = "A line from the covered task.\n".repeat(150);
            let message_id = task.messages[0].id;
            waku.reset_visible_state();
            waku.expanded_user_messages.insert(message_id);
            waku.reset_transcript_rows(waku.transcript_row_count());
            let focus = waku.composer_focus(cx);
            window.focus(&focus, cx);
            waku.composer
                .update(cx, |input, cx| input.set_content("Covered draft", cx));
            // Exercise attention on an already-fast running turn. Toggling
            // Rush must not first interrupt it to change its service tier.
            let rushed = waku.state.session_mut(ids.second).unwrap();
            rushed.service_tier = Some("fast".into());
            waku.toggle_rush(ids.second, cx);
            assert!(waku.session_is_rushed(ids.second));
            // An event for the selected task must not surface later either.
            waku.state.selected_session = Some(ids.second);
            waku.queue_rush_attention(ids.second);
            waku.state.selected_session = Some(ids.first);
            waku.show_pending_rush(window, cx);
            assert!(waku.big_picture.rush_session_id().is_none());
            // A queued event is also discarded if its task becomes selected.
            waku.queue_rush_attention(ids.second);
            waku.state.selected_session = Some(ids.second);
            waku.show_pending_rush(window, cx);
            assert!(waku.big_picture.rush_session_id().is_none());
            waku.state.selected_session = Some(ids.first);
            focus
        });
        vcx.run_until_parked();
        let normal_width = vcx.debug_bounds("task-transcript").unwrap().size.width;
        let (offset, max_width) = update_app(vcx, &view, |waku, window, cx| {
            let offset = ListOffset {
                item_ix: 0,
                offset_in_item: px(4.0),
            };
            waku.scroll_to_transcript_landing(TranscriptLanding::Position(offset), cx);
            (
                offset,
                window.viewport_size().width - px(72.0) - crate::theme::hairline() * 2.0,
            )
        });
        update_app(vcx, &view, |waku, window, cx| {
            let rushed = waku.state.session_mut(ids.second).unwrap();
            if rushed.active_turn_id().is_none() {
                rushed.begin_turn("Request approval for the rushed task");
            }
            rushed.status = SessionStatus::Working;
            let mut runtime = attach_runtime(waku, &supervisor, ids.second, ids.second_runtime);
            let PendingPermission {
                request_id,
                title,
                title_i18n,
                detail,
                detail_i18n,
                options,
            } = pending_permission("req-rush");
            assert!(waku.handle_driver_event(
                ids.second,
                &mut runtime,
                crate::model::DriverEvent::Permission {
                    request_id,
                    title,
                    title_i18n,
                    detail,
                    detail_i18n,
                    options,
                },
                true,
                cx,
            ));
            assert!(runtime.pending_permission.is_some(), "the running turn accepted the ask");
            waku.runtimes.insert(ids.second, runtime);
            waku.show_pending_rush(window, cx);
            assert_eq!(waku.big_picture.rush_session_id(), Some(ids.second));
        });
        let approval = selector(format!("permission-option-{}-req-rush-allow", ids.second));
        assert!(card_painted(vcx, approval));
        let modal_transcript = vcx.debug_bounds("task-transcript").unwrap();
        assert!((modal_transcript.size.width - normal_width.min(max_width)).abs() <= px(1.0));
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.state.selected_session, Some(ids.first));
            assert_eq!(waku.transcript_session_id(), Some(ids.second));
            assert!(waku.composer.read(cx).content(cx).is_empty());
            waku.composer
                .update(cx, |input, cx| input.set_content("Rush draft", cx));
        });
        click(vcx, approval);
        wait_for(vcx, &view, |_| {
            daemon.wire_responses(ids.second).iter().any(|command| {
                matches!(
                    command,
                    Command::Respond { request_id, option_id }
                        if request_id == "req-rush" && option_id == "allow"
                )
            })
        });
        assert!(daemon.wire_responses(ids.first).is_empty());
        vcx.simulate_keystrokes("escape");
        update_app(vcx, &view, |waku, window, cx| {
            assert!(waku.big_picture.rush_session_id().is_none());
            assert_eq!(waku.transcript_session_id(), Some(ids.first));
            assert_eq!(waku.composer.read(cx).content(cx), "Covered draft");
            let restored = waku.active_transcript_rows().logical_scroll_top();
            assert_eq!(restored.item_ix, offset.item_ix);
            assert_eq!(restored.offset_in_item, offset.offset_in_item);
            assert_eq!(window.focused(cx), Some(focus));
            assert_eq!(
                waku.composer_drafts
                    .get(crate::persistence::ComposerDraftKey::Session(ids.second))
                    .map(|draft| draft.text.as_str()),
                Some("Rush draft"),
            );
        });
    }

    #[gpui::test]
    fn rush_waits_for_queued_prompts_and_active_goals(cx: &mut gpui::TestAppContext) {
        let (_env, _daemon, view, vcx, supervisor, ids) = two_employee_app(cx);
        update_app(vcx, &view, |waku, window, cx| {
            waku.state.selected_session = Some(ids.first);
            waku.state.session_mut(ids.second).unwrap().service_tier = Some("fast".into());
            waku.toggle_rush(ids.second, cx);
            let mut runtime = attach_runtime(waku, &supervisor, ids.second, ids.second_runtime);
            for step in 0..3 {
                waku.state.unseen_completions.remove(&ids.second);
                let session = waku.state.session_mut(ids.second).unwrap();
                if session.active_turn_id().is_none() {
                    session.begin_turn("Work");
                }
                session.status = SessionStatus::Working;
                session.queued_messages.clear();
                if step == 0 {
                    session.queued_messages.push(QueuedMessage::new("Follow up"));
                } else {
                    session.thread_goal = Some(crate::model::ThreadGoal {
                        objective: "Finish the work".into(),
                        status: if step == 1 {
                            crate::model::ThreadGoalStatus::Active
                        } else {
                            crate::model::ThreadGoalStatus::Complete
                        },
                        managed_since_message: None,
                        managed_id: None,
                        managed_last_turn: None,
                        token_budget: None,
                        tokens_used: 0,
                        time_used_seconds: 0,
                    });
                }
                assert!(waku.handle_driver_event(
                    ids.second,
                    &mut runtime,
                    crate::model::DriverEvent::TurnFinished {
                        success: true,
                        summary: None,
                        summary_i18n: None,
                    },
                    true,
                    cx,
                ));
                if step != 0 {
                    assert_eq!(
                        waku.state.unseen_completions.contains_key(&ids.second),
                        step == 2
                    );
                }
                waku.show_pending_rush(window, cx);
                assert_eq!(waku.big_picture.rush_session_id(), (step == 2).then_some(ids.second));
            }
        });
    }

    #[gpui::test]
    fn busy_boss_routes_two_new_prompts_while_single_session_send_waits(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_client::boss::{BossOperation, BossResult};
        use waku_protocol::boss_chat::{Event, EventContent, Routing};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        *daemon.response_hook.lock() = Some(Arc::new(|_, command| {
            let Command::Boss { operation: BossOperation::SubmitChatPrompt { prompt, .. } } = command
            else { return None; };
            Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Boss {
                    result: BossResult::ChatRouting { routing: Routing::Routed { request_id: prompt.id } },
                },
            })
        }));
        let prompts = ["Review the sample", "Summarize the guide"];
        update_app(vcx, &view, |waku, _, cx| {
            let session = waku.state.session_mut(ids.boss).unwrap();
            session.status = SessionStatus::Working;
            *daemon.sessions.lock().iter_mut().find(|session| session.id == ids.boss).unwrap() = session.clone();
            waku.state.selected_project = Some(ids.project.id);
            // Without the experiment route, Send still exercises the
            // single-session busy guard and durable follow-up queue.
            waku.state.boss_experiment_enabled = false;
            for text in prompts {
                waku.submit_composer_submission(ComposerSubmission::plain(text.into()), cx);
            }
        });
        wait_for(vcx, &view, |waku| {
            waku.state.sessions.iter().find(|session| session.id == ids.boss)
                .is_some_and(|session| session.queued_messages.len() == 2)
        });
        cx.executor().advance_clock(Duration::from_secs(10));
        vcx.run_until_parked();
        assert!(read_app(vcx, &view, |waku| waku.selected_session()
            .is_some_and(|session| session.is_busy() && session.queued_messages.len() == 2)));
        assert!(!daemon.commands_for(ids.boss).iter().any(|command| matches!(
            command, Command::Prompt { .. } | Command::PromptWithConfiguration { .. }
        )));

        update_app(vcx, &view, |waku, _, _| waku.state.boss_experiment_enabled = true);
        let request_id = Uuid::new_v4();
        let events = (0..30).map(|index| Event {
            id: Uuid::new_v4(),
            request_id,
            created_at: index,
            project_id: Some(ids.project.id),
            task_id: Some(ids.second),
            outcome_id: None,
            parent_id: None,
            content: EventContent::Answer { intent: None, text: format!("Answer {index}") },
        }).collect();
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        update_app(vcx, &view, |waku, _, cx| {
            waku.pin_transcript_for_disclosure();
            waku.active_transcript_rows().scroll_to(ListOffset {
                item_ix: 6,
                offset_in_item: px(5.0),
            });
            let before_send = waku.active_transcript_rows().logical_scroll_top();
            for text in prompts {
                waku.submit_composer_submission(ComposerSubmission::plain(text.into()), cx);
            }
            let after_send = waku.active_transcript_rows().logical_scroll_top();
            assert_eq!(after_send.item_ix, before_send.item_ix);
            assert_eq!(after_send.offset_in_item, before_send.offset_in_item);
            let rows = waku.selected_transcript_row_kinds();
            assert_eq!(rows.iter().filter(|row| matches!(row, TranscriptRowKind::PendingPrompt(_))).count(), 2);
            assert_eq!(rows.iter().filter(|row| **row == TranscriptRowKind::WorkingIndicator).count(), 1);
        });
        wait_for(vcx, &view, |_| {
            daemon.commands_for(Uuid::nil()).iter().filter(|command| matches!(
                command, Command::Boss { operation: BossOperation::SubmitChatPrompt { .. } }
            )).count() == 2
        });
        let routed: Vec<_> = daemon.commands_for(Uuid::nil()).into_iter().filter_map(|command| {
            if let Command::Boss { operation: BossOperation::SubmitChatPrompt { prompt, .. } } = command {
                Some((prompt.id, prompt.text))
            } else {
                None
            }
        }).collect();
        wait_for(vcx, &view, |waku| {
            waku.selected_session().is_some_and(|session| {
                routed.iter().all(|(id, _)| session.messages.iter().filter(|message| message.id == *id).count() == 1)
            })
        });
        // Routing can finish before either prompt reaches the Boss timeline.
        let previews = read_app(vcx, &view, |waku| {
            let rows = waku.selected_transcript_row_kinds();
            let session = waku.selected_session().unwrap();
            routed.iter().map(|(id, _)| {
                let row = TranscriptRowKind::PendingPrompt(*id);
                assert!(rows.contains(&row));
                waku.transcript_prompt_message(session, row).unwrap().clone()
            }).collect::<Vec<_>>()
        });
        for preview in previews {
            let id = preview.id;
            {
                let mut state = daemon.boss.lock();
                state.chat_timeline.messages.insert(id, preview);
                state.chat_appearances.push(waku_protocol::boss_chat::Appearance {
                    id, event_id: id, group_id: id, repeated_context: false,
                    priority_after: None, priority_before: None,
                });
                state.revision += 1;
            }
            update_app(vcx, &view, |waku, _, cx| waku.refresh_boss_states(cx));
            wait_for(vcx, &view, |waku| {
                waku.selected_transcript_row_kinds().contains(&TranscriptRowKind::BossChatContext(id))
            });
            read_app(vcx, &view, |waku| {
                let rows = waku.selected_transcript_row_kinds();
                for (prompt, _) in &routed {
                    assert_eq!(rows.iter().filter(|row| matches!(row,
                        TranscriptRowKind::PendingPrompt(key) | TranscriptRowKind::BossChatContext(key)
                            if key == prompt
                    )).count(), 1);
                }
            });
        }
        assert_ne!(routed[0].0, routed[1].0);
        assert!(prompts.iter().all(|text| routed.iter().any(|(_, prompt)| prompt == text)));
        assert!(read_app(vcx, &view, |waku| waku.selected_session()
            .is_some_and(|session| session.is_busy() && session.queued_messages.len() == 2)));
    }

    #[gpui::test]
    fn boss_chat_immediate_send_waits_for_the_mode_pick(cx: &mut gpui::TestAppContext) {
        use waku_protocol::sidebar_intent::{SidebarEdit, SidebarIntentResult};
        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let boss = ids.boss;
        let saved = daemon
            .sessions
            .lock()
            .iter()
            .find(|s| s.id == boss)
            .unwrap()
            .clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            if let Command::ApplySidebarIntent { intent } = command
                && let SidebarEdit::Task { id, edit } = &intent.edit
                && *id == boss
            {
                let mut session = saved.clone();
                edit.apply(&mut session);
                return Some(ResponseOutcome::Ok {
                    payload: ResponsePayload::SidebarIntent {
                        result: SidebarIntentResult::Task {
                            session: Box::new(session),
                        },
                    },
                });
            }
            None
        }));
        update_app(vcx, &view, |waku, window, cx| {
            let session = waku.state.session_mut(boss).unwrap();
            session.finish_active_turn(crate::model::TurnStatus::Completed);
            session.runtime_mode = RuntimeMode::Ask;
            waku.state.full_access_acknowledged = true;
            waku.set_runtime_mode(RuntimeMode::FullAccess, window, cx);
            waku.submit_composer_submission(
                ComposerSubmission::plain("Check the branch".into()),
                cx,
            );
        });
        let submitted = |command: &Command| {
            matches!(command, Command::Boss {
            operation: waku_client::boss::BossOperation::SubmitChatPrompt {
                configuration: Some(config), ..
            }
        } if config.options.mode == RuntimeMode::FullAccess)
        };
        wait_for(vcx, &view, |_| {
            daemon.commands_for(Uuid::nil()).iter().any(submitted)
        });
        let commands = daemon.commands_for(Uuid::nil());
        let send = commands.iter().position(submitted).unwrap();
        assert!(commands[..send].iter().any(|command| matches!(command,
            Command::ApplySidebarIntent { intent } if matches!(&intent.edit,
                SidebarEdit::Task { id, edit: waku_protocol::task_metadata::TaskMetadataEdit::Select { changes } }
                    if *id == boss && changes == &[waku_protocol::task_metadata::ConfigurationChange::Mode(RuntimeMode::FullAccess)]
            )
        )));
    }

    #[gpui::test]
    fn boss_chat_failed_send_recovers_the_prompt(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        *daemon.response_hook.lock() = Some(Arc::new(|_, command| {
            matches!(command, Command::Boss {
                operation: waku_client::boss::BossOperation::SubmitChatPrompt { .. }
            }).then(|| ResponseOutcome::Error {
                error: anyhow::anyhow!("delivery failed").into(),
            })
        }));
        update_app(vcx, &view, |waku, _, cx| {
            waku.submit_composer_submission(ComposerSubmission::plain("Keep this draft".into()), cx);
            assert!(waku.transcript_prompt_is_sending(ids.boss));
        });
        wait_for(vcx, &view, |waku| !waku.transcript_prompt_is_sending(ids.boss));
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.composer.read(cx).content(cx), "Keep this draft");
        });
    }

    #[gpui::test]
    fn boss_chat_task_count_opens_tasks_tab(cx: &mut gpui::TestAppContext) {
        use super::super::RightPanelSurface;

        let (_env, _daemon, view, vcx, _, ids) = two_employee_app(cx);
        wait_for(vcx, &view, |waku| {
            waku.boss_ui.transcript_task_count.get() == 2
        });

        for (panel_open, count) in [(true, 2), (false, 1)] {
            update_app(vcx, &view, |waku, _, cx| {
                if count == 1 {
                    waku.state.session_mut(ids.second).unwrap().status = SessionStatus::Idle;
                    waku.refresh_transcript_row_kinds();
                }
                assert_eq!(waku.boss_ui.transcript_task_count.get(), count);
                waku.open_right_panel_surface(RightPanelSurface::Resources, cx);
                waku.set_right_panel_visible(panel_open, cx);
                assert_eq!(waku.right_panel_visible, panel_open);
                assert_eq!(
                    waku.active_right_panel_surface(),
                    Some(&RightPanelSurface::Resources)
                );
            });

            click(vcx, "boss-task-count");

            read_app(vcx, &view, |waku| {
                assert!(waku.right_panel_visible);
                assert_eq!(
                    waku.active_right_panel_surface(),
                    Some(&RightPanelSurface::Goals)
                );
            });
        }
    }

    #[gpui::test]
    fn boss_chat_idle_transcript_receives_persisted_blocker_without_a_runtime(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_protocol::boss_chat::{Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let mut chat = AgentSession::new(ids.project.id, ProviderKind::Codex);
        chat.id = ids.boss;
        chat.boss_managed = true;
        chat.detail_loaded = true;
        chat.push_message(MessageRole::System, "Boss session cleared.");
        update_app(vcx, &view, |waku, _, _| {
            *waku.state.session_mut(ids.boss).unwrap() = chat.clone();
            waku.refresh_transcript_row_kinds();
            assert_eq!(waku.boss_ui.transcript_task_count.get(), 2);
        });
        // The idle session mirror stays stale while the timeline advances.
        let request_id = Uuid::new_v4();
        let id = Uuid::new_v4();
        let blocker = Event {
            id,
            request_id,
            created_at: 1,
            project_id: Some(ids.project.id),
            task_id: Some(ids.second),
            outcome_id: None,
            parent_id: None,
            content: EventContent::Blocker { text: "Choose a target.".into(), urgent: true },
        };
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, vec![blocker]);
        read_app(vcx, &view, |waku| {
            assert!(waku.selected_transcript_row_kinds().contains(&TranscriptRowKind::BossChatContext(id)));
        });

        update_app(vcx, &view, |waku, _, _| {
            // Only the employee counts, even while the coordinator is running.
            assert_eq!(waku.boss_chat_task_count(), 1);
            waku.refresh_transcript_row_kinds();
            assert!(waku.transcript_row_kinds.borrow().contains(&TranscriptRowKind::WorkingIndicator));
            waku.state.session_mut(ids.second).unwrap().status = SessionStatus::Idle;
            waku.refresh_transcript_row_kinds();
            assert_eq!(waku.boss_ui.transcript_task_count.get(), 0);
            assert!(!waku.selected_transcript_row_kinds().contains(&TranscriptRowKind::WorkingIndicator));
        });

        // A coordinator can still be working after the send has returned.
        // Clearing the timeline retains its receipt but retires its indicator.
        {
            use waku_protocol::boss_chat::{Appearance, Prompt, Routing};
            let mut state = daemon.boss.lock();
            state.chat_requests.last_mut().unwrap().coordinator_turns.insert(request_id, None);
            state.chat_prompts.push(Prompt {
                id: request_id,
                submitted_at: 42_000,
                text: "Review the build.".into(),
                project_id: None,
                reply_to: None,
                reply_appearance: None,
                reply_excerpt: None,
                routing: Routing::Routed { request_id },
            });
            state.chat_appearances.insert(0, Appearance {
                id: request_id,
                event_id: request_id,
                group_id: request_id,
                repeated_context: false,
                priority_after: None,
                priority_before: None,
            });
            state.revision += 1;
        }
        update_app(vcx, &view, |waku, _, cx| waku.refresh_boss_states(cx));
        wait_for(vcx, &view, |waku| {
            waku.boss_chat_working_since() == Some(42)
                && waku.selected_transcript_row_kinds().contains(&TranscriptRowKind::WorkingIndicator)
        });
        {
            let mut state = daemon.boss.lock();
            state.chat_appearances.clear();
            state.revision += 1;
        }
        update_app(vcx, &view, |waku, _, cx| waku.refresh_boss_states(cx));
        wait_for(vcx, &view, |waku| waku.boss_chat_working_since().is_none());
    }

    #[gpui::test]
    fn boss_chat_decision_reply_quotes_only_the_instruction(cx: &mut gpui::TestAppContext) {
        use waku_client::DaemonKey;
        use waku_protocol::boss_chat::{Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let mut chat = AgentSession::new(ids.project.id, ProviderKind::Codex);
        chat.id = ids.boss;
        chat.boss_managed = true;
        chat.detail_loaded = true;
        let request_id = chat.push_message(MessageRole::User, "Review the build.");
        let instruction = "Use the existing target.";
        let id = chat.push_message(MessageRole::System, instruction);
        chat.messages.last_mut().unwrap().notice = Some(crate::model::TranscriptNotice::BossDecision {
            employee: ids.second,
            blocker: "Which target?".into(),
        });
        *daemon.sessions.lock().iter_mut().find(|s| s.id == ids.boss).unwrap() = chat.clone();
        update_app(vcx, &view, |waku, _, cx| {
            *waku.state.session_mut(ids.boss).unwrap() = chat;
            crate::input::init(cx);
            cx.notify();
        });
        let decision = Event {
            id,
            request_id,
            created_at: 1,
            project_id: Some(ids.project.id),
            task_id: Some(ids.second),
            outcome_id: None,
            parent_id: Some(request_id),
            content: EventContent::Decision { text: instruction.into() },
        };
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, vec![decision]);
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, window, cx| {
            let focus = waku.transcript_control_focus(format!("boss-reply-{id}"), cx);
            window.focus(&focus, cx);
        });
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |waku| {
            waku.boss_ui.reply_drafts.get(&DaemonKey::Local).is_some_and(|(target, excerpt)| {
                target.event_id == id && target.appearance_id == id && excerpt == instruction
            })
        });
    }

    #[gpui::test]
    fn boss_chat_spacing_tracks_disclosure_and_preserves_its_offset(cx: &mut gpui::TestAppContext) {
        use waku_client::DaemonKey;
        use waku_protocol::boss_chat::{Appearance, Event, EventContent};

        let (_env, _daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        update_app(vcx, &view, |waku, _, _| {
            let key = DaemonKey::Local;
            let update = Uuid::new_v4();
            let blocker = Uuid::new_v4();
            let next = Uuid::new_v4();
            let request_id = Uuid::new_v4();
            let event = |id, content| Event {
                id,
                request_id,
                created_at: 1,
                project_id: None,
                task_id: Some(ids.first),
                outcome_id: None,
                parent_id: None,
                content,
            };
            waku.state.boss_experiment_enabled = true;
            let state = waku.boss_ui.states.get_mut(&key).unwrap();
            state.chat_events = vec![
                event(update, EventContent::Outcome { completion: None, text: "Work started".into() }),
                event(blocker, EventContent::Blocker { text: "Resolved".into(), urgent: false }),
                event(next, EventContent::Outcome { completion: None, text: "Work resumed".into() }),
            ];
            state.chat_appearances = [update, blocker, next].into_iter().map(|id| Appearance {
                id,
                event_id: id,
                group_id: id,
                repeated_context: false,
                priority_after: None,
                priority_before: None,
            }).collect();
            state.chat_timeline.events = [update, blocker, next].into_iter().collect();
            state.chat_timeline.messages.clear();
            state.chat_timeline.cleared = None;
            state.revision += 1;
            waku.index_boss_chat_rows();
            waku.boss_ui.chat_reading.settled_cards.insert(blocker);
            waku.reset_transcript_rows(waku.transcript_row_count());

            let [update, blocker_row, next] = [update, blocker, next].map(TranscriptRowKind::BossChatContext);
            let first_prompt = TranscriptRowKind::PendingPrompt(Uuid::new_v4());
            let second_prompt = TranscriptRowKind::PendingPrompt(Uuid::new_v4());
            let divider = TranscriptRowKind::BossUnreadDivider(blocker);
            assert_eq!(waku.boss_chat_top_padding(key, Some(update), divider), 12.);
            assert_eq!(waku.boss_chat_top_padding(key, Some(divider), blocker_row), 12.);
            assert_eq!(waku.boss_chat_top_padding(key, None, update), 22.);
            assert_eq!(waku.boss_chat_top_padding(key, Some(TranscriptRowKind::HistoryBoundary), update), 8.);
            assert_eq!(waku.boss_chat_top_padding(key, Some(update), first_prompt), 48.);
            assert_eq!(waku.boss_chat_top_padding(key, Some(first_prompt), second_prompt), 24.);
            assert_eq!(waku.boss_chat_top_padding(key, Some(update), blocker_row), 12.);
            assert_eq!(waku.boss_chat_top_padding(key, Some(blocker_row), next), 12.);

            let item_ix = waku.transcript_row_kinds.borrow().iter()
                .position(|row| *row == blocker_row).unwrap();
            waku.active_transcript_rows().scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(2.),
            });
            waku.toggle_boss_chat_disclosure(blocker_row, blocker, false);
            assert_eq!(waku.boss_chat_top_padding(key, Some(update), blocker_row), 48.);
            assert_eq!(waku.boss_chat_top_padding(key, Some(blocker_row), next), 48.);
            assert_eq!(waku.active_transcript_rows().logical_scroll_top(), ListOffset {
                item_ix,
                offset_in_item: px(38.),
            });
            waku.toggle_boss_chat_disclosure(blocker_row, blocker, false);
            assert_eq!(waku.active_transcript_rows().logical_scroll_top(), ListOffset {
                item_ix,
                offset_in_item: px(2.),
            });

            // Preserve the next event's content when the preceding card changes
            // its height and the space between the two events.
            waku.toggle_boss_chat_disclosure(blocker_row, blocker, false);
            waku.active_transcript_rows().scroll_to(ListOffset {
                item_ix: item_ix + 1,
                offset_in_item: px(48.),
            });
            waku.toggle_boss_chat_disclosure(blocker_row, blocker, false);
            assert_eq!(waku.active_transcript_rows().logical_scroll_top(), ListOffset {
                item_ix: item_ix + 1,
                offset_in_item: px(12.),
            });
        });
    }

    #[gpui::test]
    fn boss_chat_keeps_visible_event_position_when_an_earlier_blocker_resolves(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_protocol::boss_chat::{Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let request_id = Uuid::new_v4();
        let events: Vec<_> = (0..30).map(|index| Event {
            id: Uuid::new_v4(),
            request_id,
            created_at: index,
            project_id: Some(ids.project.id),
            task_id: Some(ids.second),
            outcome_id: None,
            parent_id: None,
            content: EventContent::Blocker {
                text: format!("Decision {index}"),
                urgent: false,
            },
        }).collect();
        let blocker = events[0].id;
        let visible = events[1].id;
        {
            let mut state = daemon.boss.lock();
            let employee = state.employees.iter_mut().find(|e| e.session_id == ids.second).unwrap();
            employee.blocker = Some("Decision 0".into());
            employee.blocker_event_id = Some(blocker);
        }
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            assert!(!waku.boss_ui.chat_reading.settled_cards.contains(&blocker));
            waku.pin_transcript_for_disclosure();
            let kinds = waku.transcript_row_kinds.borrow();
            let item_ix = kinds.iter()
                .position(|row| *row == TranscriptRowKind::BossChatContext(visible)).unwrap();
            assert_eq!(kinds[item_ix - 1], TranscriptRowKind::BossChatContext(blocker));
            waku.active_transcript_rows().scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(40.),
            });
            cx.notify();
        });
        vcx.run_until_parked();
        let control = format!("boss-disclosure-{visible}");
        let before = vcx.debug_bounds(selector(control.clone())).unwrap().top();

        {
            let mut state = daemon.boss.lock();
            let employee = state.employees.iter_mut().find(|e| e.session_id == ids.second).unwrap();
            employee.blocker = None;
            employee.blocker_event_id = None;
            state.revision += 1;
        }
        update_app(vcx, &view, |waku, _, cx| waku.refresh_boss_states(cx));
        wait_for(vcx, &view, |waku| waku.boss_ui.chat_reading.settled_cards.contains(&blocker));
        vcx.run_until_parked();
        assert_eq!(vcx.debug_bounds(selector(control)).unwrap().top(), before);
    }

    #[gpui::test]
    fn boss_chat_older_page_preserves_deliverable_scroll_anchor(cx: &mut gpui::TestAppContext) {
        cx.skip_drawing();
        use waku_client::DaemonKey;
        use waku_protocol::boss_chat::{Appearance, Event, EventContent};

        let (_env, _daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let key = DaemonKey::Local;
        let older = Uuid::new_v4();
        let current = Uuid::new_v4();
        let request_id = Uuid::new_v4();
        let event = |id, created_at| Event {
            id,
            request_id,
            created_at,
            project_id: Some(ids.project.id),
            task_id: None,
            outcome_id: None,
            parent_id: None,
            content: EventContent::Deliverable { deliverable_id: id },
        };
        let appearance = |id| Appearance {
            id,
            event_id: id,
            group_id: id,
            repeated_context: false,
            priority_after: None,
            priority_before: None,
        };

        update_app(vcx, &view, |waku, _, cx| {
            waku.state.boss_experiment_enabled = true;
            assert_eq!(waku.transcript_boss_chat_key(), Some(key));
            waku.sync_transcript_rows();
            let mut latest = waku.boss_ui.states[&key].clone();
            latest.chat_events = vec![event(current, 2)];
            latest.chat_appearances = vec![appearance(current)];
            latest.chat_timeline.has_older = true;
            latest.deliverables = vec![boss_deliverable(current, 2, None)];
            latest.revision += 1;
            waku.boss_ui.states.insert(key, latest.clone());
            waku.index_boss_chat_rows();
            waku.reset_transcript_rows(waku.transcript_row_count());

            let current_row = TranscriptRowKind::BossChatDeliverable(current);
            let item_ix = waku.transcript_row_kinds.borrow().iter()
                .position(|row| *row == current_row)
                .expect("the file card is on the latest page");
            waku.transcript_is_scrolled.set(true);
            waku.active_transcript_rows().scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(7.),
            });

            latest.chat_events.insert(0, event(older, 1));
            latest.chat_appearances.insert(0, appearance(older));
            latest.deliverables.push(boss_deliverable(older, 1, None));
            latest.chat_timeline.has_older = false;
            waku.boss_ui.states.insert(key, latest);
            waku.index_boss_chat_rows();
            waku.sync_transcript_rows();

            let position = waku.active_transcript_rows().logical_scroll_top();
            assert_eq!(position.item_ix, item_ix + 1);
            let old_padding = waku.boss_chat_top_padding(key, None, current_row);
            let new_padding = waku.boss_chat_top_padding(
                key,
                Some(TranscriptRowKind::BossChatDeliverable(older)),
                current_row,
            );
            assert_eq!(position.offset_in_item, px(7. + new_padding - old_padding));
            assert_eq!(waku.transcript_row_kinds.borrow()[position.item_ix], current_row);

            waku.select_session(ids.first, cx);
            assert_eq!(waku.state.selected_session, Some(ids.first));
            let parked = waku.transcript_scroll_positions[&ids.boss];
            assert_eq!(parked.entry_id, Some(current));

            // Another page arrived while the chat was covered. The card's
            // identity still resolves even though its index changed.
            let earliest = Uuid::new_v4();
            let state = waku.boss_ui.states.get_mut(&key).unwrap();
            state.chat_events.insert(0, event(earliest, 0));
            state.chat_appearances.insert(0, appearance(earliest));
            state.deliverables.push(boss_deliverable(earliest, 0, None));
            state.revision += 1;
            waku.state.boss_chat_seen_events.extend([earliest, older, current]);
            waku.select_session(ids.boss, cx);
            assert_eq!(waku.state.selected_session, Some(ids.boss));
            assert_eq!(waku.prepare_boss_chat_landing(cx), None);
            let restored = waku.active_transcript_rows().logical_scroll_top();
            assert_eq!(restored.offset_in_item, parked.offset.offset_in_item);
            assert_eq!(waku.transcript_row_kinds.borrow()[restored.item_ix], current_row);
        });
    }

    #[gpui::test]
    fn boss_chat_keyboard_reply_and_deliverable_navigation(cx: &mut gpui::TestAppContext) {
        use waku_client::DaemonKey;
        use waku_protocol::boss_chat::{Appearance, Event, EventContent};
        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let session = daemon.sessions.lock().iter().find(|session| session.id == ids.boss)
            .unwrap().clone();
        let project = ids.project.clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            match command {
                Command::Boss { operation: waku_client::boss::BossOperation::Open { .. } } => {
                    Some(ResponseOutcome::Ok {
                        payload: ResponsePayload::Boss {
                            result: waku_client::boss::BossResult::Session {
                                session: Box::new(session.clone()),
                                project: Box::new(project.clone()),
                            },
                        },
                    })
                }
                Command::Boss { operation: waku_client::boss::BossOperation::SubmitChatPrompt { .. } } => {
                    Some(ResponseOutcome::Ok {
                        payload: ResponsePayload::Boss {
                            result: waku_client::boss::BossResult::ChatRouting {
                                routing: waku_protocol::boss_chat::Routing::Routed {
                                    request_id: Uuid::new_v4(),
                                },
                            },
                        },
                    })
                }
                _ => None,
            }
        }));
        let id = Uuid::new_v4();
        let event_id = Uuid::new_v4();
        let completion = Uuid::new_v4();
        let request_id = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-deliverable-{id}"));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("report.md");
        std::fs::write(&path, "Boss Chat delivery fixture").unwrap();
        {
            let mut state = daemon.boss.lock();
            let mut deliverable = boss_deliverable(id, unix_time(), None);
            deliverable.path = path.to_string_lossy().into_owned();
            state.deliverables.push(deliverable);
            state.chat_events.push(Event {
                id: event_id,
                request_id,
                created_at: unix_time().saturating_mul(1000),
                project_id: Some(ids.project.id),
                task_id: None,
                outcome_id: None,
                parent_id: None,
                content: EventContent::Deliverable { deliverable_id: id },
            });
            state.chat_events.push(Event {
                id: completion,
                request_id,
                created_at: unix_time().saturating_mul(1000),
                project_id: Some(ids.project.id),
                task_id: None,
                outcome_id: None,
                parent_id: Some(event_id),
                content: EventContent::Outcome { completion: None, text: "Report ready".into() },
            });
            state.chat_appearances.push(Appearance {
                id: event_id,
                event_id,
                group_id: event_id,
                repeated_context: false,
                priority_after: None,
                priority_before: None,
            });
            state.revision += 1;
        }
        update_app(vcx, &view, |waku, _, cx| waku.refresh_boss_states(cx));
        wait_for(vcx, &view, |waku| {
            waku.boss_ui.states.get(&DaemonKey::Local)
                .is_some_and(|state| state.chat_events.iter().any(|event| event.id == event_id))
        });

        wait_for(vcx, &view, |waku| waku.boss_ui.chat_reading.deliverable_completions.contains(&event_id));
        assert!(read_app(vcx, &view, |waku| {
            !waku.transcript_row_kinds.borrow().contains(&TranscriptRowKind::BossChatContext(completion))
        }));
        click(vcx, selector(format!("boss-chat-deliverable-{event_id}")));
        wait_for(vcx, &view, |waku| waku.live_deliverable_page() == Some((DaemonKey::Local, id)));
        update_app(vcx, &view, |waku, window, cx| {
            waku.navigate_back_action(&super::super::NavigateBack, window, cx);
        });
        wait_for(vcx, &view, |waku| {
            waku.live_deliverable_page().is_none() && waku.state.selected_session == Some(ids.boss)
        });

        assert!(card_painted(vcx, selector(format!("deliverable-Local-{id}"))));
        update_app(vcx, &view, |waku, window, cx| {
            let menu = waku.menu_handle(format!("deliverable-Local-{id}"), cx);
            window.focus(menu.trigger_focus_handle(), cx);
        });
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |waku| waku.live_deliverable_page() == Some((DaemonKey::Local, id)));
        update_app(vcx, &view, |waku, window, cx| {
            waku.navigate_back_action(&super::super::NavigateBack, window, cx);
        });
        wait_for(vcx, &view, |waku| {
            waku.live_deliverable_page().is_none() && waku.state.selected_session == Some(ids.boss)
        });

        update_app(vcx, &view, |waku, _, cx| {
            crate::bind_keys(cx);
            crate::input::init(cx);
            crate::app::init_drafts_keys(cx);
            crate::input::install_composer_enter_swap(true, cx);
            waku.state.selected_project = Some(ids.project.id);
            assert!(waku.composer_mounted());
            cx.notify();
        });
        for dismiss in ["enter", "escape", ""] {
            update_app(vcx, &view, |waku, window, cx| {
                let focus = waku.transcript_control_focus(format!("boss-reply-{event_id}"), cx);
                window.focus(&focus, cx);
            });
            vcx.simulate_keystrokes("enter");
            wait_for(vcx, &view, |waku| {
                waku.boss_ui.reply_drafts.get(&DaemonKey::Local).is_some_and(|(target, _)| {
                    target.event_id == event_id && target.appearance_id == event_id
                })
            });
            if !dismiss.is_empty() {
                vcx.run_until_parked();
                update_app(vcx, &view, |waku, window, cx| {
                    let focus = if dismiss == "escape" {
                        waku.composer_focus(cx)
                    } else {
                        waku.transcript_control_focus("dismiss-boss-reply", cx)
                    };
                    window.focus(&focus, cx);
                });
                vcx.simulate_keystrokes(dismiss);
                wait_for(vcx, &view, |waku| !waku.boss_ui.reply_drafts.contains_key(&DaemonKey::Local));
            }
        }
        assert!(read_app(vcx, &view, |waku| waku.state.saved_drafts.is_empty()));
        vcx.simulate_input("Status?");
        vcx.simulate_keystrokes("escape");
        update_app(vcx, &view, |waku, window, cx| {
            assert_eq!(waku.composer.read(cx).content(cx), "");
            assert_eq!(waku.state.saved_drafts[0].draft.text, "Status?");
            waku.view_composer_drafts(false, window, cx);
            assert!(waku.draft_picker.is_some());
        });
        vcx.simulate_keystrokes("enter");
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.composer.read(cx).content(cx), "Status?");
            assert!(waku.state.saved_drafts.is_empty());
        });
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |_| {
            daemon.commands_for(Uuid::nil()).iter().any(|command| matches!(
                command,
                Command::Boss {
                    operation: waku_client::boss::BossOperation::SubmitChatPrompt { prompt, presentation: Some(presentation), .. }
                } if prompt.text == "Status?" && prompt.reply_to == Some(event_id)
                    && prompt.reply_appearance == Some(event_id)
                    && presentation.boss_reply == Some(waku_protocol::boss_chat::ReplyTarget {
                        event_id,
                        appearance_id: event_id,
                    })
            ))
        });

        update_app(vcx, &view, |waku, window, cx| {
            waku.state.boss_project_context_shortcut = true;
            waku.state.projects = vec![Project::from_path(root.join("keyboard-project"))];
            waku.state.selected_project = Some(waku.state.projects[0].id);
            crate::bind_keys(cx);
            crate::input::install_composer_enter_swap(true, cx);
            let focus = waku.composer_focus(cx);
            window.focus(&focus, cx);
            cx.notify();
        });
        vcx.simulate_input("Summarize this repository");
        vcx.simulate_keystrokes("secondary-n");
        wait_for(vcx, &view, |waku| waku.project_switcher.is_open());
        // The picker focuses its search after two platform frames.
        for _ in 0..2 {
            vcx.update(|window, app| window.simulate_next_frame(app));
            vcx.run_until_parked();
        }
        vcx.simulate_keystrokes("enter");
        assert!(read_app(vcx, &view, |waku| !waku.project_switcher.is_open()));
        assert!(read_app(vcx, &view, |waku| !waku.composer_inline_atoms.is_empty()));
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |_| {
            daemon.commands_for(Uuid::nil()).iter().any(|command| matches!(
                command,
                Command::Boss {
                    operation: waku_client::boss::BossOperation::SubmitChatPrompt { prompt, presentation: Some(presentation), .. }
                } if prompt.text.starts_with("Summarize this repository")
                    && presentation.atoms.iter().any(|atom| atom.payload == format!(
                        "[project \"keyboard-project\" (path: {})]",
                        root.join("keyboard-project").display(),
                    ))
                    && prompt.reply_to.is_none()
            ))
        });

        std::fs::remove_dir_all(root).unwrap();
    }

    fn install_boss_chat_backlog(
        daemon: &FakeDaemon,
        view: &Entity<Waku>,
        vcx: &mut VisualTestContext,
        coordinator: Uuid,
        events: Vec<waku_protocol::boss_chat::Event>,
    ) {
        use waku_client::DaemonKey;
        use waku_protocol::boss_chat::{Appearance, Request, RequestStatus};

        let count = events.len();
        let request_id = events[0].request_id;
        {
            let mut state = daemon.boss.lock();
            let employees = events.iter().filter(|event| event.is_assignment_result())
                .filter_map(|event| event.task_id).collect::<Vec<_>>();
            for employee in &mut state.employees {
                if employees.contains(&employee.session_id) {
                    employee.supervisor_id = coordinator;
                }
            }
            state.chat_requests.push(Request {
                id: request_id,
                project_id: events[0].project_id,
                version: 1,
                status: RequestStatus::Active,
                boss_sessions: vec![coordinator],
                coordinator_session: Some(coordinator),
                recovery_prompts: Default::default(),
                internal_reports: Default::default(),
                handoff_turns: Default::default(),
                coordinator_turns: Default::default(),
                resumed_prompts: Default::default(),
                delegated_prompts: Default::default(),
                planning_sessions: Vec::new(),
                unconfirmed_turns: Default::default(),
                current_employees_from: 0,
                employees,
            });
            state.chat_appearances = events.iter().map(|event| Appearance {
                id: event.id,
                event_id: event.id,
                group_id: event.id,
                repeated_context: false,
                priority_after: None,
                priority_before: None,
            }).collect();
            state.chat_timeline.events.extend(events.iter().map(|event| event.id));
            state.chat_events = events;
            state.revision += 1;
        }
        update_app(vcx, view, |waku, _, cx| waku.refresh_boss_states(cx));
        wait_for(vcx, view, |waku| {
            waku.boss_ui.states.get(&DaemonKey::Local)
                .is_some_and(|state| state.chat_events.len() == count)
        });
    }

    fn assignment_result_event(ids: &TwoEmployees) -> waku_protocol::boss_chat::Event {
        use waku_protocol::boss_chat::{CompletionScope, Event, EventContent};
        Event {
            id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
            created_at: 1,
            project_id: Some(ids.project.id),
            task_id: Some(ids.second),
            outcome_id: Some(Uuid::new_v4()),
            parent_id: None,
            content: EventContent::Outcome {
                text: "Promotion completed".into(),
                completion: Some(CompletionScope::Assignment),
            },
        }
    }

    #[gpui::test]
    fn boss_unread_modal_advances_newest_first_and_returns_focus(cx: &mut gpui::TestAppContext) {
        use waku_protocol::boss_chat::EventContent;

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let mut older = assignment_result_event(&ids);
        older.content = EventContent::Decision { text: "An earlier decision".into() };
        let mut newest = older.clone();
        newest.id = Uuid::new_v4();
        newest.created_at += 1;
        newest.content = EventContent::Decision { text: "The newest decision".into() };
        let (older_id, newest_id) = (older.id, newest.id);
        update_app(vcx, &view, |waku, window, cx| {
            crate::bind_keys(cx);
            waku.state.boss_experiment_enabled = true;
            window.activate_window();
            cx.set_reduce_motion(true);
            waku.select_session(ids.second, cx);
        });
        wait_for(vcx, &view, |waku| waku.state.selected_session == Some(ids.second));
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, vec![older, newest]);

        let previous_focus = update_app(vcx, &view, |waku, window, cx| {
            assert!(!waku.state.boss_unread_modal);
            assert!(window.is_window_active());
            let focus = waku.composer_focus(cx);
            window.focus(&focus, cx);
            waku.set_boss_unread_modal(true, cx);
            focus
        });
        vcx.update(|window, app| window.draw(app).clear(app));
        assert!(read_app(vcx, &view, Waku::boss_unread_modal_is_open));
        vcx.simulate_keystrokes("secondary-d");
        assert!(read_app(vcx, &view, |waku| {
            waku.state.boss_chat_seen_events.contains(&newest_id)
                && !waku.state.boss_chat_seen_events.contains(&older_id)
        }));
        vcx.update(|window, app| window.draw(app).clear(app));
        assert!(read_app(vcx, &view, Waku::boss_unread_modal_is_open));
        vcx.simulate_keystrokes("secondary-d");
        update_app(vcx, &view, |waku, window, cx| {
            assert!(waku.state.boss_chat_seen_events.contains(&older_id));
            assert_eq!(waku.state.selected_session, Some(ids.second));
            assert_eq!(window.focused(cx), Some(previous_focus));
        });
    }

    #[gpui::test]
    fn boss_chat_assignment_result_alerts_once_while_selected_but_inactive(cx: &mut gpui::TestAppContext) {
        use waku_client::DaemonKey;

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        update_app(vcx, &view, |waku, window, cx| {
            cx.set_app_identity("com.example.goddard", "Goddard");
            waku.state.boss_experiment_enabled = true;
            waku.state.notify_turn_finished = true;
            window.activate_window();
        });
        vcx.deactivate_window();
        let event = assignment_result_event(&ids);
        let result = event.id;
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, vec![event]);
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.state.selected_session, Some(ids.boss));
            assert!(!waku.state.boss_chat_seen_events.contains(&result));
            assert!(waku.state.unseen_completions.contains_key(&ids.boss));
            let handoff = waku.state.sessions.iter().find(|s| s.id == ids.first)
                .unwrap().messages.last().unwrap().id;
            waku.boss_ui.states.get_mut(&DaemonKey::Local).unwrap()
                .chat_requests.last_mut().unwrap().handoff_turns.insert(handoff);
            for id in [ids.second, ids.first] {
                assert!(waku.finish_active_turn_with_analytics(
                    id, crate::model::TurnStatus::Completed, crate::analytics::TurnOutcome::Completed,
                ).is_some());
            }
            assert_eq!(waku.state.unseen_completions.len(), 1);
            let state = waku.boss_ui.states[&DaemonKey::Local].clone();
            waku.boss_tx.send((DaemonKey::Local, state)).unwrap();
            waku.drain_boss_events(cx);
        });
        vcx.run_until_parked();
        let alerts = cx.shown_system_notifications();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].tag.as_str(), crate::app::assignment_result_notification_tag(ids.boss, result));
    }

    #[gpui::test]
    fn boss_chat_assignment_result_marks_the_chat_once_with_banners_disabled(cx: &mut gpui::TestAppContext) {
        use waku_client::DaemonKey;
        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.notify_turn_finished = false;
            waku.select_session(ids.second, cx);
        });
        vcx.run_until_parked();
        let event = assignment_result_event(&ids);
        let result = event.id;
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, vec![event]);
        update_app(vcx, &view, |waku, _, cx| {
            let actor = waku.state.sessions.iter().find(|session| session.id == ids.second).unwrap();
            assert!(waku.boss_owns_completion_alert(actor));
            let other = waku.state.sessions.iter().find(|session| session.id == ids.first).unwrap();
            assert!(!waku.boss_owns_completion_alert(other));
            assert!(!waku.state.boss_chat_seen_events.contains(&result));
            assert!(!waku.boss_ui.attention.contains(&ids.second));
            // Boss Chat can have timeline results without a provider turn.
            let mut catalog = AgentSession::new(ids.project.id, ProviderKind::Codex);
            catalog.id = ids.boss;
            catalog.detail_loaded = true;
            assert_eq!(next_unread_completion(
                &[catalog], &waku.state.unseen_completions, &waku.boss_ui.states,
                &[SidebarRow::Boss(DaemonKey::Local)], Some(ids.second), None,
                &HashSet::new(), None, None,
            ), Some(UnreadTarget::Session(ids.boss)));
            waku.clear_task_unread(ids.boss, cx);
            let state = waku.boss_ui.states[&DaemonKey::Local].clone();
            waku.boss_tx.send((DaemonKey::Local, state)).unwrap();
            waku.drain_boss_events(cx);
            assert!(!waku.state.unseen_completions.contains_key(&ids.boss));
            assert!(!waku.state.boss_chat_seen_events.contains(&result));
        });
    }

    #[gpui::test]
    fn boss_chat_collapses_only_the_resolved_copy_of_a_repeated_question(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_client::DaemonKey;
        use waku_protocol::boss_chat::{Event, EventContent};
        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let request_id = Uuid::new_v4();
        let previous = Uuid::new_v4();
        let current = Uuid::new_v4();
        let question = "Choose a deployment target.";
        let events = [previous, current].into_iter().map(|id| Event {
            id,
            request_id,
            created_at: 1,
            project_id: Some(ids.project.id),
            task_id: Some(ids.second),
            outcome_id: None,
            parent_id: None,
            content: EventContent::Blocker { text: question.into(), urgent: true },
        }).collect();
        {
            let mut state = daemon.boss.lock();
            let employee = state.employees.iter_mut().find(|e| e.session_id == ids.second).unwrap();
            employee.blocker = Some(question.into());
            employee.blocker_event_id = Some(current);
            state.chat_timeline.events.extend([previous, current]);
        }
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        vcx.run_until_parked();
        let control = format!("boss-disclosure-{previous}");
        assert!(vcx.debug_bounds(selector(control.clone())).is_some());
        assert!(vcx.debug_bounds(selector(format!("boss-disclosure-{current}"))).is_none());
        update_app(vcx, &view, |waku, window, cx| {
            let focus = waku.transcript_control_focus(control, cx);
            window.focus(&focus, cx);
        });
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |waku| waku.boss_ui.chat_reading.expanded_cards.contains(&previous));

        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |waku| !waku.boss_ui.chat_reading.expanded_cards.contains(&previous));
        let target = waku_protocol::boss_chat::ReplyTarget {
            event_id: previous,
            appearance_id: previous,
        };
        update_app(vcx, &view, |waku, _, cx| {
            cx.set_reduce_motion(true);
            waku.jump_to_boss_reply(DaemonKey::Local, target, true, cx);
        });
        let holding = |waku: &Waku| waku.boss_ui.reply_highlight.as_ref()
            .is_some_and(|highlight| highlight.appearance == previous && highlight.hold.is_some());
        let land_reply = |vcx: &mut VisualTestContext| {
            for _ in 0..3 {
                vcx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    window.simulate_next_frame(cx);
                });
                if read_app(vcx, &view, holding) {
                    return;
                }
            }
            read_app(vcx, &view, |waku| {
                let list = waku.active_transcript_rows();
                let index = waku.boss_chat_row_positions.borrow().appearances[&previous];
                panic!("reply did not land: row {index}, top {:?}, row bounds {:?}, viewport {:?}",
                    list.logical_scroll_top(), list.bounds_for_item(index), list.viewport_bounds());
            });
        };
        land_reply(vcx);
        cx.executor().advance_clock(Duration::from_secs(1));
        assert!(read_app(vcx, &view, holding));

        update_app(vcx, &view, |waku, _, cx| {
            waku.jump_to_boss_reply(DaemonKey::Local, target, true, cx);
            assert!(waku.boss_ui.reply_highlight.as_ref().unwrap().hold.is_none());
        });
        land_reply(vcx);
        cx.executor().advance_clock(Duration::from_secs(1));
        assert!(read_app(vcx, &view, holding));
        cx.executor().advance_clock(Duration::from_millis(500));
        wait_for(vcx, &view, |waku| waku.boss_ui.reply_highlight.is_none());
        update_app(vcx, &view, |waku, _, cx| {
            cx.set_reduce_motion(false);
            waku.jump_to_boss_reply(DaemonKey::Local, target, true, cx);
        });
        land_reply(vcx);
        cx.executor().advance_clock(Duration::from_millis(1500));
        assert!(read_app(vcx, &view, |waku| waku.boss_ui.reply_highlight.as_ref()
            .is_some_and(|highlight| highlight.fade_started.is_some())));
        cx.executor().advance_clock(Duration::from_millis(300));
        wait_for(vcx, &view, |waku| waku.boss_ui.reply_highlight.is_none());

        read_app(vcx, &view, |waku| {
            let reader = &waku.boss_ui.chat_reading;
            assert!(reader.expanded_cards.contains(&previous));
            assert!(!reader.expanded_cards.contains(&current));
        });
    }

    #[gpui::test]
    fn boss_chat_retries_viewport_and_resends_it_after_reconnect(cx: &mut gpui::TestAppContext) {
        use waku_client::boss::{BossOperation, BossResult};
        use waku_protocol::boss_chat::{Event, EventContent};

        let (_env, daemon, view, vcx, supervisor, ids) = two_employee_app(cx);
        let reports = Arc::new(Mutex::new(Vec::new()));
        let observed = reports.clone();
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            let Command::Boss { operation: BossOperation::ChatViewport { viewport: Some(viewport) } } =
                command else { return None; };
            let mut observed = observed.lock();
            observed.push(*viewport);
            Some(if observed.len() == 1 {
                ResponseOutcome::Error { error: anyhow::anyhow!("viewport write failed").into() }
            } else {
                ResponseOutcome::Ok {
                    payload: ResponsePayload::Boss { result: BossResult::Saved },
                }
            })
        }));
        let request_id = Uuid::new_v4();
        let events: Vec<_> = (0..30).map(|index| Event {
            id: Uuid::new_v4(),
            request_id,
            parent_id: None,
            created_at: index,
            project_id: Some(ids.project.id),
            task_id: Some(ids.first),
            outcome_id: None,
            content: EventContent::Outcome { completion: None, text: format!("Finished {index}") },
        }).collect();
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            waku.pin_transcript_for_disclosure();
            waku.active_transcript_rows().scroll_to(ListOffset {
                item_ix: 6,
                offset_in_item: Pixels::ZERO,
            });
            cx.notify();
        });
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            waku.update_boss_chat_reading(cx);
            assert!(waku.boss_ui.chat_viewport.desired.is_some());
        });
        wait_for(vcx, &view, |waku| waku.boss_ui.chat_viewport.failures > 0);
        assert_eq!(reports.lock().len(), 1);
        assert!(read_app(vcx, &view, |waku| waku.boss_ui.chat_viewport.acknowledged.is_none()));
        vcx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(100));
        wait_for(vcx, &view, |waku| waku.boss_ui.chat_viewport.acknowledged.is_some());

        let old_client = supervisor.client();
        old_client.force_disconnect();
        wait_for(vcx, &view, |_| {
            !supervisor.client().same_connection(&old_client) && reports.lock().len() >= 3
        });
        let reports = reports.lock();
        assert_eq!(reports[0], reports[1]);
        assert_eq!(reports[1], reports[2]);
    }

    #[gpui::test]
    fn boss_chat_projects_closed_priority_before_the_inline_unread_group(cx: &mut gpui::TestAppContext) {
        use waku_protocol::boss_chat::{Appearance, Event, EventContent, Prompt, Routing};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let mut chat = AgentSession::new(ids.project.id, ProviderKind::Codex);
        chat.id = ids.boss;
        chat.boss_managed = true;
        chat.detail_loaded = true;
        chat.push_message(MessageRole::User, "How did it go?");
        let question = chat.messages.last().unwrap().id;


        let event = |content, parent_id| Event {
            id: Uuid::new_v4(),
            request_id: question,
            parent_id,
            created_at: 1,
            project_id: Some(ids.project.id),
            task_id: Some(ids.first),
            outcome_id: None,
            content,
        };
        let answer = event(EventContent::Answer { intent: None, text: "First unread".into() }, Some(question));
        let backlog = event(EventContent::Outcome { completion: None, text: "Later result".into() }, None);
        let blocker = event(EventContent::Blocker { text: "Choose a branch".into(), urgent: true }, None);
        let (answer_id, backlog_id, blocker_id) = (answer.id, backlog.id, blocker.id);
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, vec![answer, backlog, blocker]);
        {
            let mut state = daemon.boss.lock();
            state.chat_timeline.messages.insert(question, chat.messages.pop().unwrap());
            state.chat_prompts.push(Prompt {
                id: question,
                text: "How did it go?".into(),
                submitted_at: 1,
                project_id: Some(ids.project.id),
                reply_to: None,
                reply_appearance: None,
                reply_excerpt: None,
                routing: Routing::Routed { request_id: question },
            });
            // The service stores these edges when the first unread event is an inline answer.
            state.chat_appearances.insert(0, Appearance {
                id: question,
                event_id: question,
                group_id: question,
                repeated_context: false,
                priority_after: None,
                priority_before: None,
            });
            state.chat_appearances[1].group_id = question;
            let mut blocker = state.chat_appearances.pop().unwrap();
            blocker.priority_before = Some(question);
            state.chat_appearances.insert(0, blocker);
            state.revision += 1;
        }
        update_app(vcx, &view, |waku, _, cx| waku.refresh_boss_states(cx));
        wait_for(vcx, &view, |waku| {
            waku.boss_ui.states.values().any(|state| {
                state.chat_timeline.messages.contains_key(&question)
                    && state.chat_appearances.first().is_some_and(|row| row.id == blocker_id)
            })
        });
        update_app(vcx, &view, |waku, _, _| {
            waku.index_boss_chat_rows();
            waku.boss_ui.chat_reading.session = Some(ids.boss);
            waku.boss_ui.chat_reading.marker = Some(answer_id);
            waku.refresh_transcript_row_kinds();
            let rows = waku.selected_transcript_row_kinds();
            let position = |row| rows.iter().position(|candidate| *candidate == row).unwrap();
            assert!(position(TranscriptRowKind::BossChatContext(blocker_id))
                < position(TranscriptRowKind::BossUnreadDivider(answer_id)));
            assert!(position(TranscriptRowKind::BossUnreadDivider(answer_id))
                < position(TranscriptRowKind::BossChatContext(question)));
            assert!(position(TranscriptRowKind::BossChatContext(question))
                < position(TranscriptRowKind::BossChatContext(answer_id)));
            assert!(position(TranscriptRowKind::BossChatContext(answer_id))
                < position(TranscriptRowKind::BossChatContext(backlog_id)));
        });
    }

    #[gpui::test]
    fn boss_chat_scrollbar_reviews_events_but_automatic_positioning_does_not(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_protocol::boss_chat::{Appearance, Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let request_id = Uuid::new_v4();
        let other_project = Uuid::new_v4();
        let events: Vec<_> = (0..30)
            .map(|index| Event {
                id: Uuid::new_v4(),
                request_id,
                created_at: index,
                project_id: Some(if index % 2 == 0 { ids.project.id } else { other_project }),
                task_id: Some(ids.first),
                outcome_id: None,
                parent_id: None,
                content: match index % 3 {
                    0 => EventContent::Outcome { completion: None, text: format!("Outcome {index}") },
                    1 => EventContent::Answer { intent: None, text: format!("Answer {index}") },
                    _ => EventContent::Blocker { text: format!("Decision {index}"), urgent: true },
                },
            })
            .collect();
        let first = events[0].id;
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            // Simulate opening with a backlog that arrived while away.
            waku.state.boss_chat_seen_events.clear();
            waku.boss_ui.chat_reading = Default::default();
            waku.index_boss_chat_rows();
            assert_eq!(waku.prepare_boss_chat_landing(cx), None);
            let divider = waku.transcript_row_kinds.borrow().iter().position(|row| {
                *row == TranscriptRowKind::BossUnreadDivider(first)
            }).expect("the unread divider is in the initial row set");
            assert_eq!(
                waku.active_transcript_rows().logical_scroll_top().item_ix,
                divider.saturating_sub(1),
            );
            waku.pin_transcript_for_disclosure();
            waku.active_transcript_rows().scroll_to(ListOffset {
                item_ix: 6,
                offset_in_item: Pixels::ZERO,
            });
            cx.notify();
        });
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            waku.update_boss_chat_reading(cx);
            assert_eq!(waku.boss_ui.chat_reading.desired, Some(first));
            assert!(waku.state.boss_chat_seen_events.is_empty());
        });

        let viewport = read_app(vcx, &view, |waku| waku.active_transcript_rows().viewport_bounds());
        vcx.simulate_click(
            point(viewport.right() - px(4.0), viewport.top() + viewport.size.height * 0.75),
            gpui::Modifiers::none(),
        );
        vcx.run_until_parked();
        let (visible_tail, anchor, offset) = update_app(vcx, &view, |waku, _, cx| {
            assert_ne!(waku.transcript_scrollbar.input_revision(), 0);
            waku.update_boss_chat_reading(cx);
            assert!(waku.state.boss_chat_seen_events.iter().any(|event| *event != first));
            assert_eq!(waku.boss_ui.chat_reading.desired, Some(first));
            let position = waku.active_transcript_rows().logical_scroll_top();
            let anchor = waku.transcript_row_kinds.borrow()[position.item_ix];
            let (_, visible) = waku.boss_ui.chat_viewport.desired.unwrap();
            waku.composer.update(cx, |input, cx| input.set_content("Draft reply", cx));
            (visible.last, anchor, position.offset_in_item)
        });

        let blockers = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        {
            let mut state = daemon.boss.lock();
            let boundary = state.chat_appearances.iter().position(|row| row.id == visible_tail).unwrap() + 1;
            for (index, id) in blockers.into_iter().enumerate() {
                state.chat_timeline.events.insert(id);
                state.chat_events.push(Event {
                    id,
                    request_id,
                    created_at: (30 + index) as u64,
                    project_id: Some(ids.project.id),
                    task_id: Some(ids.first),
                    outcome_id: None,
                    parent_id: None,
                    content: EventContent::Blocker { text: format!("Urgent decision {index}"), urgent: true },
                });
                state.chat_appearances.insert(boundary + index, Appearance {
                    id,
                    event_id: id,
                    group_id: id,
                    repeated_context: false,
                    priority_after: Some(visible_tail),
                    priority_before: None,
                });
            }
            state.revision += 1;
        }
        update_app(vcx, &view, |waku, _, cx| waku.refresh_boss_states(cx));
        wait_for(vcx, &view, |waku| {
            let rows = waku.transcript_row_kinds.borrow();
            rows.iter().any(|row| *row == TranscriptRowKind::BossChatContext(blockers[2]))
        });
        update_app(vcx, &view, |waku, _, cx| {
            let rows = waku.transcript_row_kinds.borrow();
            let boundary = rows.iter().position(|row| *row == TranscriptRowKind::BossChatContext(visible_tail)).unwrap();
            assert_eq!(&rows[boundary + 1..boundary + 4], &blockers.map(TranscriptRowKind::BossChatContext));
            let position = waku.active_transcript_rows().logical_scroll_top();
            assert_eq!(rows[position.item_ix], anchor);
            assert_eq!(position.offset_in_item, offset);
            assert_eq!(waku.composer.read(cx).content(cx), "Draft reply");
        });
    }

    #[gpui::test]
    fn boss_chat_scrollbar_drag_stays_with_the_pointer_as_rows_are_measured(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::MouseButton;
        use waku_protocol::boss_chat::{Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let request_id = Uuid::new_v4();
        let events = (0..180).map(|index| Event {
            id: Uuid::new_v4(),
            request_id,
            created_at: index,
            project_id: Some(ids.project.id),
            task_id: Some(ids.first),
            outcome_id: None,
            parent_id: None,
            content: EventContent::Answer {
                intent: None,
                text: format!("Reply {index}.\n\n").repeat(8),
            },
        }).collect();
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        vcx.run_until_parked();
        let list = read_app(vcx, &view, |waku| waku.active_transcript_rows().clone());
        let viewport = list.viewport_bounds();
        let start = point(viewport.right() - px(4.), viewport.top() + viewport.size.height * 0.25);
        let before = list.max_offset_for_scrollbar();
        vcx.simulate_mouse_down(start, MouseButton::Left, gpui::Modifiers::none());
        vcx.run_until_parked();
        assert_ne!(list.max_offset_for_scrollbar(), before);
        let top = list.logical_scroll_top();

        // The click laid out a new stretch of history. Moving sideways should
        // keep the same message at the same pixel despite the new heights.
        let sideways = point(start.x - px(12.), start.y);
        vcx.simulate_mouse_move(sideways, Some(MouseButton::Left), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(list.logical_scroll_top(), top);
        let down = point(sideways.x, sideways.y + px(1.));
        vcx.simulate_mouse_move(down, Some(MouseButton::Left), gpui::Modifiers::none());
        vcx.run_until_parked();
        let moved = list.logical_scroll_top();
        assert!((moved.item_ix, moved.offset_in_item) > (top.item_ix, top.offset_in_item));
        let end = point(sideways.x, viewport.bottom());
        vcx.simulate_mouse_move(end, Some(MouseButton::Left), gpui::Modifiers::none());
        vcx.simulate_mouse_up(end, MouseButton::Left, gpui::Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(list.logical_scroll_top().item_ix, list.item_count());
    }

    #[gpui::test]
    fn boss_chat_fast_scroll_crosses_unmeasured_messages_without_skipping_history(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{ScrollDelta, ScrollEvent};
        use waku_protocol::boss_chat::{Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let request_id = Uuid::new_v4();
        let events = (0..220).map(|index| Event {
            id: Uuid::new_v4(),
            request_id,
            created_at: index,
            project_id: Some(ids.project.id),
            task_id: Some(ids.first),
            outcome_id: None,
            parent_id: None,
            content: if index % 5 == 0 {
                EventContent::Answer { intent: None, text: "A longer reply.\n\n".repeat(8) }
            } else {
                EventContent::Outcome { completion: None, text: format!("Result {index}") }
            },
        }).collect();
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        // Visiting two distant messages leaves a stretch of loaded history
        // between them that the virtual list has never laid out.
        for item_ix in [20, 180] {
            update_app(vcx, &view, |waku, _, cx| {
                waku.pin_transcript_for_disclosure();
                waku.active_transcript_rows().scroll_to(ListOffset {
                    item_ix,
                    offset_in_item: Pixels::ZERO,
                });
                cx.notify();
            });
            vcx.run_until_parked();
        }
        let center = read_app(vcx, &view, |waku| {
            let list = waku.active_transcript_rows();
            assert_eq!(waku.boss_ui.chat_reading.marker, None);
            assert_eq!(list.measured_heights(100..101), [None]);
            list.viewport_bounds().center()
        });
        vcx.simulate_event(ScrollEvent {
            position: center,
            delta: ScrollDelta::Pixels(point(Pixels::ZERO, px(2800.))),
            ..Default::default()
        });
        vcx.run_until_parked();
        let top = read_app(vcx, &view, |waku| waku.active_transcript_rows().logical_scroll_top());
        assert!((100..180).contains(&top.item_ix), "jumped from row 180 to {top:?}");

        // Measuring taller replies above the viewport must not send the
        // thumb backwards while the reader scrolls in one direction.
        let progress = |vcx: &mut VisualTestContext| read_app(vcx, &view, |waku| {
            use crate::ui::scrollbar::Scrollable;
            let bar = waku.boss_ui.chat_reading.scrollbar(
                waku.active_transcript_rows().clone(),
                px(crate::app::transcript_view::TRANSCRIPT_SUGGESTION_CLEARANCE),
            );
            let maximum = bar.max_offset();
            bar.scrolled() / maximum
        });
        let mut previous = progress(vcx);
        for delta in [px(32.), px(-32.)] {
            for _ in 0..40 {
                vcx.simulate_event(ScrollEvent {
                    position: center,
                    delta: ScrollDelta::Pixels(point(Pixels::ZERO, delta)),
                    ..Default::default()
                });
                vcx.run_until_parked();
                let current = progress(vcx);
                assert!((current - previous) * f32::from(delta) < 0., "{previous} to {current}");
                previous = current;
            }
        }
    }

    #[gpui::test]
    fn boss_chat_backward_scroll_keeps_moving_through_an_older_page(cx: &mut gpui::TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent};
        use waku_protocol::boss_chat::{Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let request_id = Uuid::new_v4();
        let events: Vec<_> = (0..140).map(|index| Event {
            id: Uuid::new_v4(),
            request_id,
            created_at: index,
            project_id: Some(ids.project.id),
            task_id: Some(ids.first),
            outcome_id: None,
            parent_id: None,
            content: EventContent::Outcome { completion: None, text: format!("Result {index}") },
        }).collect();
        let reference = TranscriptRowKind::BossChatContext(events[101].id);
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        vcx.run_until_parked();

        // Leave the full history on the fake daemon. The first wheel event near
        // the loaded edge should fetch the missing page at the same revision.
        update_app(vcx, &view, |waku, _, cx| {
            let key = waku.transcript_boss_chat_key().unwrap();
            let state = waku.boss_ui.states.get_mut(&key).unwrap();
            state.chat_appearances.drain(..100);
            state.chat_events.drain(..100);
            waku.index_boss_chat_rows();
            waku.sync_transcript_rows();
            waku.pin_transcript_for_disclosure();
            waku.active_transcript_rows().scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(44.),
            });
            cx.notify();
        });
        vcx.run_until_parked();
        let position = |vcx: &mut VisualTestContext| read_app(vcx, &view, |waku| {
            let rows = waku.transcript_row_kinds.borrow();
            let index = rows.iter().position(|row| *row == reference).unwrap();
            waku.active_transcript_rows().bounds_for_item(index).unwrap().top()
        });
        let start = position(vcx);
        let center = update_app(vcx, &view, |waku, _, _| {
            let key = waku.transcript_boss_chat_key().unwrap();
            waku.boss_ui.states.get_mut(&key).unwrap().chat_timeline.has_older = true;
            waku.active_transcript_rows().viewport_bounds().center()
        });
        for step in 1..=8 {
            vcx.simulate_event(ScrollEvent {
                position: center,
                delta: ScrollDelta::Pixels(point(Pixels::ZERO, px(16.))),
                ..Default::default()
            });
            vcx.run_until_parked();
            if step == 1 {
                wait_for(vcx, &view, |waku| waku.active_transcript_rows().item_count() >= 140);
            }
            let movement = position(vcx) - start;
            assert!((movement - px(16. * step as f32)).abs() < px(1.), "step {step} moved {movement:?}");
        }
    }

    #[gpui::test]
    fn boss_chat_divider_stays_at_the_break_until_reopening(cx: &mut gpui::TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent};
        use waku_protocol::boss_chat::{Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let request_id = Uuid::new_v4();
        let events: Vec<_> = (0..30).map(|index| {
            let text = match index {
                0 => "A tall result whose paragraph wraps as the transcript narrows. ".repeat(170),
                1 => "Follow-up context that stays in view.\n\n".repeat(8),
                _ => format!("Later result {index}"),
            };
            Event {
                id: Uuid::new_v4(),
                request_id,
                created_at: index,
                project_id: Some(ids.project.id),
                task_id: Some(ids.first),
                outcome_id: None,
                parent_id: None,
                content: EventContent::Outcome { text, completion: None },
            }
        }).collect();
        let tall = events[0].id;
        let next = events[1].id;
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            // Simulate opening with a backlog that arrived while away.
            waku.state.boss_chat_seen_events.clear();
            waku.boss_ui.chat_reading = Default::default();
            waku.index_boss_chat_rows();
            assert_eq!(waku.prepare_boss_chat_landing(cx), None);
            cx.notify();
        });
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            let rows = waku.transcript_row_kinds.borrow();
            let item_ix = rows.iter().position(|row| *row == TranscriptRowKind::BossChatContext(tall)).unwrap();
            let list = waku.active_transcript_rows();
            let measured = list.bounds_for_item(item_ix).unwrap().size.height;
            assert!(measured > list.viewport_bounds().size.height);
            list.scroll_to(ListOffset { item_ix, offset_in_item: measured - px(8.0) });
            cx.notify();
        });
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            waku.update_boss_chat_reading(cx);
            assert_eq!(waku.boss_ui.chat_reading.marker, Some(tall));
            assert!(waku.state.boss_chat_seen_events.is_empty());
        });

        let scroll = |vcx: &mut VisualTestContext, dy| {
            let viewport = read_app(vcx, &view, |waku| waku.active_transcript_rows().viewport_bounds());
            vcx.simulate_event(ScrollEvent {
                position: viewport.center(),
                delta: ScrollDelta::Pixels(point(Pixels::ZERO, px(dy))),
                ..Default::default()
            });
            vcx.run_until_parked();
            update_app(vcx, &view, |waku, _, cx| waku.update_boss_chat_reading(cx));
        };
        scroll(vcx, -16.0);
        assert!(read_app(vcx, &view, |waku| {
            assert_eq!(waku.boss_ui.chat_reading.desired, Some(next));
            waku.boss_ui.chat_reading.marker == Some(tall)
        }));
        scroll(vcx, 4.0);
        assert!(read_app(vcx, &view, |waku| {
            waku.boss_ui.chat_reading.marker == Some(tall)
                && waku.state.boss_chat_seen_events.contains(&tall)
        }));

        let before_resize = read_app(vcx, &view, |waku| waku.active_transcript_rows().logical_scroll_top());
        vcx.simulate_resize(size(px(1070.0), px(800.0)));
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            waku.update_boss_chat_reading(cx);
            assert_eq!(waku.boss_ui.chat_reading.marker, Some(tall));
            assert_eq!(waku.state.boss_chat_seen_events.len(), 1);
            let after_resize = waku.active_transcript_rows().logical_scroll_top();
            assert_eq!(after_resize.item_ix, before_resize.item_ix);
            assert_eq!(after_resize.offset_in_item, before_resize.offset_in_item);
        });
        scroll(vcx, -24.0);
        assert!(read_app(vcx, &view, |waku| {
            let offset = waku.active_transcript_rows().logical_scroll_top();
            waku.boss_ui.chat_reading.marker == Some(tall)
                && waku.transcript_row_kinds.borrow().get(offset.item_ix) == Some(&TranscriptRowKind::BossChatContext(next))
                && offset.offset_in_item >= px(24.0)
        }));
        update_app(vcx, &view, |waku, _, cx| waku.select_session(ids.first, cx));
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| waku.select_session(ids.boss, cx));
        wait_for(vcx, &view, |waku| {
            waku.boss_ui.chat_reading.session == Some(ids.boss)
                && waku.boss_ui.chat_reading.marker == Some(next)
                && waku.transcript_row_kinds.borrow().contains(&TranscriptRowKind::BossUnreadDivider(next))
        });
        assert!(read_app(vcx, &view, |waku| !waku.state.boss_chat_seen_events.contains(&next)));
        update_app(vcx, &view, |waku, _, cx| {
            waku.scroll_transcript_to_bottom(cx);
            waku.update_boss_chat_reading(cx);
            assert_eq!(waku.boss_ui.chat_reading.marker, Some(next));
            assert!(waku.transcript_row_kinds.borrow().contains(&TranscriptRowKind::BossUnreadDivider(next)));
            assert_eq!(waku.boss_ui.chat_reading.desired, None);
            assert!(waku.state.boss_chat_seen_events.contains(&next));
        });

        let append_result = |vcx: &mut VisualTestContext| {
            vcx.run_until_parked();
            let id = Uuid::new_v4();
            {
                let mut state = daemon.boss.lock();
                let mut event = state.chat_events.last().unwrap().clone();
                event.id = id;
                event.created_at += 1;
                state.chat_events.push(event);
                state.chat_timeline.events.insert(id);
                state.chat_appearances.push(waku_protocol::boss_chat::Appearance {
                    id, event_id: id, group_id: id, repeated_context: false,
                    priority_after: None, priority_before: None,
                });
                state.revision += 1;
            }
            update_app(vcx, &view, |waku, _, cx| waku.refresh_boss_states(cx));
            wait_for(vcx, &view, |waku| waku.boss_ui.chat_reading.events.contains_key(&id));
            update_app(vcx, &view, |waku, _, cx| waku.update_boss_chat_reading(cx));
            id
        };
        let live = append_result(vcx);
        vcx.run_until_parked();
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        vcx.run_until_parked();
        read_app(vcx, &view, |waku| {
            assert_eq!(waku.boss_ui.chat_reading.marker, Some(next));
            assert!(!waku.state.boss_chat_seen_events.contains(&live));
        });
        update_app(vcx, &view, |waku, _, cx| {
            waku.scroll_transcript_to_bottom(cx);
            waku.update_boss_chat_reading(cx);
            assert!(waku.state.boss_chat_seen_events.contains(&live));
            waku.select_session(ids.first, cx);
        });
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| waku.select_session(ids.boss, cx));
        wait_for(vcx, &view, |waku| {
            waku.boss_ui.chat_reading.session == Some(ids.boss)
                && waku.boss_ui.chat_reading.marker.is_none()
        });
        update_app(vcx, &view, |waku, _, cx| waku.scroll_transcript_to_bottom(cx));
        let live = append_result(vcx);
        assert!(read_app(vcx, &view, |waku| {
            waku.boss_ui.chat_reading.marker == Some(live) && !waku.state.boss_chat_seen_events.contains(&live)
        }));
        update_app(vcx, &view, |waku, _, cx| {
            waku.scroll_transcript_to_bottom(cx);
            waku.update_boss_chat_reading(cx);
            waku.select_session(ids.first, cx);
        });
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| waku.select_session(ids.boss, cx));
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            waku.pin_transcript_for_disclosure();
            waku.active_transcript_rows().scroll_to(ListOffset {
                item_ix: 6,
                offset_in_item: Pixels::ZERO,
            });
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(read_app(vcx, &view, |waku| {
            waku.transcript_is_scrolled.get() && waku.boss_ui.chat_reading.marker.is_none()
        }));
        let missed = append_result(vcx);
        assert_eq!(read_app(vcx, &view, |waku| waku.boss_ui.chat_reading.marker), Some(missed));
        append_result(vcx);
        update_app(vcx, &view, |waku, _, cx| {
            assert_eq!(waku.boss_ui.chat_reading.next_below.get(), Some(missed));
            waku.jump_to_next_boss_message(cx);
            let first = waku.boss_chat_row_positions.borrow().appearances[&missed];
            assert_eq!(waku.active_transcript_rows().logical_scroll_top().item_ix, first);
        });
        assert!(read_app(vcx, &view, |waku| {
            waku.boss_ui.chat_reading.marker == Some(missed)
                && waku.transcript_row_kinds.borrow().contains(&TranscriptRowKind::BossUnreadDivider(missed))
        }));
    }

    #[gpui::test]
    fn boss_chat_holds_at_the_bottom_for_arrivals_and_reveals_a_local_send(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_client::DaemonKey;
        use waku_protocol::boss_chat::{Appearance, Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let request_id = Uuid::new_v4();
        let events: Vec<_> = (0..30)
            .map(|index| Event {
                id: Uuid::new_v4(),
                request_id,
                created_at: index,
                project_id: Some(ids.project.id),
                task_id: Some(ids.first),
                outcome_id: None,
                parent_id: None,
                content: EventContent::Outcome {
                    completion: None,
                    text: format!("Result {index}"),
                },
            })
            .collect();
        let mut incoming = events.last().unwrap().clone();
        incoming.id = Uuid::new_v4();
        incoming.created_at += 1;
        let incoming_id = incoming.id;
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        update_app(vcx, &view, |waku, _, cx| {
            waku.scroll_transcript_to_bottom(cx)
        });
        vcx.run_until_parked();

        let park_at_bottom = |waku: &Waku| {
            waku.pin_transcript_for_disclosure();
            assert_eq!(waku.transcript_rests_at_tail_now(), Some(true));
            let list = waku.active_transcript_rows();
            assert!(list.logical_scroll_top().item_ix < list.item_count());
        };
        let assert_pinned = |waku: &Waku| {
            let list = waku.active_transcript_rows();
            assert_eq!(list.logical_scroll_top().item_ix, list.item_count());
            assert!(!waku.transcript_is_scrolled.get());
        };
        update_app(vcx, &view, |waku, _, cx| {
            park_at_bottom(waku);
            let before = waku.active_transcript_rows().logical_scroll_top();
            let mut state = waku.boss_ui.states[&DaemonKey::Local].clone();
            state.chat_events.push(incoming);
            state.chat_timeline.events.insert(incoming_id);
            state.chat_appearances.push(Appearance {
                id: incoming_id,
                event_id: incoming_id,
                group_id: incoming_id,
                repeated_context: false,
                priority_after: None,
                priority_before: None,
            });
            state.chat_timeline.live.insert(incoming_id);
            for text in ["Checking", "Checking the branch."] {
                state.chat_events.last_mut().unwrap().content = EventContent::Answer {
                    text: text.into(), intent: None,
                };
                waku.boss_tx.send((DaemonKey::Local, state.clone())).unwrap();
                assert!(waku.drain_boss_events(cx));
                waku.sync_transcript_rows();
                let message = waku.boss_context_message(incoming_id).unwrap();
                assert!(message.streaming);
                assert_eq!(message.content, text);
                assert!(!waku.boss_ui.chat_reading.incoming.contains(&incoming_id));
                let after = waku.active_transcript_rows().logical_scroll_top();
                assert_eq!(after.item_ix, before.item_ix);
                assert_eq!(after.offset_in_item, before.offset_in_item);
            }
            state.chat_timeline.live.clear();
            state.revision += 1;
            waku.boss_tx.send((DaemonKey::Local, state)).unwrap();
            assert!(waku.drain_boss_events(cx));
            waku.sync_transcript_rows();
            assert!(!waku.boss_context_message(incoming_id).unwrap().streaming);
            assert!(waku.boss_ui.chat_reading.incoming.contains(&incoming_id));
            assert!(
                waku.transcript_row_kinds
                    .borrow()
                    .contains(&TranscriptRowKind::BossChatContext(incoming_id))
            );
            let after = waku.active_transcript_rows().logical_scroll_top();
            assert_eq!(after.item_ix, before.item_ix);
            assert_eq!(after.offset_in_item, before.offset_in_item);
            waku.scroll_transcript_to_bottom(cx);
        });
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            park_at_bottom(waku);
            waku.state.boss_experiment_enabled = true;
            waku.submit_composer_submission(ComposerSubmission::plain("Follow up".into()), cx);
            assert!(
                waku.transcript_row_kinds
                    .borrow()
                    .iter()
                    .any(|row| matches!(row, TranscriptRowKind::PendingPrompt(_)))
            );
            assert_pinned(waku);
        });
    }

    #[gpui::test]
    fn boss_chat_places_a_live_answer_once_then_holds_its_opening(cx: &mut gpui::TestAppContext) {
        use waku_client::DaemonKey;
        use waku_protocol::boss_chat::{Appearance, Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let request = Uuid::new_v4();
        let events = (0..30).map(|index| Event {
            id: Uuid::new_v4(),
            request_id: request,
            created_at: index,
            project_id: Some(ids.project.id),
            task_id: Some(ids.first),
            parent_id: None,
            outcome_id: None,
            content: EventContent::Outcome { completion: None, text: format!("Result {index}") },
        }).collect();
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        update_app(vcx, &view, |waku, window, cx| {
            window.activate_window();
            waku.scroll_transcript_to_bottom(cx);
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        vcx.run_until_parked();
        let answer = Uuid::new_v4();
        let prompt = Uuid::new_v4();
        update_app(vcx, &view, |waku, _, cx| {
            waku.boss_ui.chat_reading.waiting = Some(crate::app::boss::BossChatWait {
                prompt,
                response: None,
                card_shown: true,
                wheel: waku.transcript_last_wheel_scroll.get(),
                scrollbar: waku.transcript_scrollbar.input_revision(),
            });
            let mut state = waku.boss_ui.states[&DaemonKey::Local].clone();
            state.revision += 1;
            state.chat_events.push(Event {
                id: answer,
                request_id: request,
                created_at: 31,
                project_id: Some(ids.project.id),
                task_id: Some(ids.first),
                parent_id: Some(prompt),
                outcome_id: None,
                content: EventContent::Answer { text: "First line".into(), intent: None },
            });
            state.chat_timeline.live.insert(answer);
            state.chat_timeline.events.insert(answer);
            state.chat_appearances.push(Appearance {
                id: answer, event_id: answer, group_id: answer, repeated_context: false,
                priority_after: None, priority_before: None,
            });
            *daemon.boss.lock() = state.clone();
            waku.boss_tx.send((DaemonKey::Local, state)).unwrap();
            waku.drain_boss_events(cx);
            cx.notify();
        });
        vcx.run_until_parked();
        wait_for(vcx, &view, |waku| waku.boss_chat_row_positions.borrow().appearances.contains_key(&answer));
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        vcx.run_until_parked();
        let opening = |waku: &Waku| {
            let list = waku.active_transcript_rows();
            let index = waku.boss_chat_row_positions.borrow().appearances[&answer];
            let top = list.bounds_for_item(index).unwrap().top();
            assert!(top >= list.viewport_bounds().top());
            assert!(top <= list.viewport_bounds().center().y,
                "reply {top:?} in {:?} with {:?} reserved", list.viewport_bounds(), waku.boss_ui.chat_reading.space);
            top
        };
        let before = read_app(vcx, &view, opening);
        for lines in [3, 100] {
            update_app(vcx, &view, |waku, _, cx| {
                let mut state = waku.boss_ui.states[&DaemonKey::Local].clone();
                state.chat_events.last_mut().unwrap().content = EventContent::Answer {
                    text: format!("First line\n\n{}", "More text.\n\n".repeat(lines)),
                    intent: None,
                };
                *daemon.boss.lock() = state.clone();
                waku.boss_tx.send((DaemonKey::Local, state)).unwrap();
                waku.drain_boss_events(cx);
                cx.notify();
            });
            vcx.run_until_parked();
            vcx.update(|window, cx| window.simulate_next_frame(cx));
            vcx.run_until_parked();
            assert!((read_app(vcx, &view, opening) - before).abs() <= px(1.));
        }
    }

    #[gpui::test]
    fn boss_chat_inserting_new_divider_keeps_the_visible_message_in_place(cx: &mut gpui::TestAppContext) {
        use waku_protocol::boss_chat::{Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let request_id = Uuid::new_v4();
        let events: Vec<_> = (0..50).map(|index| Event {
            id: Uuid::new_v4(),
            request_id,
            created_at: index,
            project_id: Some(ids.project.id),
            task_id: Some(ids.first),
            outcome_id: None,
            parent_id: None,
            content: EventContent::Outcome { completion: None, text: format!("Result {index}") },
        }).collect();
        let unread = events[5].id;
        let message = TranscriptRowKind::BossChatContext(unread);
        install_boss_chat_backlog(&daemon, &view, vcx, ids.first, events);
        update_app(vcx, &view, |waku, _, cx| {
            waku.pin_transcript_for_disclosure();
            let item_ix = waku.transcript_row_kinds.borrow().iter()
                .position(|row| *row == message).unwrap();
            waku.active_transcript_rows().scroll_to(ListOffset { item_ix, offset_in_item: px(10.) });
            cx.notify();
        });
        vcx.run_until_parked();

        let message_top = |waku: &Waku| {
            let key = waku.transcript_boss_chat_key().unwrap();
            let rows = waku.transcript_row_kinds.borrow();
            let item_ix = rows.iter().position(|row| *row == message).unwrap();
            let list = waku.active_transcript_rows();
            assert_eq!(list.logical_scroll_top().item_ix, item_ix);
            let top = list.bounds_for_item(item_ix).unwrap().top();
            top + px(waku.boss_chat_top_padding(key, Some(rows[item_ix - 1]), message))
        };
        let before = read_app(vcx, &view, message_top);
        update_app(vcx, &view, |waku, _, cx| {
            let reader = &mut waku.boss_ui.chat_reading;
            assert_eq!(reader.marker, None);
            reader.unread.clear();
            reader.unread.insert((reader.appearances[&unread], unread));
            reader.revision = None;
            waku.update_boss_chat_reading(cx);
            assert_eq!(waku.boss_ui.chat_reading.marker, Some(unread));
        });
        vcx.run_until_parked();
        assert_eq!(read_app(vcx, &view, message_top), before);
    }

    #[gpui::test]
    fn boss_chat_opens_unread_history_without_paging_the_coordinator_transcript(cx: &mut gpui::TestAppContext) {
        use waku_protocol::boss_chat::{Appearance, Event, EventContent};
        use waku_protocol::transcript::{TranscriptWindow, TranscriptWindowTarget};

        let (_env, dir) = isolated_env();
        let project = Project::from_path(dir.clone());
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.boss_managed = true;
        session.begin_turn("Earlier prompt");
        session.push_message(MessageRole::Assistant, "Earlier outcome");
        session.finish_active_turn(TurnStatus::Completed);
        session.begin_turn("Latest prompt");
        session.finish_active_turn(TurnStatus::Completed);
        let session_id = session.id;
        let unread = session.messages[1].id;
        let latest_entry = session.messages[2].id;
        let latest: TranscriptWindow = serde_json::from_value(serde_json::json!({
            "sessionId": session_id,
            "revision": 1,
            "sessionHeader": session.list_projection(),
            "messageBase": 2,
            "messageCount": 3,
            "entryCount": 3,
            "hasMoreBefore": true,
            "hasMoreAfter": false,
            "previous": {"seq": 2, "entryId": latest_entry},
            "entries": [{
                "seq": 2,
                "turnId": session.messages[2].turn_id,
                "afterMessage": 2,
                "revision": 1,
                "data": {"kind": "message", "message": session.messages[2], "payloads": []},
            }],
            "turns": &session.turns[1..],
        })).unwrap();
        let mut boss = boss_state(Some(session_id), Vec::new());
        boss.chat_timeline.events.insert(unread);
        boss.chat_events.push(Event {
            id: unread,
            request_id: Uuid::new_v4(),
            created_at: 1,
            project_id: Some(project.id),
            task_id: None,
            outcome_id: None,
            parent_id: None,
            content: EventContent::Outcome { completion: None, text: "Earlier outcome".into() },
        });
        boss.chat_appearances.push(Appearance {
            id: unread,
            event_id: unread,
            group_id: unread,
            repeated_context: false,
            priority_after: None,
            priority_before: None,
        });
        let daemon = FakeDaemon::start_with_capabilities(dir, project, vec![session], boss, true, true);
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            let Command::ReadTranscriptWindow { request } = command else { return None; };
            let window = match request.target {
                TranscriptWindowTarget::Latest => latest.clone(),
                TranscriptWindowTarget::Navigation => {
                    let mut window = latest.clone();
                    window.entries.clear();
                    window.navigation = Some(Vec::new());
                    window
                }
                _ => return None,
            };
            Some(ResponseOutcome::Ok { payload: ResponsePayload::TranscriptWindow { window } })
        }));
        let supervisor = DaemonSupervisor::connect(&daemon.address, "test".into()).unwrap();
        let (view, vcx) = test_app(cx, supervisor);
        wait_for(vcx, &view, |waku| {
            waku.state.sessions.iter().any(|session| session.id == session_id)
                && waku.boss_ui.states.values().any(|state| state.session_id == Some(session_id))
        });
        let delay = waku_client::persistence::TaskReadDelay::TwoSeconds;
        update_app(vcx, &view, |waku, window, cx| {
            waku.state.boss_experiment_enabled = true;
            waku.state.task_read_delay = delay;
            waku.state.unseen_completions.insert(session_id, unix_time());
            window.activate_window();
            waku.select_session(session_id, cx);
        });
        wait_for(vcx, &view, |waku| {
            waku.boss_ui.chat_reading.marker == Some(unread)
                && waku.boss_ui.chat_reading.opening_landing.is_none()
                && waku.transcript_row_kinds.borrow().contains(&TranscriptRowKind::BossUnreadDivider(unread))
        });
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            waku.load_transcript_history_at_top(cx);
            assert!(!waku.transcript_views[&session_id].loading_before);
        });
        assert!(!daemon.commands_for(Uuid::nil()).iter().any(|command| matches!(
            command,
            Command::ReadTranscriptWindow { request }
                if request.session_id == session_id
                    && matches!(request.target, TranscriptWindowTarget::Before { cursor }
                    if cursor.entry_id == latest_entry)
        )));
        assert!(read_app(vcx, &view, |waku| {
            waku.state.unseen_completions.contains_key(&session_id)
        }));
        cx.executor().advance_clock(delay.duration());
        wait_for(vcx, &view, |waku| !waku.state.unseen_completions.contains_key(&session_id));
        assert!(read_app(vcx, &view, |waku| {
            waku.boss_ui.chat_reading.marker == Some(unread)
                && waku.state.boss_chat_seen_events.is_empty()
        }));
    }

    fn install_boss_chat_follow_up(
        daemon: &FakeDaemon,
        view: &Entity<Waku>,
        vcx: &mut VisualTestContext,
        ids: &TwoEmployees,
    ) -> (Uuid, Uuid) {
        use waku_protocol::boss_chat::{Appearance, Prompt, Request, RequestStatus, Routing};

        let mut chat = AgentSession::new(ids.project.id, ProviderKind::Codex);
        chat.id = ids.boss;
        chat.boss_managed = true;
        chat.detail_loaded = true;
        chat.push_message(MessageRole::User, "Summarize the release.");
        chat.push_message(MessageRole::User, "Only include user-facing changes.");
        let request = chat.messages[0].id;
        let follow_up = chat.messages[1].id;
        {
            let mut state = daemon.boss.lock();
            state.employees.retain(|employee| employee.session_id != ids.first);
            for message in &chat.messages {
                state.chat_prompts.push(Prompt {
                    id: message.id,
                    text: message.visible_content().to_owned(),
                    submitted_at: message.created_at * 1000,
                    project_id: Some(ids.project.id),
                    reply_to: None,
                    reply_appearance: None,
                    reply_excerpt: None,
                    routing: Routing::Routed { request_id: request },
                });
                state.chat_appearances.push(Appearance {
                    id: message.id,
                    event_id: message.id,
                    group_id: message.id,
                    repeated_context: false,
                    priority_after: None,
                    priority_before: None,
                });
            }
            use waku_protocol::boss_chat::RequestNotice;
            state.chat_timeline.messages = chat.messages.iter().map(|m| (m.id, m.clone())).collect();
            state.chat_timeline.notices = [
                (request, RequestNotice::Started),
                (follow_up, RequestNotice::Resumed),
            ].into();
            // The original has a loaded mirror. The follow-up exists only
            // in the Boss timeline and must support all the same controls.
            chat.messages.pop();
            state.chat_requests.push(Request {
                id: request,
                project_id: Some(ids.project.id),
                version: 2,
                status: RequestStatus::Active,
                boss_sessions: vec![ids.first],
                coordinator_session: Some(ids.first),
                recovery_prompts: Default::default(),
                internal_reports: Default::default(),
                handoff_turns: Default::default(),
                coordinator_turns: [(request, Some(true)), (follow_up, None)].into(),
                resumed_prompts: [follow_up].into(),
                delegated_prompts: Default::default(),
                planning_sessions: Vec::new(),
                unconfirmed_turns: Default::default(),
                current_employees_from: 0,
                employees: Vec::new(),
            });
            state.revision += 1;
        }
        *daemon.sessions.lock().iter_mut().find(|s| s.id == ids.boss).unwrap() = chat.clone();
        update_app(vcx, view, |waku, _, cx| {
            *waku.state.session_mut(ids.boss).unwrap() = chat;
            waku.refresh_boss_states(cx);
        });
        wait_for(vcx, view, |waku| waku.boss_ui.chat_reading.request_turns.contains_key(&follow_up));
        (request, follow_up)
    }

    #[gpui::test]
    fn boss_request_composer_routes_send_and_steer_after_completion(cx: &mut gpui::TestAppContext) {
        use waku_client::boss::{BossOperation, BossResult};
        use waku_protocol::boss_chat::{RequestStatus, Routing};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let (request, _) = install_boss_chat_follow_up(&daemon, &view, vcx, &ids);
        *daemon.response_hook.lock() = Some(Arc::new(move |_, command| {
            let Command::Boss { operation: BossOperation::SubmitChatPrompt { .. } } = command
            else { return None; };
            Some(ResponseOutcome::Ok {
                payload: ResponsePayload::Boss {
                    result: BossResult::ChatRouting { routing: Routing::Routed { request_id: request } },
                },
            })
        }));
        update_app(vcx, &view, |waku, _, cx| {
            let mut snapshot = daemon.boss.lock();
            snapshot.chat_requests.last_mut().unwrap().status = RequestStatus::Completed;
            snapshot.revision += 1;
            waku.boss_tx.send((waku_client::DaemonKey::Local, snapshot.clone())).unwrap();
            drop(snapshot);
            waku.drain_boss_events(cx);
            let coordinator = waku.state.session_mut(ids.first).unwrap();
            coordinator.detail_loaded = true;
            coordinator.runtime_mode = crate::model::RuntimeMode::FullAccess;
            waku.submit_composer_submission_to(ids.first, ComposerSubmission::plain("Continue".into()), cx);
            waku.steer_session_submission(ids.first, ComposerSubmission::plain("Include tests".into()), cx);
        });
        let submissions = || daemon.commands_for(Uuid::nil()).into_iter().filter_map(|command| {
            match command {
                Command::Boss { operation: BossOperation::SubmitChatPrompt { prompt, .. } } => Some(prompt),
                _ => None,
            }
        }).collect::<Vec<_>>();
        wait_for(vcx, &view, |_| submissions().len() == 2);
        let mut prompts = submissions();
        prompts.sort_by(|a, b| a.text.cmp(&b.text));
        assert_eq!(prompts[0].text, "Continue");
        assert_eq!(prompts[1].text, "Include tests");
        assert_ne!(prompts[0].id, prompts[1].id);
        for prompt in prompts {
            assert_eq!(prompt.reply_to, Some(request));
            assert_eq!(prompt.reply_appearance, None);
        }
        assert!(!daemon.commands_for(ids.first).iter().any(|command| matches!(
            command, Command::Prompt { .. } | Command::PromptWithConfiguration { .. } | Command::Steer { .. }
        )));
    }

    fn append_long_boss_answer(waku: &mut Waku, ids: &TwoEmployees, request: Uuid) {
        use waku_protocol::boss_chat::{Appearance, Event, EventContent};

        let key = waku.transcript_boss_chat_key().unwrap();
        let state = waku.boss_ui.states.get_mut(&key).unwrap();
        let id = Uuid::new_v4();
        state.chat_events.push(Event {
            id,
            request_id: request,
            created_at: 1,
            project_id: Some(ids.project.id),
            task_id: Some(ids.first),
            outcome_id: None,
            parent_id: None,
            content: EventContent::Answer { intent: None, text: "Details.\n\n".repeat(50) },
        });
        state.chat_timeline.events.insert(id);
        state.chat_appearances.push(Appearance {
            id, event_id: id, group_id: id, repeated_context: false,
            priority_after: None, priority_before: None,
        });
        state.revision += 1;
        waku.state.boss_chat_seen_events.insert(id);
        waku.index_boss_chat_rows();
    }

    #[gpui::test]
    fn boss_chat_backward_scroll_crosses_a_short_prompt_evenly(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{ScrollDelta, ScrollEvent};
        use waku_protocol::boss_chat::RequestStatus;

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let (request, _) = install_boss_chat_follow_up(&daemon, &view, vcx, &ids);
        let list = update_app(vcx, &view, |waku, _, cx| {
            let key = waku.transcript_boss_chat_key().unwrap();
            let state = waku.boss_ui.states.get_mut(&key).unwrap();
            state.chat_requests.last_mut().unwrap().status = RequestStatus::Completed;
            append_long_boss_answer(waku, &ids, request);
            waku.pin_transcript_for_disclosure();
            let list = waku.active_transcript_rows().clone();
            list.scroll_to(ListOffset { item_ix: 2, offset_in_item: Pixels::ZERO });
            cx.notify();
            list
        });
        vcx.run_until_parked();
        // The prompt text leaves the window before its request card. A
        // spurious "Show more" would push the answer down, then pull it back.
        let start = list.bounds_for_item(2).unwrap().top();
        let height = list.measured_heights(1..2)[0].unwrap();
        for step in 1..=(f32::from(height) / 2.) as usize {
            vcx.simulate_event(ScrollEvent {
                position: list.viewport_bounds().center(),
                delta: ScrollDelta::Pixels(point(Pixels::ZERO, px(2.))),
                ..Default::default()
            });
            vcx.run_until_parked();
            let movement = list.bounds_for_item(2).unwrap().top() - start;
            assert!(
                (movement - px(2. * step as f32)).abs() < px(1.),
                "step {step} moved {movement:?}",
            );
        }
    }

    #[gpui::test]
    fn boss_chat_scrolls_evenly_past_a_request_split_by_a_quote(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{ScrollDelta, ScrollEvent};
        use waku_protocol::boss_chat::Appearance;

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let (request, follow_up) = install_boss_chat_follow_up(&daemon, &view, vcx, &ids);
        let list = update_app(vcx, &view, |waku, _, cx| {
            append_long_boss_answer(waku, &ids, request);
            waku.pin_transcript_for_disclosure();
            let list = waku.active_transcript_rows().clone();
            list.scroll_to(ListOffset { item_ix: 1, offset_in_item: Pixels::ZERO });
            cx.notify();
            list
        });
        vcx.run_until_parked();
        assert!(list.measured_heights(0..1)[0].is_some());
        update_app(vcx, &view, |waku, _, cx| {
            assert!(waku.boss_chat_row_positions.borrow().hidden_request_cards.contains(&request));
            let key = waku.transcript_boss_chat_key().unwrap();
            let state = waku.boss_ui.states.get_mut(&key).unwrap();
            // A quoted reply separates the two prompts, so the offscreen
            // first prompt now has a request card of its own.
            state.chat_appearances.insert(1, Appearance {
                id: Uuid::new_v4(), event_id: request, group_id: follow_up,
                repeated_context: true, priority_after: None, priority_before: None,
            });
            state.revision += 1;
            cx.notify();
        });
        vcx.run_until_parked();
        let before = list.bounds_for_item(2).unwrap().top();
        let distance = list.measured_heights(1..2)[0].unwrap()
            + list.logical_scroll_top().offset_in_item + px(1.);
        vcx.simulate_event(ScrollEvent {
            position: list.viewport_bounds().center(),
            delta: ScrollDelta::Pixels(point(Pixels::ZERO, distance)),
            ..Default::default()
        });
        vcx.run_until_parked();
        let movement = list.bounds_for_item(2).unwrap().top() - before;
        assert!((movement - distance).abs() < px(1.), "scrolled {distance:?}, moved {movement:?}");
    }

    #[gpui::test]
    fn boss_chat_completed_request_collapses_again_after_reopening(cx: &mut gpui::TestAppContext) {
        use waku_client::DaemonKey;
        use waku_protocol::boss_chat::RequestStatus;

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let (_, follow_up) = install_boss_chat_follow_up(&daemon, &view, vcx, &ids);
        let card = selector(format!("boss-request-{follow_up}"));
        let disclosure = selector(format!("boss-disclosure-{follow_up}"));
        let set_status = |vcx: &mut VisualTestContext, status| {
            update_app(vcx, &view, |waku, _, cx| {
                let mut snapshot = daemon.boss.lock();
                snapshot.chat_requests.last_mut().unwrap().status = status;
                snapshot.revision += 1;
                waku.boss_tx.send((DaemonKey::Local, snapshot.clone())).unwrap();
                drop(snapshot);
                waku.drain_boss_events(cx);
                cx.notify();
            });
            vcx.run_until_parked();
        };
        set_status(vcx, RequestStatus::Completed);
        assert!(vcx.debug_bounds(card).is_none());
        click(vcx, disclosure);
        assert!(vcx.debug_bounds(card).is_some());
        set_status(vcx, RequestStatus::Completed);
        assert!(vcx.debug_bounds(card).is_some());
        set_status(vcx, RequestStatus::Active);
        assert!(vcx.debug_bounds(disclosure).is_none());
        set_status(vcx, RequestStatus::Completed);
        assert!(vcx.debug_bounds(card).is_none());
        set_status(vcx, RequestStatus::Active);
        assert!(vcx.debug_bounds(card).is_some());
    }

    #[gpui::test]
    fn boss_chat_follow_up_opens_the_original_request_and_targets_its_own_prompt(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_client::DaemonKey;

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let (request, follow_up) = install_boss_chat_follow_up(&daemon, &view, vcx, &ids);
        let card = selector(format!("boss-request-{follow_up}"));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds(selector(format!("boss-request-{request}"))).is_none());
        assert!(vcx.debug_bounds(selector(format!("boss-disclosure-{request}"))).is_none());
        assert!(vcx.debug_bounds(card).is_some());
        update_app(vcx, &view, |waku, _, cx| {
            let rows = waku.selected_transcript_row_kinds();
            assert!(rows.contains(&TranscriptRowKind::BossChatContext(request)));
            assert!(rows.contains(&TranscriptRowKind::BossChatContext(follow_up)));
            let first = TranscriptRowKind::BossChatContext(request);
            let last = TranscriptRowKind::BossChatContext(follow_up);
            let pending = TranscriptRowKind::PendingPrompt(Uuid::new_v4());
            assert_eq!(waku.boss_chat_top_padding(DaemonKey::Local, Some(first), last), 24.);
            assert_eq!(waku.boss_chat_top_padding(DaemonKey::Local, Some(last), pending), 48.);
            let positions = waku.boss_chat_row_positions.borrow();
            assert!(positions.hidden_request_cards.contains(&request));
            assert!(!positions.hidden_request_cards.contains(&follow_up));
            drop(positions);
            waku.state.session_mut(ids.boss).unwrap().messages.clear();
            // A reset can restore storage order after the client sorted a
            // merged page by submission time, without changing the revision.
            let mut snapshot = daemon.boss.lock();
            snapshot.chat_prompts.reverse();
            waku.boss_tx.send((DaemonKey::Local, snapshot.clone())).unwrap();
            drop(snapshot);
            waku.drain_boss_events(cx);
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds(card).is_some());
        update_app(vcx, &view, |waku, window, cx| {
            waku.open_transcript_search(window, cx);
            assert!(waku.transcript_search_open());
        });
        vcx.simulate_keystrokes("c h a n g e s");
        update_app(vcx, &view, |waku, window, cx| {
            assert!(waku.transcript_search_highlights(follow_up, None).is_some());
            assert_eq!(waku.navigation_turns().iter().map(|turn| turn.message_id).collect::<Vec<_>>(), [request, follow_up]);
            waku.close_transcript_search(true, window, cx);
            let focus = waku.transcript_control_focus(format!("boss-request-reply-{follow_up}"), cx);
            window.focus(&focus, cx);
        });
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |waku| {
            waku.boss_ui.reply_drafts.get(&DaemonKey::Local)
                .is_some_and(|(target, _)| target.event_id == follow_up)
        });
        click(vcx, card);
        wait_for(vcx, &view, |waku| {
            waku.selected_session().is_some_and(|session| {
                session.id == ids.first && waku.session_detail_is_ready(session)
            })
        });
        read_app(vcx, &view, |waku| {
            use crate::app::sidebar::SidebarRow;

            assert!(!waku.right_panel_content_visible());
            let rows = waku.sidebar_rows_cached();
            let boss = rows
                .iter()
                .position(|row| *row == SidebarRow::Boss(DaemonKey::Local))
                .unwrap();
            assert_eq!(rows.get(boss + 1), Some(&SidebarRow::BossRequest(ids.first)));
        });
        update_app(vcx, &view, |waku, _, cx| {
            waku.submit_composer_submission(
                ComposerSubmission::plain("Focus on shortcuts.".into()),
                cx,
            );
            // Only Boss Chat queues this input. A second desktop queue entry
            // could replay it after the current coordinator finishes.
            let target = waku.state.session_mut(ids.first).unwrap();
            assert!(!target.queued_messages.iter().any(|message| message.content == "Focus on shortcuts."));
        });
        wait_for(vcx, &view, |_| {
            daemon.commands_for(Uuid::nil()).iter().any(|command| matches!(
                command,
                Command::Boss {
                    operation: waku_client::boss::BossOperation::SubmitChatPrompt { prompt, .. },
                } if prompt.reply_to == Some(request) && prompt.text == "Focus on shortcuts."
            ))
        });
        click(vcx, "navigate-back");
        wait_for(vcx, &view, |waku| waku.state.selected_session == Some(ids.boss));
        read_app(vcx, &view, |waku| {
            assert!(!waku.sidebar_rows_cached().iter().any(|row| {
                matches!(row, crate::app::sidebar::SidebarRow::BossRequest(_))
            }));
        });
        update_app(vcx, &view, |waku, window, cx| {
            let focus = waku.transcript_control_focus(format!("boss-request-stop-{follow_up}"), cx);
            window.focus(&focus, cx);
        });
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |_| {
            daemon.commands_for(Uuid::nil()).iter().any(|command| matches!(
                command,
                Command::Boss {
                    operation: waku_client::boss::BossOperation::StopChatRequest {
                        request_id, expected_version: 2,
                    },
                } if *request_id == request
            ))
        });
    }

    #[gpui::test]
    fn boss_chat_outcome_title_opens_the_originating_request(cx: &mut gpui::TestAppContext) {
        use waku_client::DaemonKey;
        use waku_protocol::boss_chat::{Appearance, Event, EventContent};

        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let (request, follow_up) = install_boss_chat_follow_up(&daemon, &view, vcx, &ids);
        let event_id = Uuid::new_v4();
        let outcome = Uuid::new_v4();
        let title = "Reduce setup to three steps";
        update_app(vcx, &view, |waku, _, cx| {
            let mut snapshot = daemon.boss.lock();
            snapshot.outcomes.push(serde_json::from_value(serde_json::json!({
                "id": outcome,
                "outcome": title,
                "createdAt": 0,
                "lastActivityAt": 0
            })).unwrap());
            let created_at = snapshot.chat_prompts.last().unwrap().submitted_at + 1;
            snapshot.chat_events.push(Event {
                id: event_id,
                created_at,
                request_id: request,
                parent_id: Some(follow_up),
                project_id: None,
                task_id: None,
                outcome_id: Some(outcome),
                content: EventContent::Outcome { completion: None, text: title.into() },
            });
            snapshot.chat_timeline.events.insert(event_id);
            snapshot.chat_appearances.push(Appearance {
                id: event_id,
                event_id,
                group_id: follow_up,
                repeated_context: false,
                priority_after: None,
                priority_before: None,
            });
            snapshot.revision += 1;
            waku.boss_tx.send((DaemonKey::Local, snapshot.clone())).unwrap();
            drop(snapshot);
            waku.drain_boss_events(cx);
            cx.notify();
        });
        vcx.run_until_parked();
        click(vcx, selector(format!("boss-outcome-body-{event_id}")));
        wait_for(vcx, &view, |waku| waku.active_boss_request_session() == Some(ids.first));
        update_app(vcx, &view, |waku, window, cx| {
            waku.open_boss_page(DaemonKey::Local, crate::app::boss::BossTab::Memory, window, cx);
        });
        read_app(vcx, &view, |waku| {
            assert_eq!(waku.state.selected_session, Some(ids.first));
            assert!(!waku.sidebar_rows_cached().iter().any(|row| {
                matches!(row, crate::app::sidebar::SidebarRow::BossRequest(_))
            }));
        });

        // There is no assignment or explicit coordinator on this legacy
        // outcome. Tasks should reach the same request via its event.
        update_app(vcx, &view, |waku, _, cx| {
            cx.set_reduce_motion(true);
            waku.select_session(ids.boss, cx);
            waku.open_right_panel_surface(crate::app::RightPanelSurface::Goals, cx);
            waku.right_panel_slide = None;
        });
        vcx.update(|window, cx| window.simulate_next_frame(cx));
        update_app(vcx, &view, |waku, window, cx| {
            assert_eq!(waku.boss_chat_key(), Some(DaemonKey::Local));
            let focus = &waku.boss_ui.goals_focus_handles[&(DaemonKey::Local, outcome)];
            window.focus(focus, cx);
        });
        vcx.simulate_keystrokes("enter");
        wait_for(vcx, &view, |waku| waku.active_boss_request_session() == Some(ids.first));
        read_app(vcx, &view, |waku| {
            assert_eq!(waku.transcript_session_id(), Some(ids.first));
            assert!(!waku.right_panel_content_visible());
        });
    }

    #[gpui::test]
    fn boss_chat_groups_started_outcomes_under_the_latest_request_event(
        cx: &mut gpui::TestAppContext,
    ) {
        use waku_client::boss::{Assignment, EmployeeLifecycle, OutcomeState};
        use waku_protocol::boss_chat::{Intent, Prompt, Request, RequestStatus, Routing};

        let (_env, _daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        update_app(vcx, &view, |waku, _, _| {
            waku.state.boss_experiment_enabled = true;
            let state = waku
                .boss_ui
                .states
                .values_mut()
                .find(|state| state.session_id == Some(ids.boss))
                .unwrap();
            let request = Uuid::new_v4();
            let outcome = Uuid::new_v4();
            state.outcomes.push(serde_json::from_value(serde_json::json!({
                "id": outcome,
                "outcome": "Reduce setup to three steps",
                "createdAt": 0,
                "lastActivityAt": 0
            })).unwrap());
            for employee in &mut state.employees {
                employee.set_lifecycle(EmployeeLifecycle::Queued, 0);
                employee.assignment = Some(Assignment {
                    outcome_id: outcome,
                    delivery: None,
                    after_success: String::new(),
                    finishes_outcome: false,
                    prerequisites: Vec::new(),
                });
            }
            state.chat_requests.push(Request {
                id: request,
                project_id: Some(ids.project.id),
                version: 1,
                status: RequestStatus::Active,
                boss_sessions: Vec::new(),
                coordinator_session: None,
                recovery_prompts: Default::default(),
                internal_reports: Default::default(),
                handoff_turns: Default::default(),
                coordinator_turns: Default::default(),
                resumed_prompts: Default::default(),
                delegated_prompts: Default::default(),
                planning_sessions: Vec::new(),
                unconfirmed_turns: Default::default(),
                current_employees_from: 0,
                employees: vec![ids.first, ids.second],
            });
            state.revision += 1;
            waku.index_boss_chat_rows();
            assert!(waku.boss_ui.chat_reading.started_outcomes.is_empty());

            let key = waku.boss_chat_key().unwrap();
            let state = waku.boss_ui.states.get_mut(&key).unwrap();
            for employee in &mut state.employees {
                employee.set_lifecycle(EmployeeLifecycle::Working, 0);
            }
            state.revision += 1;
            waku.index_boss_chat_rows();
            assert_eq!(waku.boss_ui.chat_reading.started_outcomes.len(), 1);
            assert_eq!(waku.boss_ui.chat_reading.started_outcomes[&request], [0]);

            let state = waku.boss_ui.states.get_mut(&key).unwrap();
            let follow_up = Uuid::new_v4();
            let request_state = state.chat_requests.last_mut().unwrap();
            request_state.coordinator_session = Some(Uuid::new_v4());
            request_state.coordinator_turns.insert(follow_up, None);
            for (id, submitted_at, intent) in [
                (follow_up, 2, Intent::FollowUp),
                (request, 1, Intent::Request),
                (Uuid::new_v4(), 3, Intent::Status),
            ] {
                state.chat_prompts.push(Prompt {
                    id,
                    text: "Check setup".into(),
                    submitted_at,
                    project_id: Some(ids.project.id),
                    reply_to: None,
                    reply_appearance: None,
                    reply_excerpt: None,
                    routing: Routing::Classified { request_id: request, intent },
                });
            }
            request_state.coordinator_turns.insert(request, Some(true));
            state.outcomes[0].state = OutcomeState::Completed;
            state.revision += 1;
            waku.index_boss_chat_rows();
            assert_eq!(waku.boss_ui.chat_reading.started_outcomes.len(), 1);
            assert_eq!(waku.boss_ui.chat_reading.started_outcomes[&follow_up], [0]);
            assert_eq!(waku.boss_ui.chat_reading.outcome_requests[&outcome], request);
        });
    }

    #[gpui::test]
    fn boss_chat_surfaces_coordinator_and_employee_approvals(cx: &mut gpui::TestAppContext) {
        use waku_protocol::boss_chat::{Request, RequestStatus};
        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let built = update_app(vcx, &view, |waku, window, cx| {
            let state = waku.boss_ui.states.values_mut()
                .find(|state| state.session_id == Some(ids.boss)).unwrap();
            state.employees.retain(|employee| employee.session_id != ids.first);
            state.employees[0].supervisor_id = ids.first;
            let handoff = Uuid::new_v4();
            state.chat_requests.push(Request {
                id: Uuid::new_v4(),
                project_id: Some(ids.project.id),
                version: 1,
                status: RequestStatus::Active,
                boss_sessions: vec![ids.first],
                coordinator_session: Some(ids.first),
                recovery_prompts: Default::default(),
                internal_reports: Default::default(),
                handoff_turns: [handoff].into(),
                coordinator_turns: [(handoff, None)].into(),
                resumed_prompts: Default::default(),
                delegated_prompts: Default::default(),
                planning_sessions: Vec::new(),
                unconfirmed_turns: Default::default(),
                current_employees_from: 0,
                employees: vec![ids.second],
            });
            state.revision += 1;
            let request = state.chat_requests.last().unwrap().clone();
            assert!(request.following_up());
            assert_eq!(waku.boss_request_display_status(&request), RequestStatus::Active);
            for session_id in [ids.first, ids.second] {
                waku.runtimes.get_mut(&session_id).unwrap().pending_permission =
                    Some(pending_permission("request-approval"));
                assert_eq!(waku.boss_request_display_status(&request), RequestStatus::Blocked);
            }
            waku.index_boss_chat_rows();
            waku.render_employee_requests(window, cx).len()
        });
        assert_eq!(built, 2);
        update_app(vcx, &view, |waku, _, cx| {
            waku.respond_permission(ids.first, "request-approval".into(), "allow".into(), cx);
        });
        wait_for(vcx, &view, |_| {
            daemon.wire_responses(ids.first).iter().any(|command| matches!(
                command,
                Command::Respond { request_id, option_id }
                    if request_id == "request-approval" && option_id == "allow"
            ))
        });
        assert!(daemon.wire_responses(ids.second).is_empty());
    }

    /// Two employees pinned atop the boss transcript: each card's click
    /// resolves its own session's request on its own runtime — the same
    /// named request id on a sibling is never touched.
    #[gpui::test]
    fn supervisor_card_answers_the_employee_session_it_names(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        update_app(vcx, &view, |waku, _, cx| {
            waku.runtimes.get_mut(&ids.first).unwrap().pending_permission =
                Some(pending_permission("req-shared"));
            waku.runtimes.get_mut(&ids.second).unwrap().pending_permission =
                Some(pending_permission("req-shared"));
            cx.notify();
        });
        // The roster resolves the supervisor chat and each employee's
        // pending ask builds exactly one card before paint is involved.
        let built = update_app(vcx, &view, |waku, window, cx| {
            assert!(matches!(
                waku.main_screen(false),
                super::super::render::MainScreen::Session
            ));
            waku.render_employee_requests(window, cx).len()
        });
        assert_eq!(built, 2);
        assert!(
            card_painted(vcx, "transcript-top-strip"),
            "the pinned strip itself should paint when cards exist"
        );
        assert!(card_painted(
            vcx,
            selector(format!("permission-option-{}-req-shared-allow", ids.first))
        ));
        assert!(card_painted(
            vcx,
            selector(format!("permission-option-{}-req-shared-allow", ids.second))
        ));
        click(
            vcx,
            selector(format!("permission-option-{}-req-shared-allow", ids.first)),
        );
        wait_for(vcx, &view, |_| {
            daemon.wire_responses(ids.first).iter().any(|command| matches!(
                command,
                Command::Respond { request_id, option_id }
                    if request_id == "req-shared" && option_id == "allow"
            ))
        });
        // The response rode the employee's runtime, not the selected boss
        // session's — the recorded envelope proves the routing.
        assert!(daemon.commands.lock().iter().any(|recorded| {
            recorded.session_id == ids.first
                && recorded.runtime_id == ids.first_runtime
                && matches!(
                    recorded.command,
                    Command::Respond { ref request_id, .. } if request_id == "req-shared"
                )
        }));
        assert!(daemon.wire_responses(ids.second).is_empty());
        read_app(vcx, &view, |waku| {
            assert!(waku.runtimes[&ids.first].pending_permission.is_none());
            assert_eq!(
                waku.runtimes[&ids.second]
                    .pending_permission
                    .as_ref()
                    .map(|pending| pending.request_id.as_str()),
                Some("req-shared")
            );
        });
        // The settled card drops off the supervisor transcript while the
        // sibling's identical ask still renders.
        assert!(!card_painted(
            vcx,
            selector(format!("permission-option-{}-req-shared-allow", ids.first))
        ));
        assert!(card_painted(
            vcx,
            selector(format!("permission-option-{}-req-shared-allow", ids.second))
        ));
        // The second employee's own task surface resolves the same way —
        // open it and click the sibling card's Deny.
        update_app(vcx, &view, |waku, _, cx| {
            waku.state.selected_session = Some(ids.second);
            cx.notify();
        });
        click(
            vcx,
            selector(format!("permission-option-{}-req-shared-deny", ids.second)),
        );
        wait_for(vcx, &view, |_| {
            daemon.wire_responses(ids.second).iter().any(|command| matches!(
                command,
                Command::Respond { request_id, option_id }
                    if request_id == "req-shared" && option_id == "deny"
            ))
        });
    }

    /// A card rendered for a request that settled or was superseded
    /// between paint and click answers nothing, and duplicate answers
    /// settle nothing twice.
    #[gpui::test]
    fn stale_and_duplicate_card_answers_settle_nothing(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        update_app(vcx, &view, |waku, _, cx| {
            let runtime = waku.runtimes.get_mut(&ids.first).unwrap();
            runtime.pending_permission = Some(pending_permission("req-stale"));
            cx.notify();
        });
        assert!(card_painted(
            vcx,
            selector(format!("permission-option-{}-req-stale-allow", ids.first))
        ));
        // A newer request lands before the click — the painted button
        // still names the old request id and must not authorize it.
        update_app(vcx, &view, |waku, _, _| {
            waku.runtimes.get_mut(&ids.first).unwrap().pending_permission =
                Some(pending_permission("req-current"));
        });
        let bounds = vcx
            .debug_bounds(selector(format!(
                "permission-option-{}-req-stale-allow",
                ids.first
            )))
            .expect("the stale card is still painted");
        vcx.simulate_click(bounds.center(), gpui::Modifiers::none());
        std::thread::sleep(Duration::from_millis(150));
        assert!(daemon.wire_responses(ids.first).is_empty());
        read_app(vcx, &view, |waku| {
            assert_eq!(
                waku.runtimes[&ids.first]
                    .pending_permission
                    .as_ref()
                    .map(|pending| pending.request_id.as_str()),
                Some("req-current")
            );
        });
        // Stale ids across every card kind settle nothing either.
        update_app(vcx, &view, |waku, _, cx| {
            let runtime = waku.runtimes.get_mut(&ids.first).unwrap();
            runtime.pending_daemon_request = Some(pending_permission("agent-rename-live"));
            runtime.pending_user_input = Some(PendingUserInput::new(
                "ask-live".into(),
                vec![UserInputQuestion {
                    id: "q1".into(),
                    header: "H".into(),
                    question: "Pick".into(),
                    options: vec![UserInputOption {
                        label: "A".into(),
                        description: None,
                    }],
                    multi_select: false,
                }],
            ));
            waku.respond_daemon_request(ids.first, "agent-rename-stale".into(), "deny".into(), cx);
            waku.select_user_input_option(ids.first, "ask-stale".into(), "A".into(), cx);
            waku.advance_user_input(ids.first, "ask-stale".into(), cx);
            waku.dismiss_user_input(ids.first, "ask-stale".into(), cx);
            waku.clarify_user_input(ids.first, "ask-stale".into(), cx);
            // Another session's request id never answers this session.
            waku.respond_permission(ids.second, "req-current".into(), "allow".into(), cx);
        });
        std::thread::sleep(Duration::from_millis(150));
        assert!(daemon.wire_responses(ids.second).is_empty());
        read_app(vcx, &view, |waku| {
            let runtime = &waku.runtimes[&ids.first];
            assert!(runtime.pending_daemon_request.is_some());
            assert!(runtime.pending_user_input.is_some());
            assert!(runtime.pending_permission.is_some());
        });
        // A real answer lands once; a duplicate resolves nothing twice.
        update_app(vcx, &view, |waku, _, cx| {
            waku.respond_permission(ids.first, "req-current".into(), "allow".into(), cx);
            waku.respond_permission(ids.first, "req-current".into(), "allow".into(), cx);
        });
        wait_for(vcx, &view, |_| {
            !daemon.wire_responses(ids.first).is_empty()
        });
        let responds = daemon
            .commands_for(ids.first)
            .iter()
            .filter(|command| matches!(command, Command::Respond { .. }))
            .count();
        assert_eq!(responds, 1);
    }

    /// Employee question cards keep selections and typed custom answers on
    /// the employee they belong to, and submit the full answer set to the
    /// employee's runtime when the last question advances.
    #[gpui::test]
    fn employee_question_card_answers_stay_on_the_employee(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        let questions = |request: &str| {
            PendingUserInput::new(
                request.into(),
                vec![
                    UserInputQuestion {
                        id: "q1".into(),
                        header: "H1".into(),
                        question: "First?".into(),
                        options: vec![UserInputOption {
                            label: "A".into(),
                            description: None,
                        }],
                        multi_select: false,
                    },
                    UserInputQuestion {
                        id: "q2".into(),
                        header: "H2".into(),
                        question: "Second?".into(),
                        options: Vec::new(),
                        multi_select: false,
                    },
                ],
            )
        };
        update_app(vcx, &view, |waku, _, cx| {
            waku.runtimes.get_mut(&ids.first).unwrap().pending_user_input =
                Some(questions("ask-first"));
            waku.runtimes.get_mut(&ids.second).unwrap().pending_user_input =
                Some(questions("ask-second"));
            cx.notify();
        });
        // Each employee card mounts its own answer field.
        assert!(card_painted(
            vcx,
            selector(format!("user-input-option-{}-ask-first-0-0", ids.first))
        ));
        click(
            vcx,
            selector(format!("user-input-option-{}-ask-first-0-0", ids.first)),
        );
        click(
            vcx,
            selector(format!("user-input-continue-{}-ask-first-0", ids.first)),
        );
        // Type a custom answer into the employee card's own field — not
        // the shared input the selected session's card would edit.
        let input = read_app(vcx, &view, |waku| {
            waku.employee_input_answers
                .get(&ids.first)
                .cloned()
                .expect("the employee card mounted its answer field")
        });
        vcx.update(|window, app| {
            let focus = input.read(app).focus_handle(app);
            window.focus(&focus, app);
        });
        vcx.simulate_input("custom answer");
        vcx.run_until_parked();
        update_app(vcx, &view, |waku, _, cx| {
            waku.submit_user_input_custom_answer(ids.first, "custom answer".into(), cx);
        });
        wait_for(vcx, &view, |_| {
            daemon
                .wire_responses(ids.first)
                .iter()
                .any(|command| matches!(command, Command::RespondUserInput { .. }))
        });
        let answers = daemon
            .commands_for(ids.first)
            .iter()
            .find_map(|command| match command {
                Command::RespondUserInput { request_id, answers }
                    if request_id == "ask-first" =>
                {
                    Some(answers.clone())
                }
                _ => None,
            })
            .expect("the employee's answers reached the daemon");
        assert_eq!(
            answers,
            vec![
                UserInputAnswer {
                    question_id: "q1".into(),
                    answers: vec!["A".into()]
                },
                UserInputAnswer {
                    question_id: "q2".into(),
                    answers: vec!["custom answer".into()]
                },
            ]
        );
        read_app(vcx, &view, |waku| {
            assert!(waku.runtimes[&ids.first].pending_user_input.is_none());
            let second = waku.runtimes[&ids.second]
                .pending_user_input
                .as_ref()
                .unwrap();
            assert!(second.selections.is_empty());
            assert!(second.custom_answers.is_empty());
            assert_eq!(second.question_index, 0);
            assert!(daemon.wire_responses(ids.second).is_empty());
        });
    }

    /// Daemon-owned asks surface on the supervisor transcript too, and
    /// replayed pending asks repopulate a freshly attached runtime — the
    /// reconnect path — while a settle for a different request clears
    /// nothing and a matching one drops the card everywhere.
    #[gpui::test]
    fn daemon_requests_and_pending_state_replay_on_reconnect(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, view, vcx, supervisor, ids) = two_employee_app(cx);
        // Hydrate the employee so provider asks pass the turn gate.
        update_app(vcx, &view, |waku, _, cx| {
            waku.ensure_session_loaded(ids.first, cx);
        });
        wait_for(vcx, &view, |waku| {
            waku.state
                .sessions
                .iter()
                .any(|session| session.id == ids.first && session.detail_loaded)
        });
        daemon.send_event(
            ids.first,
            ids.first_runtime,
            1,
            waku_client::WireDriverEvent::new(
                "permission",
                serde_json::json!({
                    "requestId": "agent-rename-req",
                    "title": "Rename session?",
                    "detail": "rename to worker-1",
                    "options": [
                        {"id": "allow", "label": "Allow", "allow": true},
                        {"id": "deny", "label": "Deny", "allow": false}
                    ]
                }),
            ),
        );
        wait_for(vcx, &view, |waku| {
            waku
                .runtimes
                .get(&ids.first)
                .is_some_and(|runtime| runtime.pending_daemon_request.is_some())
        });
        // The daemon ask builds a supervisor card for the employee, and the
        // respond path the card's button invokes lands on its runtime.
        let built = update_app(vcx, &view, |waku, window, cx| {
            waku.render_employee_requests(window, cx).len()
        });
        assert_eq!(built, 1);
        update_app(vcx, &view, |waku, _, cx| {
            waku.respond_daemon_request(
                ids.first,
                "agent-rename-req".into(),
                "allow".into(),
                cx,
            );
        });
        wait_for(vcx, &view, |_| {
            daemon.wire_responses(ids.first).iter().any(|command| {
                matches!(
                    command,
                    Command::Respond { request_id, option_id }
                        if request_id == "agent-rename-req" && option_id == "allow"
                )
            })
        });
        // Reconnect: a fresh runtime attach starts empty, and the daemon's
        // replayed asks repopulate it. A settle naming a different request
        // clears nothing; one naming a live ask drops its card.
        let new_runtime = Uuid::new_v4();
        update_app(vcx, &view, |waku, _, _| {
            let runtime = attach_runtime(waku, &supervisor, ids.first, new_runtime);
            waku.runtimes.insert(ids.first, runtime);
        });
        daemon.send_event(
            ids.first,
            new_runtime,
            1,
            waku_client::WireDriverEvent::new(
                "permission",
                serde_json::json!({
                    "requestId": "req-replayed",
                    "title": "Allow?",
                    "detail": "replayed ask",
                    "options": [
                        {"id": "allow", "label": "Allow", "allow": true},
                        {"id": "deny", "label": "Deny", "allow": false}
                    ]
                }),
            ),
        );
        daemon.send_event(
            ids.first,
            new_runtime,
            2,
            waku_client::WireDriverEvent::new(
                "userInputRequested",
                serde_json::json!({
                    "requestId": "ask-replayed",
                    "questions": [{
                        "id": "q1",
                        "header": "H",
                        "question": "Pick",
                        "options": [{"label": "A"}]
                    }]
                }),
            ),
        );
        daemon.send_event(
            ids.first,
            new_runtime,
            3,
            waku_client::WireDriverEvent::new(
                "requestSettled",
                serde_json::json!({ "requestId": "req-never-pending" }),
            ),
        );
        wait_for(vcx, &view, |waku| {
            waku.runtimes.get(&ids.first).is_some_and(|runtime| {
                runtime.pending_permission.is_some() && runtime.pending_user_input.is_some()
            })
        });
        // Questions outrank permissions for the card's primary lane.
        assert!(card_painted(
            vcx,
            selector(format!("user-input-option-{}-ask-replayed-0-0", ids.first))
        ));
        daemon.send_event(
            ids.first,
            new_runtime,
            4,
            waku_client::WireDriverEvent::new(
                "requestSettled",
                serde_json::json!({ "requestId": "req-replayed" }),
            ),
        );
        wait_for(vcx, &view, |waku| {
            waku.runtimes
                .get(&ids.first)
                .is_some_and(|runtime| runtime.pending_permission.is_none())
        });
        // The settle drops the supervisor card too — a live user-input ask
        // stays up until its own answer or settle.
        assert!(!card_painted(
            vcx,
            selector(format!("permission-option-{}-req-replayed-allow", ids.first))
        ));
        assert!(card_painted(
            vcx,
            selector(format!("user-input-option-{}-ask-replayed-0-0", ids.first))
        ));
    }

    /// The encoded computer-use approval surfaces on the supervisor card
    /// too — its decision rides the named employee's runtime, never the
    /// boss session's.
    #[gpui::test]
    fn computer_approval_card_answers_the_employee_it_names(cx: &mut gpui::TestAppContext) {
        let (_env, daemon, view, vcx, _supervisor, ids) = two_employee_app(cx);
        update_app(vcx, &view, |waku, _, cx| {
            waku
                .runtimes
                .get_mut(&ids.first)
                .unwrap()
                .pending_computer_approval = Some(crate::computer_use::PendingComputerApproval {
                request: crate::computer_use::ComputerToolRequest {
                    call_id: "call-1".into(),
                    tool: "use".into(),
                    arguments: serde_json::json!({"action": "click"}),
                },
                target: crate::computer_use::ComputerTarget {
                    window_id: 1,
                    bundle_id: "com.example.app".into(),
                    team_id: None,
                    app_name: "Example".into(),
                    window_title: "Window".into(),
                    width: 100,
                    height: 100,
                },
                sensitive: false,
            });
            cx.notify();
        });
        assert!(card_painted(
            vcx,
            selector(format!("computer-option-{}-call-1-task", ids.first))
        ));
        click(
            vcx,
            selector(format!("computer-option-{}-call-1-task", ids.first)),
        );
        wait_for(vcx, &view, |_| {
            daemon
                .commands_for(ids.first)
                .iter()
                .any(|command| matches!(
                    command,
                    Command::RunComputerTool { request } if request.call_id == "call-1"
                ))
        });
        read_app(vcx, &view, |waku| {
            assert!(waku.runtimes[&ids.first]
                .pending_computer_approval
                .is_none());
            assert!(daemon
                .commands_for(ids.second)
                .iter()
                .all(|command| !matches!(command, Command::RunComputerTool { .. })));
        });
    }
}
