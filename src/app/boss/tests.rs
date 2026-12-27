use super::avatars::{
    AVATAR_CACHE_LIMIT, AVATAR_MAX_ATTEMPTS, avatar_bucket, avatar_scale, gaze_animates,
    gaze_blink_closed, gaze_eye_shift, gaze_look_offset, global_avatar_style_operation,
};
use super::deliverables::{
    sidebar_deliverable_action_slot, sidebar_deliverable_unread_status_slot,
};
use super::history_search::{
    HistoryDateRange, boss_history_hit_id, boss_history_rows, boss_history_search_active,
    merge_history_page,
};
use super::presentation::{
    ChainControls, chain_controls, chain_gate_decision, persona_layers_document,
};
use super::sidebar_rows::{boss_sidebar_detail_line, employee_sidebar_details};
use super::submission::{BossComposerSend, ComposerTargetPick, composer_target_pick_for_context};
use super::*;
use waku_client::boss::{BossDeliverable, BossResourcePolicy};

#[test]
fn employee_sidebar_details_follow_the_session_workspace_and_activity() {
    let now = 1_000;
    let mut employee = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    employee.workspace = SessionWorkspace::Worktree {
        path: PathBuf::from("/tmp/employee"),
        name: "employee".to_owned(),
        branch: Some("feature/sidebar".to_owned()),
        base_branch: None,
        adopted_by: None,
        borrowed: false,
    };
    employee.last_reply_at = Some(880);

    assert_eq!(
        employee_sidebar_details(Some(&employee), now, false),
        (true, Some(sidebar::format_time_ago(120)))
    );

    employee.workspace = SessionWorkspace::Local;
    assert_eq!(
        employee_sidebar_details(Some(&employee), now, false),
        (false, Some(sidebar::format_time_ago(120)))
    );
    assert_eq!(
        employee_sidebar_details(Some(&employee), now, true),
        (false, Some(sidebar::sidebar_short_date(880, now)))
    );
    assert_eq!(employee_sidebar_details(None, now, false), (false, None));
}

#[test]
fn deliverable_activation_only_navigates_for_previewable_files() {
    assert_eq!(
        deliverable_activation_action(Path::new("report.md"), false, true),
        DeliverableActivationAction::Preview
    );
    assert_eq!(
        deliverable_activation_action(Path::new("archive.zip"), false, true),
        DeliverableActivationAction::RevealInFileManager
    );
    assert_eq!(
        deliverable_activation_action(Path::new("folder.md"), true, false),
        DeliverableActivationAction::RevealInFileManager
    );
    assert_eq!(
        deliverable_activation_action(Path::new("missing.md"), false, false),
        DeliverableActivationAction::RevealInFileManager
    );
}

fn deliverable_state(updated_at: u64, viewed_at: Option<u64>) -> BossState {
    BossState {
        chat_prompts: Vec::new(),
        chat_timeline: Default::default(),
        chat_submissions: Vec::new(),
        chat_requests: Vec::new(),
        chat_events: Vec::new(),
        chat_appearances: Vec::new(),
        chat_read_position: None,
        counsel: Default::default(),
        require_verified_employees: true,
        employee_prompt_controls: Default::default(),
        identity: BossIdentity {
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
        session_id: None,
        rotation: None,
        personas: Vec::new(),
        employees: Vec::new(),
        retired_employees: Default::default(),
        deliverables: vec![BossDeliverable {
            id: Uuid::nil(),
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
        }],
        goals_viewed_at: None,
        planning: Vec::new(),
        outcomes: Vec::new(),
        instruction_pins: Vec::new(),
        completion_reports: Vec::new(),
        resource_policy: BossResourcePolicy::default(),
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

struct DeliverableHoverLayoutHarness;

struct EmployeeSidebarDetailLayoutHarness;

impl Render for EmployeeSidebarDetailLayoutHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::current(cx);
        div().size_full().child(
            boss_sidebar_detail_line(
                div()
                    .id("employee-sidebar-job-title")
                    .debug_selector(|| "employee-sidebar-job-title".into())
                    .child("A very long employee job title that must yield space")
                    .into_any_element(),
                "A very long employee job title that must yield space",
                Some("icons/hammer.svg"),
                true,
                &theme,
                None,
                Some(
                    div()
                        .id("employee-sidebar-metadata")
                        .debug_selector(|| "employee-sidebar-metadata".into())
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(icon("icons/fork.svg", 11.0, theme.text_tertiary))
                        .child("2m ago")
                        .into_any_element(),
                ),
            )
            .id("employee-sidebar-detail-line")
            .debug_selector(|| "employee-sidebar-detail-line".into())
            .w(px(180.0)),
        )
    }
}

#[gpui::test]
fn employee_sidebar_metadata_stays_on_the_truncated_title_line(cx: &mut gpui::TestAppContext) {
    let (_view, cx) = cx.add_window_view(|_, _| EmployeeSidebarDetailLayoutHarness);
    cx.run_until_parked();

    let line = cx.debug_bounds("employee-sidebar-detail-line").unwrap();
    let metadata = cx.debug_bounds("employee-sidebar-metadata").unwrap();
    let title = cx.debug_bounds("employee-sidebar-job-title").unwrap();
    assert!(title.size.width > px(0.0));
    assert!(title.size.width < px(120.0));
    assert!(title.right() < metadata.origin.x);
    assert!(metadata.origin.x > line.origin.x);
    assert!(metadata.right() <= line.right());
    assert_eq!(metadata.center().y, line.center().y);
    assert_eq!(line.size.width, px(180.0));
}

impl Render for DeliverableHoverLayoutHarness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let group = SharedString::from("deliverable-hover-layout");
        div().size_full().child(
            div()
                .id("deliverable-layout-row")
                .debug_selector(|| "deliverable-layout-row".into())
                .group(group.clone())
                .relative()
                .w(px(240.0))
                .h(px(32.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(div().flex_1().min_w_0())
                .child(
                    sidebar_deliverable_action_slot(group.clone())
                        .id("deliverable-layout-pin")
                        .debug_selector(|| "deliverable-layout-pin".into()),
                )
                .child(
                    sidebar_deliverable_action_slot(group.clone())
                        .id("deliverable-layout-archive")
                        .debug_selector(|| "deliverable-layout-archive".into()),
                )
                .child(
                    sidebar_deliverable_unread_status_slot(
                        group,
                        SharedString::from("deliverable-layout-status"),
                        div().size(px(7.0)).rounded_full(),
                    )
                    .debug_selector(|| "deliverable-layout-status".into()),
                ),
        )
    }
}

#[gpui::test]
fn deliverable_hover_actions_take_the_unread_status_slot(cx: &mut gpui::TestAppContext) {
    let (_view, cx) = cx.add_window_view(|_, _| DeliverableHoverLayoutHarness);
    cx.run_until_parked();

    let row = cx.debug_bounds("deliverable-layout-row").unwrap();
    let status = cx.debug_bounds("deliverable-layout-status").unwrap();
    let pin = cx.debug_bounds("deliverable-layout-pin").unwrap();
    let archive = cx.debug_bounds("deliverable-layout-archive").unwrap();
    assert_eq!(status.right(), row.right());
    assert_eq!(status.size.width, px(12.0));
    assert_eq!(pin.size.width, px(0.0));
    assert_eq!(archive.size.width, px(0.0));

    cx.simulate_mouse_move(row.center(), None, Modifiers::none());
    cx.run_until_parked();

    let status = cx.debug_bounds("deliverable-layout-status").unwrap();
    let pin = cx.debug_bounds("deliverable-layout-pin").unwrap();
    let archive = cx.debug_bounds("deliverable-layout-archive").unwrap();
    assert_eq!(status.right(), row.right());
    assert_eq!(status.size.width, px(12.0));
    assert_eq!(pin.size.width, px(20.0));
    assert_eq!(archive.size.width, px(20.0));
    assert_eq!(archive.right(), row.right());
    assert!(archive.origin.x < status.origin.x);
}

#[test]
fn unread_deliverable_forgets_its_page_scroll_position() {
    let key = DaemonKey::Local;
    let page = (key, Uuid::nil());
    let mut ui = BossUi::default();
    let scrolled = ListState::new(8, ListAlignment::Top, px(1024.0));
    scrolled.scroll_to(gpui::ListOffset {
        item_ix: 5,
        offset_in_item: px(12.0),
    });
    ui.deliverable_page_scroll.insert(page, scrolled.clone());

    // Re-published after the last view: opening starts at the top.
    ui.states.insert(key, deliverable_state(200, Some(100)));
    ui.forget_unread_deliverable_scroll(key, Uuid::nil());
    assert!(!ui.deliverable_page_scroll.contains_key(&page));

    // Never opened at all reads the same way.
    ui.deliverable_page_scroll.insert(page, scrolled.clone());
    ui.states.insert(key, deliverable_state(200, None));
    ui.forget_unread_deliverable_scroll(key, Uuid::nil());
    assert!(!ui.deliverable_page_scroll.contains_key(&page));

    // Still read since the last publish: the position survives a reopen.
    ui.deliverable_page_scroll.insert(page, scrolled.clone());
    ui.states.insert(key, deliverable_state(100, Some(200)));
    ui.forget_unread_deliverable_scroll(key, Uuid::nil());
    assert!(ui.deliverable_page_scroll.contains_key(&page));
}

/// A published plan document (`plan_id`) belongs to its planning
/// flow, so the Deliverables library skips it under every filter
/// while ordinary records keep listing.
#[test]
fn plan_document_deliverables_stay_out_of_the_library() {
    let mut state = deliverable_state(100, None);
    let plan_id = Uuid::new_v4();
    let ordinary = state.deliverables[0].clone();
    let mut plan_live = ordinary.clone();
    plan_live.id = Uuid::new_v4();
    plan_live.plan_id = Some(plan_id);
    let mut plan_pinned = plan_live.clone();
    plan_pinned.id = Uuid::new_v4();
    plan_pinned.pinned_at = Some(100);
    let mut plan_dormant = plan_live.clone();
    plan_dormant.id = Uuid::new_v4();
    plan_dormant.dormant_at = Some(100);
    let mut plan_archived = plan_live.clone();
    plan_archived.id = Uuid::new_v4();
    plan_archived.archived_at = Some(100);
    let mut ordinary_archived = ordinary.clone();
    ordinary_archived.id = Uuid::new_v4();
    ordinary_archived.archived_at = Some(100);
    let plan_owned = [
        plan_live.id,
        plan_pinned.id,
        plan_dormant.id,
        plan_archived.id,
    ];
    state.deliverables = vec![
        plan_live,
        plan_pinned,
        plan_dormant,
        plan_archived,
        ordinary.clone(),
        ordinary_archived.clone(),
    ];

    for filter in [
        BossDeliverablesFilter::All,
        BossDeliverablesFilter::Pinned,
        BossDeliverablesFilter::Dormant,
        BossDeliverablesFilter::Archived,
    ] {
        let rows = boss_deliverable_rows(&state, filter);
        for id in plan_owned {
            assert!(!rows.contains(&BossItem::Deliverable(id)));
        }
    }
    assert_eq!(
        boss_deliverable_rows(&state, BossDeliverablesFilter::All),
        vec![BossItem::Deliverable(ordinary.id)]
    );
    assert_eq!(
        boss_deliverable_rows(&state, BossDeliverablesFilter::Archived),
        vec![BossItem::Deliverable(ordinary_archived.id)]
    );
}

fn boss_employee(created_at: Option<u64>) -> waku_protocol::boss::BossEmployee {
    waku_protocol::boss::BossEmployee {
        number: None,
        controller_id: None,
        purpose: None,
        assignment_kind: Default::default(),
        plan_binding: None,
        plan_readiness: None,
        plan_blockers: Vec::new(),
        session_id: Uuid::new_v4(),
        supervisor_id: Uuid::new_v4(),
        identity: BossIdentity {
            id: Uuid::new_v4(),
            name: String::new(),
            avatar_seed: String::new(),
            avatar_style: Default::default(),
        },
        job_title: String::new(),
        persona_id: Uuid::new_v4(),
        work_goal: waku_protocol::boss::EmployeeGoal::Errand,
        created_at,
        icon: None,
        permissions: PersonaPermissions::default(),
        boss_authority: false,
        pinned_files: Vec::new(),
        workspace_transition: false,
        expired_at: None,
        needs_attention: false,
        attention_viewed_at: None,
        blocker: None,
        blocker_event_id: None,
        cancelled: false,
        expiry: None,
        state: waku_protocol::boss::EmployeeLifecycle::Working.into(),
        ticket: None,
        queued_at: None,
        request_id: None,
        request_fingerprint: None,
        plan_id: None,
        item_id: None,
        assignment: None,
    }
}

#[test]
fn employee_attention_unread_rearms_on_expiry_and_view_stamp() {
    let mut employee = boss_employee(None);
    employee.needs_attention = true;
    assert!(!employee_attention_is_unread(&employee));

    employee.state = waku_protocol::boss::EmployeeLifecycle::Expired.into();
    employee.expired_at = Some(100);
    assert!(employee_attention_is_unread(&employee));
    employee.attention_viewed_at = Some(99);
    assert!(employee_attention_is_unread(&employee));
    employee.attention_viewed_at = Some(100);
    assert!(!employee_attention_is_unread(&employee));

    // A fresh manual flag clears its prior view stamp, even when the
    // employee's old expiry has not changed.
    employee.attention_viewed_at = None;
    assert!(employee_attention_is_unread(&employee));
    employee.state = waku_protocol::boss::EmployeeLifecycle::Working.into();
    assert!(!employee_attention_is_unread(&employee));
    employee.state = waku_protocol::boss::EmployeeLifecycle::Expired.into();
    employee.needs_attention = false;
    assert!(!employee_attention_is_unread(&employee));
}

#[test]
fn employees_keep_active_order_and_sort_idle_by_latest_completion() {
    let mut queued = boss_employee(Some(300));
    queued.state = waku_protocol::boss::EmployeeLifecycle::Queued.into();
    let working = boss_employee(Some(200));

    let mut created_later = boss_employee(Some(900));
    created_later.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 950);
    let mut completed_later = boss_employee(Some(100));
    completed_later.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 950);
    let mut tie_first = boss_employee(Some(1));
    tie_first.session_id = Uuid::from_u128(1);
    tie_first.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 950);
    let mut tie_second = boss_employee(Some(2));
    tie_second.session_id = Uuid::from_u128(2);
    tie_second.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 950);
    let mut legacy_reply = boss_employee(Some(50));
    legacy_reply.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 950);
    let mut no_completion = boss_employee(Some(70));
    no_completion.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 950);

    let session_for = |id, created_at, last_reply_at, completion| {
        let mut session = waku_protocol::model::AgentSession::new(
            Uuid::new_v4(),
            waku_protocol::model::ProviderKind::Codex,
        );
        session.id = id;
        session.created_at = created_at;
        session.last_reply_at = last_reply_at;
        if let Some(completion) = completion {
            session.begin_turn("fixture");
            let turn = session.turns.last_mut().unwrap();
            turn.status = waku_protocol::model::TurnStatus::Completed;
            turn.completed_at = Some(completion);
        }
        session
    };
    let sessions = vec![
        session_for(created_later.session_id, 900, Some(100), Some(100)),
        session_for(completed_later.session_id, 100, Some(900), Some(900)),
        session_for(tie_first.session_id, 1, Some(500), Some(500)),
        session_for(tie_second.session_id, 2, Some(500), Some(500)),
        session_for(legacy_reply.session_id, 50, Some(800), None),
        session_for(no_completion.session_id, 70, None, None),
    ];
    let sessions_by_id = sessions
        .iter()
        .map(|session| (session.id, session))
        .collect::<HashMap<_, _>>();
    // Completed turns outrank creation and last_reply_at; legacy sessions
    // use last_reply_at, then the old summon/session-creation fallback.
    let mut employees = vec![
        &created_later,
        &no_completion,
        &working,
        &tie_second,
        &legacy_reply,
        &queued,
        &tie_first,
        &completed_later,
    ];
    sort_boss_employees(&mut employees, &sessions_by_id);
    assert_eq!(
        employees
            .iter()
            .map(|employee| employee.session_id)
            .collect::<Vec<_>>(),
        vec![
            queued.session_id,
            working.session_id,
            completed_later.session_id,
            legacy_reply.session_id,
            tie_first.session_id,
            tie_second.session_id,
            created_later.session_id,
            no_completion.session_id,
        ]
    );
}

#[test]
fn idle_employees_without_completion_keep_legacy_creation_fallback() {
    let mut legacy = boss_employee(None);
    legacy.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 400);
    let mut stamped = boss_employee(Some(200));
    stamped.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 400);
    let mut unknown = boss_employee(None);
    unknown.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 400);
    let mut session = waku_protocol::model::AgentSession::new(
        Uuid::new_v4(),
        waku_protocol::model::ProviderKind::Codex,
    );
    session.id = legacy.session_id;
    session.created_at = 300;
    let sessions = HashMap::from([(session.id, &session)]);
    let mut employees = vec![&unknown, &stamped, &legacy];

    sort_boss_employees(&mut employees, &sessions);
    assert_eq!(
        employees
            .iter()
            .map(|employee| employee.session_id)
            .collect::<Vec<_>>(),
        vec![legacy.session_id, stamped.session_id, unknown.session_id]
    );
}

#[test]
fn resumed_employees_rejoin_active_order_then_return_to_completion_order() {
    fn sorted_ids(
        finished: &waku_protocol::boss::BossEmployee,
        peer: &waku_protocol::boss::BossEmployee,
        session: &waku_protocol::model::AgentSession,
        peer_session: &waku_protocol::model::AgentSession,
    ) -> Vec<Uuid> {
        let sessions = HashMap::from([(session.id, session), (peer_session.id, peer_session)]);
        let mut employees = vec![finished, peer];
        sort_boss_employees(&mut employees, &sessions);
        employees
            .iter()
            .map(|employee| employee.session_id)
            .collect()
    }

    let mut finished = boss_employee(Some(100));
    finished.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 200);
    let mut peer = boss_employee(Some(200));
    peer.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 300);
    let mut session = waku_protocol::model::AgentSession::new(
        Uuid::new_v4(),
        waku_protocol::model::ProviderKind::Codex,
    );
    session.id = finished.session_id;
    session.begin_turn("first turn");
    session.turns.last_mut().unwrap().status = waku_protocol::model::TurnStatus::Completed;
    session.turns.last_mut().unwrap().completed_at = Some(900);
    let mut peer_session = waku_protocol::model::AgentSession::new(
        Uuid::new_v4(),
        waku_protocol::model::ProviderKind::Codex,
    );
    peer_session.id = peer.session_id;
    peer_session.begin_turn("peer turn");
    peer_session.turns.last_mut().unwrap().status = waku_protocol::model::TurnStatus::Completed;
    peer_session.turns.last_mut().unwrap().completed_at = Some(300);

    assert_eq!(
        sorted_ids(&finished, &peer, &session, &peer_session),
        vec![finished.session_id, peer.session_id]
    );

    // Resume makes the employee active; finishing a newer turn moves it
    // back to the idle head using the new turn's completion timestamp.
    finished.state = waku_protocol::boss::EmployeeLifecycle::Working.into();
    assert_eq!(
        sorted_ids(&finished, &peer, &session, &peer_session),
        vec![finished.session_id, peer.session_id]
    );
    finished.set_lifecycle(waku_protocol::boss::EmployeeLifecycle::Expired, 1_000);
    session.begin_turn("resumed turn");
    session.turns.last_mut().unwrap().completed_at = Some(1_100);
    assert_eq!(
        sorted_ids(&finished, &peer, &session, &peer_session),
        vec![finished.session_id, peer.session_id]
    );
}

#[test]
fn avatar_buckets_round_up_to_eights() {
    assert_eq!(avatar_bucket(1.0), 8);
    assert_eq!(avatar_bucket(16.0), 16);
    assert_eq!(avatar_bucket(18.0), 24);
    assert_eq!(avatar_bucket(54.0), 56);
}

#[test]
fn gaze_eyes_sit_at_rest_outside_the_look_window() {
    // Phase 0 is the rest pose — the frame a reduce-motion render and a
    // non-leasing tick both have to match.
    for phase in [0.0, 0.08, 0.15, 0.95, 0.999, 1.0, 7.05] {
        assert_eq!(gaze_look_offset(phase, 24.0), (0.0, 0.0), "phase {phase}");
    }
}

#[test]
fn gaze_eyes_drift_and_settle_inside_the_look_window() {
    // Mid-glance holds the track's keyframed extremes; the ease between
    // holds stays inside them.
    let left = gaze_look_offset(0.3, 24.0);
    assert!(
        (left.0 - -3.6 * 0.24).abs() < 0.001,
        "phase 0.3 holds the left glance, got {left:?}"
    );
    let right = gaze_look_offset(0.5, 24.0);
    assert!(
        (right.0 - 3.4 * 0.24).abs() < 0.001,
        "phase 0.5 holds the right glance, got {right:?}"
    );
    for step in 0..100 {
        let phase = step as f32 / 100.0;
        let (dx, dy) = gaze_look_offset(phase, 24.0);
        assert!(
            dx.abs() <= 3.6 * 0.24 + f32::EPSILON && dy.abs() <= 1.7 * 0.24 + f32::EPSILON,
            "phase {phase} stays inside the glances, got ({dx}, {dy})"
        );
    }
}

#[test]
fn gaze_blink_closes_only_inside_its_window() {
    // Phase 0 is the open pose — the frame a reduce-motion render has to
    // match.
    assert!(!gaze_blink_closed(0.0));
    assert!(!gaze_blink_closed(0.939));
    assert!(gaze_blink_closed(0.94));
    assert!(gaze_blink_closed(0.955));
    assert!(gaze_blink_closed(0.97));
    assert!(!gaze_blink_closed(0.971));
    assert!(!gaze_blink_closed(4.3));
}

#[test]
fn gaze_eye_shift_stays_in_phase_and_is_deterministic() {
    for seed in ["boss", "zadie", "", "existing"] {
        let shift = gaze_eye_shift(seed);
        assert!((0.0..1.0).contains(&shift.0), "{seed} look at {}", shift.0);
        assert!((0.0..1.0).contains(&shift.1), "{seed} blink at {}", shift.1);
        assert_eq!(shift, gaze_eye_shift(seed));
    }
}

#[test]
fn only_gaze_avatars_animate_and_never_under_reduce_motion() {
    for style in [
        AvatarStyle::DiceBear,
        AvatarStyle::LineFace,
        AvatarStyle::AgentAvatars,
        AvatarStyle::Avvvatars,
        AvatarStyle::Mascots,
    ] {
        assert!(
            !gaze_animates(style, false),
            "{style:?} keeps its static raster"
        );
    }
    assert!(gaze_animates(AvatarStyle::Gaze, false));
    assert!(!gaze_animates(AvatarStyle::Gaze, true));
}

#[test]
fn avatar_style_setting_targets_the_global_boss_preference() {
    assert!(matches!(
        global_avatar_style_operation(AvatarStyle::LineFace),
        BossOperation::SetAvatarStyle {
            session_id: None,
            avatar_style: AvatarStyle::LineFace,
        }
    ));
}

#[test]
fn failed_avatar_retries_are_bounded_and_stay_deduplicated() {
    let ui = BossUi::default();
    let key = (("failed".to_string(), AvatarStyle::LineFace), 24);
    ui.avatar_requested.borrow_mut().insert(key.clone());
    for attempt in 1..=AVATAR_MAX_ATTEMPTS {
        ui.retry_avatar(key.0.clone(), key.1, attempt);
        assert!(!ui.avatar_requested.borrow_mut().insert(key.clone()));
        let queued = ui.avatar_queue.borrow_mut().pop_front();
        if attempt < AVATAR_MAX_ATTEMPTS {
            assert_eq!(queued, Some((key.0.0.clone(), key.0.1, key.1, attempt + 1)));
        } else {
            assert!(queued.is_none(), "permanent failures must stop retrying");
        }
    }
    assert!(ui.avatar_queue.borrow().is_empty());
}

#[gpui::test]
fn evicted_avatars_requeue_instead_of_keeping_their_fallback(cx: &mut gpui::TestAppContext) {
    let renderer = cx.update(|cx| cx.svg_renderer());
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#ffffff"/></svg>"##;
    let image = renderer.render_single_frame(svg.as_bytes(), 1.0).unwrap();
    let mut ui = BossUi::default();
    // More identities than the raster budget exercises the eviction
    // path without relying on which HashMap entry gets evicted.
    for id in 0..(AVATAR_CACHE_LIMIT + 64) {
        let seed = (id.to_string(), AvatarStyle::DiceBear);
        ui.avatar_requested.borrow_mut().insert((seed.clone(), 24));
        let _ = ui.cache_avatar(
            seed,
            24,
            AvatarFaces {
                still: image.clone(),
                gaze: None,
            },
        );
    }
    assert_eq!(
        ui.avatars.values().map(HashMap::len).sum::<usize>(),
        AVATAR_CACHE_LIMIT
    );
    assert!((0..(AVATAR_CACHE_LIMIT + 64)).any(|id| {
        !ui.avatars
            .contains_key(&(id.to_string(), AvatarStyle::DiceBear))
    }));
    // Cached keys keep their dedup mark — a hit never reaches it — while
    // evicted keys lose theirs so the next request requeues the render.
    for id in 0..(AVATAR_CACHE_LIMIT + 64) {
        let seed = (id.to_string(), AvatarStyle::DiceBear);
        if let Some(cached) = ui.avatars.get(&seed).and_then(|buckets| buckets.get(&24)) {
            assert!(Arc::ptr_eq(&cached.still, &image));
            assert!(!ui.avatar_requested.borrow_mut().insert((seed, 24)));
        } else {
            assert!(ui.avatar_requested.borrow_mut().insert((seed, 24)));
        }
    }
    assert!(
        ui.avatar_requested
            .borrow_mut()
            .insert((("new-seed".into(), AvatarStyle::DiceBear), 24))
    );
    assert!(
        ui.avatar_requested
            .borrow_mut()
            .insert((("0".into(), AvatarStyle::DiceBear), 56))
    );
}

/// The scale handed to the SVG rasterizer must land each bucket's
/// raster on twice its logical size — GPUI multiplies by its smooth-SVG
/// factor of 2, so drift here reintroduces the avatar aliasing the
/// buckets exist to prevent.
#[gpui::test]
fn avatar_rasters_render_at_twice_their_bucket(cx: &mut gpui::TestAppContext) {
    let renderer = cx.update(|cx| cx.svg_renderer());
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="256" height="256"><rect width="100" height="100" fill="#ffffff"/></svg>"##;
    for bucket in [16u32, 24, 56] {
        let image = renderer
            .render_single_frame(svg.as_bytes(), avatar_scale(bucket))
            .unwrap();
        let frame = image.size(0);
        assert_eq!(frame.width.0, bucket as i32 * 2);
        assert_eq!(frame.height.0, bucket as i32 * 2);
    }
}

fn ticket(
    sequence: u64,
    blocked_by: Vec<waku_protocol::boss::AdmissionBlocker>,
) -> waku_protocol::boss::SummonTicket {
    waku_protocol::boss::SummonTicket {
        require_verification: false,
        checks: Vec::new(),
        sequence,
        generation: 1,
        provider: ProviderKind::Codex,
        model: "swe-2".into(),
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
        pending_prompts: Vec::new(),
        transferred_prompt_ids: Vec::new(),
        group_id: None,
        priority: None,
        outcome_id: None,
        reservation: None,
        pending_resources: None,
        pending_reservation: None,
        blocked_by,
        dispatch_event: None,
        interruptions: Vec::new(),
        resume_count: 0,
        last_resumed_cause: None,
    }
}

fn employee(
    id: u128,
    lifecycle: waku_protocol::boss::EmployeeLifecycle,
    ticket: Option<waku_protocol::boss::SummonTicket>,
) -> waku_protocol::boss::BossEmployee {
    let session_id = Uuid::from_u128(id);
    waku_protocol::boss::BossEmployee {
        number: None,
        controller_id: None,
        purpose: None,
        assignment_kind: Default::default(),
        plan_binding: None,
        plan_readiness: None,
        plan_blockers: Vec::new(),
        session_id,
        supervisor_id: Uuid::from_u128(u128::MAX),
        identity: BossIdentity {
            id: session_id,
            name: format!("Employee {id}"),
            avatar_seed: String::new(),
            avatar_style: Default::default(),
        },
        job_title: "Tester".into(),
        persona_id: Uuid::from_u128(u128::MAX - 1),
        work_goal: waku_protocol::boss::EmployeeGoal::Errand,
        created_at: None,
        icon: None,
        permissions: PersonaPermissions::default(),
        boss_authority: false,
        pinned_files: Vec::new(),
        workspace_transition: false,
        expired_at: None,
        needs_attention: false,
        attention_viewed_at: None,
        blocker: None,
        blocker_event_id: None,
        cancelled: false,
        expiry: None,
        state: lifecycle.into(),
        ticket,
        queued_at: (lifecycle == waku_protocol::boss::EmployeeLifecycle::Queued).then_some(1),
        request_id: None,
        request_fingerprint: None,
        plan_id: None,
        item_id: None,
        assignment: None,
    }
}

fn outcome(id: u128) -> waku_protocol::boss::BossOutcome {
    waku_protocol::boss::BossOutcome {
        id: Uuid::from_u128(id),
        outcome: "Ship the feature".into(),
        success_criteria: "checks pass".into(),
        state: waku_protocol::boss::OutcomeState::Open,
        finishing_assignment: None,
        handoffs: Vec::new(),
        completion_conflict: None,
        evidence: None,
        plan_id: None,
        waiting: None,
        snoozed_until: None,
        last_activity_at: 0,
        unattended_since: None,
        last_reminder: None,
        created_at: 0,
        completed_at: None,
        history: Vec::new(),
        assignments: Vec::new(),
    }
}

fn settled_row(
    session: u128,
    verdict: waku_protocol::boss::AssignmentVerdict,
    blocked: bool,
) -> waku_protocol::boss::OutcomeAssignment {
    waku_protocol::boss::OutcomeAssignment {
        session: Uuid::from_u128(session),
        generation: 1,
        identity: None,
        job_title: None,
        finishes_outcome: None,
        after_success: None,
        prerequisites: Vec::new(),
        assigned_at: None,
        settled: Some(waku_protocol::boss::AssignmentSettle {
            verdict,
            cause: None,
            blocked,
            at: Some(10),
        }),
    }
}

/// Tasks attention survives retirement: a settled failure or blocker
/// the roster no longer covers still flags the outcome, while a
/// rostered member's own verdict answers for it — a retried attempt
/// reopens its row rather than leaving stale attention behind.
#[test]
fn outcome_attention_outlives_the_roster_record() {
    use waku_protocol::boss::{AssignmentVerdict, EmployeeLifecycle};

    // A failed attempt with no roster record left still needs attention.
    let mut task = outcome(1);
    task.assignments
        .push(settled_row(9, AssignmentVerdict::Failed, false));
    assert_eq!(
        boss_outcome_attention(&task, &[], &[]),
        (true, Some(10)),
        "the settle stamp is the evidence's own time"
    );

    // A flagged blocker reads as failed evidence the same way.
    task.assignments[0].settled.as_mut().unwrap().verdict = AssignmentVerdict::Finished;
    task.assignments[0].settled.as_mut().unwrap().blocked = true;
    assert!(boss_outcome_attention(&task, &[], &[]).0);

    // Clean finishes and deliberate cancels leave nothing owed.
    task.assignments[0].settled.as_mut().unwrap().blocked = false;
    assert!(!boss_outcome_attention(&task, &[], &[]).0);
    task.assignments[0].settled.as_mut().unwrap().verdict = AssignmentVerdict::Cancelled;
    assert!(!boss_outcome_attention(&task, &[], &[]).0);
    task.assignments[0].settled.as_mut().unwrap().verdict = AssignmentVerdict::Superseded;
    assert!(!boss_outcome_attention(&task, &[], &[]).0);

    // A rostered member's clean record answers for its own settled
    // failure — the durable row defers to it.
    let mut member = BossOutcomeMember {
        employee: employee(9, EmployeeLifecycle::Expired, None),
        queue_rank: None,
    };
    member.employee.assignment = Some(waku_protocol::boss::Assignment {
        outcome_id: task.id,
        after_success: String::new(),
        finishes_outcome: false,
        prerequisites: Vec::new(),
    });
    task.assignments[0].settled.as_mut().unwrap().verdict = AssignmentVerdict::Failed;
    assert!(!boss_outcome_attention(&task, &[member.clone()], &[]).0);

    // The same member's unresolved record flags the outcome itself.
    let mut failed_member = member;
    failed_member.employee.expiry = Some(waku_protocol::boss::EmployeeExpiry {
        completion_report_id: None,
            failure_reason: None,
        cause: waku_protocol::boss::ExpiryCause::Failed,
        resumable: true,
        parked_prompts: 0,
        pending_question: None,
    });
    assert_eq!(
        boss_outcome_attention(&task, &[failed_member], &[]),
        (true, None),
        "a member with no expiry stamp is undated evidence"
    );

    // An open completion conflict flags the outcome on its own.
    let mut conflicted = outcome(2);
    conflicted.completion_conflict = Some(waku_protocol::boss::CompletionConflict {
        assignment: Uuid::from_u128(9),
        attempt: 1,
        reason: "handoff still pending".into(),
        at: 10,
    });
    assert!(boss_outcome_attention(&conflicted, &[], &[]).0);
}

/// A paused chain's unhandled exception counts toward its outcome's
/// attention with the exception's own stamp — the same stalled work
/// the reminder scan surfaces. A handled exception, an owner's hold
/// without one, and live or terminal chains leave the outcome to its
/// own evidence.
#[test]
fn outcome_attention_counts_paused_chain_exceptions() {
    let task = outcome(1);
    let mut chain = test_chain(ChainStatus::Paused);
    chain.request.outcome_id = task.id;
    chain.attention = Some(waku_protocol::chains::ChainAttention {
        id: Uuid::new_v4(),
        reason: "gate failed".into(),
        raised_at: Some(42),
        handled_at: None,
    });
    assert_eq!(
        boss_outcome_attention(&task, &[], std::slice::from_ref(&chain)),
        (true, Some(42))
    );

    // A handled exception reads like the wait the pause itself is;
    // an owner hold carries no exception at all.
    chain.attention.as_mut().unwrap().handled_at = Some(50);
    assert_eq!(
        boss_outcome_attention(&task, &[], std::slice::from_ref(&chain)),
        (false, None)
    );
    chain.attention = None;
    assert_eq!(
        boss_outcome_attention(&task, &[], std::slice::from_ref(&chain)),
        (false, None)
    );

    // Live and terminal chains own or close their work — a stall
    // reads only while the chain is paused.
    for status in [ChainStatus::Working, ChainStatus::Completed] {
        let mut live = chain.clone();
        live.status = status;
        live.attention = Some(waku_protocol::chains::ChainAttention {
            id: Uuid::new_v4(),
            reason: "gate failed".into(),
            raised_at: Some(42),
            handled_at: None,
        });
        assert_eq!(boss_outcome_attention(&task, &[], &[live]), (false, None));
    }

    // A chain bound to another outcome never lands here.
    let mut other = chain.clone();
    other.status = ChainStatus::Paused;
    other.request.outcome_id = Uuid::new_v4();
    other.attention = Some(waku_protocol::chains::ChainAttention {
        id: Uuid::new_v4(),
        reason: "gate failed".into(),
        raised_at: Some(42),
        handled_at: None,
    });
    assert_eq!(boss_outcome_attention(&task, &[], &[other]), (false, None));
}

#[test]
fn archived_employee_session_reads_durable_state() {
    // A retired employee: off the live roster, but the `boss_managed`
    // stamp and the archive flag are the session record's own.
    let mut retired = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    retired.boss_managed = true;
    retired.archived_at = Some(1);
    assert!(archived_employee_session(
        &retired,
        &HashSet::new(),
        false,
        true
    ));

    // A rostered employee summoned before the stamp existed still
    // qualifies through `managed`.
    let mut rostered = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    rostered.archived_at = Some(1);
    let managed = HashSet::from([rostered.id]);
    assert!(archived_employee_session(&rostered, &managed, false, true));

    // Live employees that were never archived, plain tasks, and the
    // boss's own surfaces do not.
    rostered.archived_at = None;
    assert!(!archived_employee_session(&rostered, &managed, false, true));
    let mut task = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    task.archived_at = Some(1);
    assert!(!archived_employee_session(
        &task,
        &HashSet::new(),
        false,
        true
    ));
    assert!(!archived_employee_session(
        &retired,
        &HashSet::new(),
        true,
        true
    ));
    let mut planning = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    planning.boss_managed = true;
    planning.archived_at = Some(1);
    planning.planning = Some(crate::model::SessionPlanning {
        plan_file: "plans/auth.md".into(),
        idea: "Auth".into(),
        label: waku_client::WireTranslation::new("boss.planning_label", []),
        finalized_at: None,
    });
    assert!(!archived_employee_session(
        &planning,
        &HashSet::new(),
        false,
        true
    ));

    // With the experiment off the whole classification is inert.
    assert!(!archived_employee_session(
        &retired,
        &HashSet::new(),
        false,
        false
    ));
}

#[test]
fn counsel_in_the_boss_project_uses_its_own_transcript() {
    let mut state = boss_state_for_queue_test();
    let boss = Uuid::new_v4();
    let counsel = Uuid::new_v4();
    state.session_id = Some(boss);
    state.counsel.session_id = Some(counsel);
    let project = Some(state.identity.id);

    assert!(is_boss_chat_surface(&state, boss, project));
    assert!(is_boss_chat_surface(&state, Uuid::new_v4(), project));
    assert!(!is_boss_chat_surface(&state, counsel, project));
}

#[test]
fn owning_state_covers_the_chat_and_its_planning_sessions() {
    let mut state = boss_state_for_queue_test();
    let chat = Uuid::new_v4();
    let planning = Uuid::new_v4();
    state.session_id = Some(chat);
    state.planning = vec![waku_protocol::boss::BossPlan {
        approved_revisions: Vec::new(),
        id: Uuid::new_v4(),
        session_id: planning,
        plan_file: "plans/auth.md".into(),
        idea: "Auth".into(),
        finalized_at: None,
        items: Vec::new(),
        outcome: None,
        history: Vec::new(),
    }];
    let states = HashMap::from([(DaemonKey::Local, state)]);

    assert_eq!(
        boss_state_owning_session(&states, chat).and_then(|state| state.session_id),
        Some(chat)
    );
    assert_eq!(
        boss_state_owning_session(&states, planning).and_then(|state| state.session_id),
        Some(chat)
    );
    assert!(boss_state_owning_session(&states, Uuid::new_v4()).is_none());
}

#[test]
fn finalizing_the_viewed_plan_returns_to_its_boss_only_once() {
    let mut previous = boss_state_for_queue_test();
    let planning = Uuid::new_v4();
    previous.planning = vec![waku_protocol::boss::BossPlan {
        approved_revisions: Vec::new(),
        id: Uuid::new_v4(),
        session_id: planning,
        plan_file: "plans/auth.md".into(),
        idea: "Auth".into(),
        finalized_at: None,
        items: Vec::new(),
        outcome: None,
        history: Vec::new(),
    }];
    let mut current = previous.clone();
    assert!(!viewed_plan_just_finalized(
        Some(&previous),
        &current,
        Some(planning)
    ));
    current.planning[0].finalized_at = Some(100);
    assert!(viewed_plan_just_finalized(
        Some(&previous),
        &current,
        Some(planning)
    ));
    // Loading historical approval, refreshing it, or finalizing a plan
    // outside the viewed chat must not steal navigation.
    assert!(!viewed_plan_just_finalized(None, &current, Some(planning)));
    assert!(!viewed_plan_just_finalized(
        Some(&current),
        &current,
        Some(planning)
    ));
    assert!(!viewed_plan_just_finalized(
        Some(&previous),
        &current,
        Some(Uuid::new_v4())
    ));
    assert!(!viewed_plan_just_finalized(Some(&previous), &current, None));
    current.identity.id = Uuid::new_v4();
    assert!(!viewed_plan_just_finalized(
        Some(&previous),
        &current,
        Some(planning)
    ));
}

#[test]
fn queue_ranks_follow_ticket_sequence() {
    let mut state = boss_state_for_queue_test();
    let head = employee(
        1,
        waku_protocol::boss::EmployeeLifecycle::Queued,
        Some(ticket(7, Vec::new())),
    );
    let tail = employee(
        2,
        waku_protocol::boss::EmployeeLifecycle::Queued,
        Some(ticket(3, Vec::new())),
    );
    let working = employee(3, waku_protocol::boss::EmployeeLifecycle::Working, None);
    state.employees = vec![head.clone(), tail.clone(), working.clone()];

    let ranks = boss_queue_ranks(&state);
    // The lower sequence admitted first — insertion order does not
    // matter, and working employees earn no rank.
    assert_eq!(ranks.get(&tail.session_id), Some(&1));
    assert_eq!(ranks.get(&head.session_id), Some(&2));
    assert!(!ranks.contains_key(&working.session_id));
}

#[test]
fn queue_detail_reports_the_blocker_or_a_neutral_reason() {
    use waku_protocol::boss::{AdmissionBlocker, EmployeeLifecycle};
    let working = employee(1, EmployeeLifecycle::Working, None);
    assert_eq!(boss_queue_detail(&working, None), None);
    let expired = employee(2, EmployeeLifecycle::Expired, None);
    assert_eq!(boss_queue_detail(&expired, None), None);

    let limited = employee(
        3,
        EmployeeLifecycle::Queued,
        Some(ticket(
            1,
            vec![AdmissionBlocker::ModelLimit { used: 6, limit: 6 }],
        )),
    );
    assert_eq!(
        boss_queue_detail(&limited, Some(1)),
        Some(tr!(
            "boss.goals_queue_model",
            model = "swe-2",
            used = 6u32,
            limit = 6u32
        ))
    );

    let waiting = employee(4, EmployeeLifecycle::Queued, Some(ticket(1, Vec::new())));
    assert_eq!(
        boss_queue_detail(&waiting, Some(1)),
        Some(tr!("boss.goals_queue_admission"))
    );
    assert_eq!(
        boss_queue_detail(&waiting, Some(2)),
        Some(tr!("boss.goals_queue_earlier"))
    );

    let resources = employee(
        5,
        EmployeeLifecycle::Queued,
        Some(ticket(
            1,
            vec![AdmissionBlocker::HostResources {
                detail: "waiting for a build slot".into(),
            }],
        )),
    );
    assert_eq!(
        boss_queue_detail(&resources, Some(1)),
        Some("waiting for a build slot".to_owned())
    );
}

#[test]
fn queue_position_counts_within_the_ticket_queue_root() {
    use waku_protocol::boss::EmployeeLifecycle;
    let mut state = boss_state_for_queue_test();
    // `employee()` puts every ticket under the same supervisor root.
    let head = employee(1, EmployeeLifecycle::Queued, Some(ticket(3, Vec::new())));
    let tail = employee(2, EmployeeLifecycle::Queued, Some(ticket(7, Vec::new())));
    // A queued ticket under another root is not a queue-mate.
    let mut foreign = employee(9, EmployeeLifecycle::Queued, Some(ticket(1, Vec::new())));
    foreign.supervisor_id = Uuid::from_u128(42);
    // A chain resolves to its top supervisor's root, matching the
    // daemon's `queue_root` walk.
    let mut subordinate = employee(4, EmployeeLifecycle::Queued, Some(ticket(5, Vec::new())));
    subordinate.supervisor_id = head.session_id;
    state.employees = vec![
        head.clone(),
        tail.clone(),
        foreign.clone(),
        subordinate.clone(),
    ];

    assert_eq!(boss_queue_position(&state, head.session_id), Some((1, 3)));
    assert_eq!(
        boss_queue_position(&state, subordinate.session_id),
        Some((2, 3))
    );
    assert_eq!(boss_queue_position(&state, tail.session_id), Some((3, 3)));
    // The foreign-root ticket is alone in its group.
    assert_eq!(
        boss_queue_position(&state, foreign.session_id),
        Some((1, 1))
    );
    // A dispatched ticket reports no position.
    let mut working = employee(6, EmployeeLifecycle::Working, None);
    working.supervisor_id = head.supervisor_id;
    state.employees.push(working.clone());
    assert_eq!(boss_queue_position(&state, working.session_id), None);
    // The settled ticket no longer counts as a queue-mate either.
    assert_eq!(boss_queue_position(&state, tail.session_id), Some((3, 3)));
}

#[test]
fn queued_card_copy_tracks_the_ticket_state() {
    use waku_protocol::boss::{AdmissionBlocker, EmployeeLifecycle};

    // Waiting on a model slot names the wait; position calibrates when
    // the ticket is not at the head, else the slot count explains it.
    let limited = employee(
        1,
        EmployeeLifecycle::Queued,
        Some(ticket(
            1,
            vec![AdmissionBlocker::ModelLimit { used: 6, limit: 6 }],
        )),
    );
    let (phase, headline, secondary) = queued_card_copy(&limited, Some((1, 1)), false);
    assert_eq!(phase, QueuedCardPhase::Waiting);
    assert_eq!(headline, tr!("boss.queue_card_waiting_slot"));
    assert_eq!(
        secondary,
        Some(tr!(
            "boss.queue_card_slots_in_use",
            used = 6u32,
            limit = 6u32
        ))
    );
    let (_, _, secondary) = queued_card_copy(&limited, Some((2, 4)), false);
    assert_eq!(
        secondary,
        Some(tr!(
            "boss.queue_card_position",
            position = 2usize,
            total = 4usize
        ))
    );

    // A resource wait carries the broker's detail string through.
    let resources = employee(
        2,
        EmployeeLifecycle::Queued,
        Some(ticket(
            1,
            vec![AdmissionBlocker::HostResources {
                detail: "waiting for a build slot".into(),
            }],
        )),
    );
    let (phase, headline, secondary) = queued_card_copy(&resources, Some((1, 2)), false);
    assert_eq!(phase, QueuedCardPhase::Waiting);
    assert_eq!(headline, tr!("boss.queue_card_waiting_resources"));
    assert_eq!(secondary.as_deref(), Some("waiting for a build slot"));

    // No blocker yet — the plain Queued headline, and a mid-queue seat
    // still reports its position.
    let plain = employee(3, EmployeeLifecycle::Queued, Some(ticket(1, Vec::new())));
    let (phase, headline, secondary) = queued_card_copy(&plain, None, false);
    assert_eq!(phase, QueuedCardPhase::Waiting);
    assert_eq!(headline, tr!("boss.goals_status_queued"));
    assert_eq!(secondary, None);
    let (_, _, secondary) = queued_card_copy(&plain, Some((2, 3)), false);
    assert_eq!(
        secondary,
        Some(tr!(
            "boss.queue_card_position",
            position = 2usize,
            total = 3usize
        ))
    );

    // A committed startNow — flagged on the ticket or still in flight —
    // reads Starting while admission has not reported a blocker.
    let mut forced = plain.clone();
    forced.ticket.as_mut().unwrap().force_start = true;
    let (phase, headline, secondary) = queued_card_copy(&forced, None, false);
    assert_eq!(phase, QueuedCardPhase::Starting);
    assert_eq!(headline, tr!("boss.goals_status_starting"));
    assert_eq!(secondary, None);
    let (phase, ..) = queued_card_copy(&plain, None, true);
    assert_eq!(phase, QueuedCardPhase::Starting);

    // A committed start the broker still cannot grant declines with the
    // truthful reason — the card re-arms rather than faking dispatch.
    let mut declined = limited.clone();
    declined.ticket.as_mut().unwrap().force_start = true;
    let (phase, headline, secondary) = queued_card_copy(&declined, None, false);
    assert_eq!(phase, QueuedCardPhase::Declined);
    assert_eq!(
        headline,
        tr!(
            "boss.queue_card_still_waiting",
            reason = tr!("boss.queue_card_slots_in_use", used = 6u32, limit = 6u32)
        )
    );
    assert_eq!(secondary, None);
}

#[test]
fn the_queued_cards_button_sends_the_start_now_control() {
    // The card wires to the daemon's force-start control op — the wire
    // token is what the scheduler's single dispatch path recognizes.
    let action = serde_json::to_value(waku_protocol::boss::EmployeeControl::StartNow).unwrap();
    assert_eq!(action, serde_json::json!({ "type": "startNow" }));
}

#[test]
fn boss_chat_retry_matches_two_failed_drafts_in_reverse_order() {
    let session = Uuid::new_v4();
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let mut draft = ComposerSubmission::plain("Review @guide.txt".into());
    draft.attachments.push(crate::model::MessageAttachment {
        path: "/first/guide.txt".into(),
        mention: "@guide.txt".into(),
        name: "guide.txt".into(),
        is_dir: false,
        is_image: false,
        blob_reference: None,
        pasted_text_preview: None,
        session_id: None,
    });
    let mut retries = vec![(first, ChatRetryPayload::new(session, &draft))];
    draft.attachments[0].path = "/second/guide.txt".into();
    retries.push((second, ChatRetryPayload::new(session, &draft)));

    draft.attachments[0].path = "/edited/guide.txt".into();
    assert_eq!(
        ChatRetryPayload::new(session, &draft).take_retry_id(&mut retries),
        None
    );
    draft.attachments[0].path = "/second/guide.txt".into();
    assert_eq!(
        ChatRetryPayload::new(session, &draft).take_retry_id(&mut retries),
        Some(second)
    );
    draft.attachments[0].path = "/first/guide.txt".into();
    assert_eq!(
        ChatRetryPayload::new(session, &draft).take_retry_id(&mut retries),
        Some(first)
    );
}

fn boss_chat_session(project: Uuid, id: Uuid, archived: bool) -> AgentSession {
    let mut session = AgentSession::new(project, ProviderKind::Codex);
    session.id = id;
    session.boss_managed = true;
    session.archived_at = archived.then_some(1);
    session
}

fn resolve_composer_without_rotation_pushes(context: BossCommandContext) -> BossComposerSend {
    let identity = boss_state_for_queue_test().identity;
    let old = Uuid::new_v4();
    let next = Uuid::new_v4();
    // Both app caches still describe the pre-rotation chat. The old
    // resolver cannot discover the replacement from this snapshot.
    let cached = vec![boss_chat_session(identity.id, old, false)];
    assert_eq!(
        live_boss_chat_session(&cached, &HashSet::from([identity.id]), &HashMap::new(), old),
        old
    );
    let mut active = boss_chat_session(identity.id, next, false);
    active.reasoning_effort = Some("high".into());
    active.pending_provider_context = Some("rotation handoff".into());
    let mut project = Project::from_path(std::env::temp_dir());
    project.id = identity.id;
    let mut submission = ComposerSubmission::plain("keep this draft".into());
    submission.display_content = Some("visible draft".into());
    submission.human_content = Some("user draft".into());
    let mut send = BossComposerSend {
        command: BossCommand {
            session_id: old,
            identity,
            context,
        },
        submission,
    };
    let mut requests = 0;
    let (resolved, _) = send
        .command
        .resolve(
            BossOperation::Open {
                provider: ProviderKind::Codex,
                model: None,
                mode: Default::default(),
            },
            |command| {
                requests += 1;
                match command {
                    waku_client::Command::Boss {
                        operation: BossOperation::Open { .. },
                    } => {
                        assert_eq!(requests, 1);
                        Ok(waku_client::ResponsePayload::Boss {
                            result: BossResult::Session {
                                session: Box::new(active.list_projection()),
                                project: Box::new(project.clone()),
                            },
                        })
                    }
                    waku_client::Command::HydrateSession { session_id } => {
                        assert_eq!(requests, 2);
                        assert_eq!(session_id, next);
                        Ok(waku_client::ResponsePayload::Session {
                            session: Some(active.clone()),
                        })
                    }
                    _ => panic!("resolve before sending any runtime-scoped command"),
                }
            },
        )
        .unwrap();
    assert_eq!(requests, 2);
    assert_eq!(send.command.session_id, next);
    assert_eq!(resolved.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(
        resolved.pending_provider_context.as_deref(),
        Some("rotation handoff")
    );
    assert_eq!(send.submission.prompt, "keep this draft");
    assert_eq!(
        send.submission.display_content.as_deref(),
        Some("visible draft")
    );
    assert_eq!(send.submission.human_content.as_deref(), Some("user draft"));
    send
}

#[test]
fn employee_composer_rotation_without_pushes_resolves_active_chat_and_keeps_context() {
    let employee = Uuid::new_v4();
    let send = resolve_composer_without_rotation_pushes(BossCommandContext::Employee(employee));
    assert!(matches!(send.command.context, BossCommandContext::Employee(id) if id == employee));
}

#[test]
fn deliverable_composer_rotation_without_pushes_resolves_active_chat_and_keeps_context() {
    let path = PathBuf::from("/boss/reports/summary.md");
    let send = resolve_composer_without_rotation_pushes(BossCommandContext::Deliverable {
        path: path.clone(),
        name: "Summary".into(),
        directory: false,
    });
    assert!(
        matches!(send.command.context, BossCommandContext::Deliverable {
        path: actual, name, directory: false,
    } if actual == path && name == "Summary")
    );
}

#[test]
fn composer_rotation_lookup_failure_keeps_draft_and_armed_context() {
    let employee = Uuid::new_v4();
    let old = Uuid::new_v4();
    let mut send = BossComposerSend {
        command: BossCommand {
            session_id: old,
            identity: boss_state_for_queue_test().identity,
            context: BossCommandContext::Employee(employee),
        },
        submission: ComposerSubmission::plain("keep this draft".into()),
    };
    assert!(
        send.command
            .resolve(
                BossOperation::Open {
                    provider: ProviderKind::Codex,
                    model: None,
                    mode: Default::default()
                },
                |_| anyhow::bail!("offline"),
            )
            .is_err()
    );
    assert_eq!(send.command.session_id, old);
    assert_eq!(send.submission.prompt, "keep this draft");
    assert!(matches!(send.command.context, BossCommandContext::Employee(id) if id == employee));
}

#[test]
fn composer_rotation_rejects_a_chat_archived_during_lookup() {
    let identity = boss_state_for_queue_test().identity;
    let old = Uuid::new_v4();
    let next = boss_chat_session(identity.id, Uuid::new_v4(), false);
    let mut project = Project::from_path(std::env::temp_dir());
    project.id = identity.id;
    let mut command = BossCommand {
        session_id: old,
        identity,
        context: BossCommandContext::Employee(Uuid::new_v4()),
    };
    let result = command.resolve(
        BossOperation::Open {
            provider: ProviderKind::Codex,
            model: None,
            mode: Default::default(),
        },
        |request| match request {
            waku_client::Command::Boss { .. } => Ok(waku_client::ResponsePayload::Boss {
                result: BossResult::Session {
                    session: Box::new(next.list_projection()),
                    project: Box::new(project.clone()),
                },
            }),
            waku_client::Command::HydrateSession { .. } => {
                let mut archived = next.clone();
                archived.archived_at = Some(1);
                Ok(waku_client::ResponsePayload::Session {
                    session: Some(archived),
                })
            }
            _ => panic!("no runtime redirect"),
        },
    );
    assert!(result.is_err());
    assert_eq!(command.session_id, old);
}

#[test]
fn employee_chat_submission_after_rotation_targets_the_live_chat() {
    // The employee-page composer armed while the document still named
    // the retired chat: the catalog already carries the swap, so the
    // send resolves to the replacement rather than landing on the
    // archived session the daemon refuses.
    let project = Uuid::new_v4();
    let old = Uuid::new_v4();
    let next = Uuid::new_v4();
    let sessions = vec![
        boss_chat_session(project, old, true),
        boss_chat_session(project, next, false),
    ];
    let identities = HashSet::from([project]);
    assert_eq!(
        live_boss_chat_session(&sessions, &identities, &HashMap::new(), old),
        next
    );
    // The same resolution settles a draft parked on the retired chat —
    // a follow-up queued before the swap.
    assert_eq!(
        live_boss_chat_session(&sessions, &identities, &HashMap::from([(old, next)]), old),
        next
    );
    // With no replacement in the catalog yet the recorded chat stands —
    // the send proceeds on the id it armed with.
    let unswapped = vec![boss_chat_session(project, old, false)];
    assert_eq!(
        live_boss_chat_session(&unswapped, &identities, &HashMap::new(), old),
        old
    );
}

#[test]
fn deliverable_submission_after_rotation_targets_the_live_chat() {
    // The deliverable page armed the command before the refresh landed:
    // the recorded swap resolves the retired chat to its replacement
    // even while the catalog still shows the old row unarchived.
    let project = Uuid::new_v4();
    let old = Uuid::new_v4();
    let next = Uuid::new_v4();
    let sessions = vec![
        boss_chat_session(project, old, false),
        boss_chat_session(project, next, false),
    ];
    let identities = HashSet::from([project]);
    let rotated = HashMap::from([(old, next)]);
    assert_eq!(
        live_boss_chat_session(&sessions, &identities, &rotated, old),
        next
    );
    // Chained rotations follow to the live chat.
    let newer = Uuid::new_v4();
    let rotated = HashMap::from([(old, next), (next, newer)]);
    let chained = vec![
        boss_chat_session(project, old, true),
        boss_chat_session(project, next, true),
        boss_chat_session(project, newer, false),
    ];
    assert_eq!(
        live_boss_chat_session(&chained, &identities, &rotated, old),
        newer
    );
}

#[test]
fn rotation_activation_lands_on_the_live_chat_not_the_archive() {
    // A visit, a Back hop, or a pending activation aimed at the retired
    // chat lands on its successor — the session swap is not a
    // navigation boundary.
    let project = Uuid::new_v4();
    let old = Uuid::new_v4();
    let next = Uuid::new_v4();
    let sessions = vec![
        boss_chat_session(project, old, true),
        boss_chat_session(project, next, false),
    ];
    let identities = HashSet::from([project]);
    assert_eq!(
        boss_chat_activation_target(&sessions, &identities, &HashMap::new(), old),
        next
    );
    // A recorded swap alone cannot redirect — the successor's row must
    // be in the catalog before a landing may aim at it.
    let retired_only = vec![boss_chat_session(project, old, true)];
    assert_eq!(
        boss_chat_activation_target(
            &retired_only,
            &identities,
            &HashMap::from([(old, next)]),
            old
        ),
        old
    );
    // The live chat, unrelated sessions, and non-chat boss surfaces
    // keep their own target.
    assert_eq!(
        boss_chat_activation_target(&sessions, &identities, &HashMap::new(), next),
        next
    );
    let unrelated = Uuid::new_v4();
    assert_eq!(
        boss_chat_activation_target(&sessions, &identities, &HashMap::new(), unrelated),
        unrelated
    );
}

#[test]
fn rotation_poisoned_back_entries_report_dead() {
    // `/clear`'s landing can record the retired chat while its swap is
    // still mid-flight. Once the successor is on screen that entry only
    // resolves back to the same surface — it is dead, and so is an
    // entry whose session left the catalog entirely.
    let project = Uuid::new_v4();
    let old = Uuid::new_v4();
    let next = Uuid::new_v4();
    let sessions = vec![
        boss_chat_session(project, old, true),
        boss_chat_session(project, next, false),
    ];
    let identities = HashSet::from([project]);
    assert!(dead_navigation_task_entry(
        &sessions,
        &identities,
        &HashMap::new(),
        old,
        Some(next)
    ));
    // The same entry is a real hop from anywhere else — Back still
    // lands on the live replacement.
    assert!(!dead_navigation_task_entry(
        &sessions,
        &identities,
        &HashMap::new(),
        old,
        Some(Uuid::new_v4())
    ));
    // A session the catalog dropped wedges the activation lookup
    // outright — the entry must be skipped too.
    assert!(dead_navigation_task_entry(
        &sessions,
        &identities,
        &HashMap::new(),
        Uuid::new_v4(),
        None
    ));
    // The live chat, unrotated ids, and pages keep their entries.
    assert!(!dead_navigation_task_entry(
        &sessions,
        &identities,
        &HashMap::new(),
        next,
        Some(Uuid::new_v4())
    ));
    assert!(!dead_navigation_task_entry(
        &sessions,
        &identities,
        &HashMap::new(),
        next,
        None
    ));
}

#[test]
fn rotation_retargeting_never_touches_employee_sessions_or_live_chats() {
    let project = Uuid::new_v4();
    let employee_project = Uuid::new_v4();
    let chat = Uuid::new_v4();
    let archived_employee = Uuid::new_v4();
    let sibling_employee = Uuid::new_v4();
    let sessions = vec![
        boss_chat_session(project, chat, false),
        boss_chat_session(employee_project, archived_employee, true),
        boss_chat_session(employee_project, sibling_employee, false),
    ];
    let identities = HashSet::from([project]);
    // An archived employee keeps its own id — its project is not a
    // boss workspace, so a live colleague in it is not a replacement.
    assert_eq!(
        live_boss_chat_session(&sessions, &identities, &HashMap::new(), archived_employee),
        archived_employee
    );
    // A live recorded chat answers itself even with a stale rotation
    // map — the session that still takes prompts wins.
    assert_eq!(
        live_boss_chat_session(&sessions, &identities, &HashMap::new(), chat),
        chat
    );
    // Planning sessions are a different boss-owned kind; an archived
    // one never retargets onto the chat.
    let mut planning = boss_chat_session(project, Uuid::new_v4(), true);
    planning.planning = Some(crate::model::SessionPlanning {
        plan_file: "plans/auth.md".into(),
        idea: "Auth".into(),
        label: waku_client::WireTranslation::new("boss.planning_label", []),
        finalized_at: None,
    });
    let sessions = vec![planning, boss_chat_session(project, chat, false)];
    assert_eq!(
        live_boss_chat_session(&sessions, &identities, &HashMap::new(), sessions[0].id),
        sessions[0].id
    );
}

#[test]
fn cataloged_boss_open_activates_the_live_chat() {
    let project = Uuid::new_v4();
    let old = Uuid::new_v4();
    let next = Uuid::new_v4();
    let identities = HashSet::from([project]);
    // A live pointer activates straight from the client's copy.
    let sessions = vec![boss_chat_session(project, old, false)];
    assert_eq!(
        cataloged_boss_open_session(&sessions, &identities, &HashMap::new(), Some(old))
            .map(|session| session.id),
        Some(old)
    );
    // A pointer still naming the retired chat activates its cataloged
    // replacement instead of landing on the archive.
    let sessions = vec![
        boss_chat_session(project, old, true),
        boss_chat_session(project, next, false),
    ];
    assert_eq!(
        cataloged_boss_open_session(&sessions, &identities, &HashMap::new(), Some(old))
            .map(|session| session.id),
        Some(next)
    );
}

#[test]
fn cataloged_boss_open_rejects_a_stale_pointer() {
    let project = Uuid::new_v4();
    let old = Uuid::new_v4();
    let next = Uuid::new_v4();
    let identities = HashSet::from([project]);
    // The retired chat with no cataloged replacement is a stale
    // pointer — activating it would land the click on the archive.
    let sessions = vec![boss_chat_session(project, old, true)];
    assert!(
        cataloged_boss_open_session(&sessions, &identities, &HashMap::new(), Some(old)).is_none()
    );
    // A recorded swap alone cannot make the retired pointer safe: the
    // replacement's row must be in the catalog first.
    assert!(
        cataloged_boss_open_session(
            &sessions,
            &identities,
            &HashMap::from([(old, next)]),
            Some(old),
        )
        .is_none()
    );
    // A pointer naming a session the catalog has not received — and no
    // pointer at all — park the same way.
    assert!(
        cataloged_boss_open_session(&sessions, &identities, &HashMap::new(), Some(next)).is_none()
    );
    assert!(cataloged_boss_open_session(&sessions, &identities, &HashMap::new(), None).is_none());
}

#[test]
fn queued_boss_open_survives_a_rotation_repoint() {
    let project = Uuid::new_v4();
    let old = Uuid::new_v4();
    let next = Uuid::new_v4();
    let other = Uuid::new_v4();
    let identities = HashSet::from([project]);
    let sessions = vec![
        boss_chat_session(project, old, true),
        boss_chat_session(project, next, false),
    ];
    // An unchanged selection re-issues, and so does a selection the
    // repoint moved onto the parked chat's live replacement.
    assert!(queued_boss_open_still_applies(
        &sessions,
        &identities,
        &HashMap::new(),
        Some(old),
        Some(old)
    ));
    assert!(queued_boss_open_still_applies(
        &sessions,
        &identities,
        &HashMap::new(),
        Some(old),
        Some(next)
    ));
    // The recorded swap carries the repoint across a catalog that still
    // shows the predecessor unarchived.
    let staged = vec![
        boss_chat_session(project, old, false),
        boss_chat_session(project, next, false),
    ];
    assert!(queued_boss_open_still_applies(
        &staged,
        &identities,
        &HashMap::from([(old, next)]),
        Some(old),
        Some(next)
    ));
    // A genuinely different destination is a departure — the parked
    // open must not drag the user back.
    assert!(!queued_boss_open_still_applies(
        &sessions,
        &identities,
        &HashMap::new(),
        Some(old),
        Some(other)
    ));
    assert!(!queued_boss_open_still_applies(
        &sessions,
        &identities,
        &HashMap::new(),
        None,
        Some(other)
    ));
    assert!(queued_boss_open_still_applies(
        &sessions,
        &identities,
        &HashMap::new(),
        None,
        None
    ));
}

fn boss_state_for_queue_test() -> BossState {
    BossState {
        chat_prompts: Vec::new(),
        chat_timeline: Default::default(),
        chat_submissions: Vec::new(),
        chat_requests: Vec::new(),
        chat_events: Vec::new(),
        chat_appearances: Vec::new(),
        chat_read_position: None,
        counsel: Default::default(),
        require_verified_employees: true,
        employee_prompt_controls: Default::default(),
        identity: BossIdentity {
            id: Uuid::from_u128(u128::MAX - 2),
            name: "Boss".into(),
            avatar_seed: String::new(),
            avatar_style: Default::default(),
        },
        persona_id: Uuid::from_u128(u128::MAX - 3),
        employee_persona_id: None,
        specialist_persona_ids: Default::default(),
        persona_defaults: Default::default(),
        persona_default_notice: None,
        session_id: None,
        rotation: None,
        personas: Vec::new(),
        employees: Vec::new(),
        retired_employees: Default::default(),
        deliverables: Vec::new(),
        goals_viewed_at: None,
        planning: Vec::new(),
        outcomes: Vec::new(),
        instruction_pins: Vec::new(),
        completion_reports: Vec::new(),
        resource_policy: waku_protocol::boss::BossResourcePolicy::default(),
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

fn history_hit(task: u8, message: u8) -> waku_protocol::model::AgentHistorySearchHit {
    waku_protocol::model::AgentHistorySearchHit {
        task_id: Uuid::from_u128(task as u128),
        kind: waku_protocol::model::HistorySourceKind::Task,
        title: format!("record {task}"),
        project: "project".into(),
        person: None,
        job_title: None,
        employee_expired: None,
        status: waku_protocol::model::SessionStatus::Idle,
        archived: true,
        created_at: 10,
        updated_at: 20,
        message_id: Uuid::from_u128(message as u128),
        role: waku_protocol::model::MessageRole::Assistant,
        recorded_by: None,
        excerpt: "the matched passage".into(),
        excerpt_matched: true,
        excerpt_at: 15,
        matched_terms: vec!["matched".into()],
        title_matched: false,
        matched_messages: 1,
    }
}

#[test]
fn history_lookup_engages_on_text_or_any_filter() {
    // An empty field over default filters keeps the finished roster.
    assert!(!boss_history_search_active("", None));
    assert!(!boss_history_search_active(
        "  ",
        Some(&BossHistorySearch::default())
    ));

    // Field text alone engages the lookup — the query names what the
    // human remembers, not an employee.
    assert!(boss_history_search_active("zed upgrade", None));
    assert!(boss_history_search_active(
        "walter",
        Some(&BossHistorySearch::default())
    ));

    // Each filter alone engages it — a filtered listing needs no
    // query text.
    for search in [
        BossHistorySearch {
            project: Some(Uuid::new_v4()),
            ..Default::default()
        },
        BossHistorySearch {
            kind: Some(waku_protocol::model::HistorySourceKind::Boss),
            ..Default::default()
        },
        BossHistorySearch {
            range: HistoryDateRange::Last30,
            ..Default::default()
        },
    ] {
        assert!(boss_history_search_active("", Some(&search)));
    }
}

#[test]
fn history_rows_pair_hits_with_the_coverage_footer() {
    // An unresolved lookup draws no rows — the body shows its own
    // searching/error/no-match states.
    assert!(boss_history_rows(&BossHistorySearch::default()).is_empty());
    assert!(
        boss_history_rows(&BossHistorySearch {
            searching: true,
            ..Default::default()
        }) == vec![BossItem::HistoryFooter]
    );

    // Hits list in order; the footer follows while anything —
    // coverage, an in-flight page, or an error — stays reportable.
    let resolved = BossHistorySearch {
        hits: vec![history_hit(1, 1), history_hit(2, 2)],
        coverage: Some(waku_protocol::model::AgentHistorySearchCoverage {
            scope: "every project".into(),
            includes_archived: true,
            kinds: Vec::new(),
            sources_scanned: 4,
            sources_matched: 2,
            returned: 2,
            truncated: false,
            next_offset: None,
            excluded_by_access: 0,
            notes: Vec::new(),
        }),
        ..Default::default()
    };
    assert_eq!(
        boss_history_rows(&resolved),
        vec![
            BossItem::HistoryHit(0),
            BossItem::HistoryHit(1),
            BossItem::HistoryFooter
        ]
    );

    // A failed lookup still lists the hits it already had.
    let failed = BossHistorySearch {
        hits: vec![history_hit(1, 1)],
        error: Some("the daemon is unreachable".into()),
        ..Default::default()
    };
    assert_eq!(
        boss_history_rows(&failed),
        vec![BossItem::HistoryHit(0), BossItem::HistoryFooter]
    );
}

#[test]
fn history_continuation_dedupes_reranked_records() {
    let mut hits = vec![history_hit(1, 1), history_hit(2, 2)];
    merge_history_page(
        &mut hits,
        // A source re-ranked between pages repeats; a new message on
        // the same source does not.
        vec![history_hit(2, 2), history_hit(2, 9), history_hit(3, 3)],
    );
    let ids: Vec<(Uuid, Uuid)> = hits
        .iter()
        .map(|hit| (hit.task_id, hit.message_id))
        .collect();
    assert_eq!(
        ids,
        vec![
            (Uuid::from_u128(1), Uuid::from_u128(1)),
            (Uuid::from_u128(2), Uuid::from_u128(2)),
            (Uuid::from_u128(2), Uuid::from_u128(9)),
            (Uuid::from_u128(3), Uuid::from_u128(3)),
        ]
    );
}

#[test]
fn history_hit_ids_stay_unique_per_passage() {
    // Two passages from one record keep distinct row ids, and the id
    // is stable enough for keyboard focus to survive a refresh.
    let task = Uuid::from_u128(7);
    assert_eq!(
        boss_history_hit_id(task, Uuid::from_u128(1)),
        boss_history_hit_id(task, Uuid::from_u128(1))
    );
    assert_ne!(
        boss_history_hit_id(task, Uuid::from_u128(1)),
        boss_history_hit_id(task, Uuid::from_u128(2))
    );
    assert_ne!(
        boss_history_hit_id(Uuid::from_u128(8), Uuid::from_u128(1)),
        boss_history_hit_id(task, Uuid::from_u128(1))
    );
}

#[test]
fn history_date_ranges_bound_by_message_age() {
    let now = 100 * HistoryDateRange::DAY;
    assert_eq!(HistoryDateRange::Any.bounds(now), (None, None));
    assert_eq!(
        HistoryDateRange::Last7.bounds(now),
        (Some(93 * HistoryDateRange::DAY), None)
    );
    assert_eq!(
        HistoryDateRange::Last90.bounds(now),
        (Some(10 * HistoryDateRange::DAY), None)
    );
    // "Older" is the complement — everything before the 90-day window.
    assert_eq!(
        HistoryDateRange::Before90.bounds(now),
        (None, Some(10 * HistoryDateRange::DAY))
    );
    // The window clamps at zero rather than wrapping.
    assert_eq!(HistoryDateRange::Last7.bounds(0), (Some(0), None));
}

#[test]
fn open_reply_loses_navigation_authority_to_a_picker_commit() {
    // ⌘N on the boss chat commits each destination by changing the
    // selected session; an Open reply already in flight must not undo
    // the landing. Before the gate existed, the reply activated the
    // chat unconditionally and snapped the user back.
    let chat = Uuid::new_v4();
    let project_draft = Uuid::new_v4();
    let projectless_draft = Uuid::new_v4();
    assert!(!boss_open_reply_navigates(Some(chat), Some(project_draft)));
    assert!(!boss_open_reply_navigates(
        Some(chat),
        Some(projectless_draft)
    ));
    // A Boss pick keeps the same selection, so the open's intent still
    // stands — as does any open whose surface was never left.
    assert!(boss_open_reply_navigates(Some(chat), Some(chat)));
    // An open issued with nothing selected navigates only while nothing
    // was selected since.
    assert!(boss_open_reply_navigates(None, None));
    assert!(!boss_open_reply_navigates(None, Some(project_draft)));
}

/// The chip pick binds a session id, not a roster slot: reorders keep
/// the same employee, an employee leaving the roster (retired, or one
/// whose boss never sent one) reads stale so a send refuses closed
/// rather than landing on the boss chat the draft was not written for,
/// and a pick under one daemon never resolves under another.
#[test]
fn composer_target_pick_tracks_the_roster_by_session_id() {
    let key = DaemonKey::Local;
    let other_key = DaemonKey::Remote(Uuid::new_v4());
    let employee = Uuid::new_v4();
    let coworker = Uuid::new_v4();
    let mut ui = BossUi::default();
    // Nothing picked: the boss chat stays the destination.
    assert!(matches!(
        ui.composer_target_pick(key),
        ComposerTargetPick::Unpicked
    ));
    ui.composer_targets.insert(key, employee);
    // A missing roster cannot confirm the pick — stale, never live.
    assert!(matches!(
        ui.composer_target_pick(key),
        ComposerTargetPick::Stale(id) if id == employee
    ));
    ui.recent.insert(key, vec![employee, coworker]);
    assert!(matches!(
        ui.composer_target_pick(key),
        ComposerTargetPick::Live(id) if id == employee
    ));
    // Reordering the roster does not retarget the pick.
    ui.recent.insert(key, vec![coworker, employee]);
    assert!(matches!(
        ui.composer_target_pick(key),
        ComposerTargetPick::Live(id) if id == employee
    ));
    // Retirement drops the employee from the roster — the pick stays
    // armed against the session id but reads stale.
    ui.recent.insert(key, vec![coworker]);
    assert!(matches!(
        ui.composer_target_pick(key),
        ComposerTargetPick::Stale(id) if id == employee
    ));
    // The same session id picked under another daemon is inert here.
    assert!(matches!(
        ui.composer_target_pick(other_key),
        ComposerTargetPick::Unpicked
    ));
}

#[test]
fn employee_composer_retry_keeps_identity_and_stale_replies_keep_newer_submissions() {
    let mut ui = BossUi::default();
    let employee = Uuid::new_v4();
    let delivery = waku_client::AgentPromptDelivery::Queue;
    let first = ui.employee_composer_submission(employee, "original", delivery);
    let repeated = ui.employee_composer_submission(employee, "original", delivery);
    assert_ne!(first, repeated); // distinct fresh sends, including in flight
    ui.restore_employee_composer_submission(employee, first, "original".into(), delivery);
    assert_eq!(
        first,
        ui.employee_composer_submission(employee, "original", delivery)
    );
    ui.restore_employee_composer_submission(employee, first, "original".into(), delivery);
    let edited = ui.employee_composer_submission(employee, "edited", delivery);
    assert_ne!(first, edited);
    ui.restore_employee_composer_submission(employee, edited, "edited".into(), delivery);
    ui.accept_employee_composer_submission(employee, first);
    assert_eq!(
        edited,
        ui.employee_composer_submission(employee, "edited", delivery)
    );
    ui.restore_employee_composer_submission(employee, edited, "edited".into(), delivery);
    ui.accept_employee_composer_submission(employee, edited);
    assert_ne!(
        edited,
        ui.employee_composer_submission(employee, "edited", delivery)
    );
}

#[test]
fn employee_composer_interaction_requires_the_current_chats_explicit_switch() {
    let viewed = Uuid::new_v4();
    let other = Uuid::new_v4();
    let context = BossCommandContext::Employee(viewed);
    assert!(employee_composer_interaction(
        &context,
        Some(viewed),
        Some(viewed),
        true
    ));
    for (selected, target, switched) in [
        (Some(viewed), Some(viewed), false), // ordinary/global pick
        (Some(other), Some(viewed), true),   // another chat
        (Some(viewed), Some(other), true),   // another employee
        (Some(viewed), None, true),          // switched back to Boss
        (None, Some(viewed), true),
    ] {
        assert!(!employee_composer_interaction(
            &context, selected, target, switched
        ));
    }
    let deliverable = BossCommandContext::Deliverable {
        path: PathBuf::from("report.md"),
        name: "Report".into(),
        directory: false,
    };
    assert!(!employee_composer_interaction(
        &deliverable,
        Some(viewed),
        Some(viewed),
        true
    ));
}

/// An employee chat's composer names only the boss and its own
/// employee: a pick made for a colleague elsewhere resolves unpicked
/// while the command answers to this page — the send commands the
/// boss rather than landing on a recipient the menu cannot offer.
/// The chat's own employee keeps its pick, live or stale, and other
/// armed contexts keep the whole roster's picks.
#[test]
fn employee_chat_composer_target_scopes_the_pick_to_its_employee() {
    let chat = Uuid::new_v4();
    let coworker = Uuid::new_v4();
    let employee_context = BossCommandContext::Employee(chat);
    let deliverable_context = BossCommandContext::Deliverable {
        path: PathBuf::from("/boss/reports/summary.md"),
        name: "Summary".into(),
        directory: false,
    };
    // The chat's own employee keeps its pick — live or stale.
    assert!(matches!(
        composer_target_pick_for_context(&employee_context, ComposerTargetPick::Live(chat)),
        ComposerTargetPick::Live(id) if id == chat
    ));
    assert!(matches!(
        composer_target_pick_for_context(&employee_context, ComposerTargetPick::Stale(chat)),
        ComposerTargetPick::Stale(id) if id == chat
    ));
    // A colleague's pick — live or stale — reads unpicked on this page.
    assert!(matches!(
        composer_target_pick_for_context(&employee_context, ComposerTargetPick::Live(coworker)),
        ComposerTargetPick::Unpicked
    ));
    assert!(matches!(
        composer_target_pick_for_context(&employee_context, ComposerTargetPick::Stale(coworker)),
        ComposerTargetPick::Unpicked
    ));
    // Nothing picked stays unpicked.
    assert!(matches!(
        composer_target_pick_for_context(&employee_context, ComposerTargetPick::Unpicked),
        ComposerTargetPick::Unpicked
    ));
    // Other armed contexts keep the whole roster's picks.
    assert!(matches!(
        composer_target_pick_for_context(
            &deliverable_context,
            ComposerTargetPick::Live(coworker)
        ),
        ComposerTargetPick::Live(id) if id == coworker
    ));
    assert!(matches!(
        composer_target_pick_for_context(
            &deliverable_context,
            ComposerTargetPick::Stale(coworker)
        ),
        ComposerTargetPick::Stale(id) if id == coworker
    ));
}

/// The detail pane's instruction document lists each effective layer
/// as a labeled bullet in the agent's composed order — inherited
/// base, shipped default, appended customization — with the layer's
/// text nested beneath the bullet.
#[test]
fn persona_layers_document_lists_layers_in_composed_order() {
    let layers = vec![
        PersonaInstructionLayer::Inherited {
            persona_id: Uuid::new_v4(),
            name: "Employee".into(),
            markdown: "Complete the bounded assignment.\n\nReport useful results.".into(),
        },
        PersonaInstructionLayer::Shipped {
            role: PersonaDefaultRole::Researcher,
            markdown: "Research only; report findings.".into(),
        },
        PersonaInstructionLayer::Custom {
            markdown: "Prefer primary sources.".into(),
        },
    ];
    let document = persona_layers_document(&layers);
    let inherited = document.find("- **Inherited — Employee**").unwrap();
    let shipped = document.find("- **Shipped — Researcher**").unwrap();
    let custom = document.find("- **Custom**").unwrap();
    assert!(inherited < shipped && shipped < custom);
    // Layer text nests beneath its bullet, paragraph breaks intact.
    assert!(
        document.contains(
            "- **Inherited — Employee**\n\n  Complete the bounded assignment.\n\n  Report useful results.\n"
        )
    );
    // An unmodified shipped role renders base + shipped only.
    let document = persona_layers_document(&layers[..2]);
    assert!(document.contains("- **Inherited — Employee**"));
    assert!(document.contains("- **Shipped — Researcher**"));
    assert!(!document.contains("**Custom**"));
}

fn chain_attempt() -> waku_protocol::chains::ChainAttempt {
    waku_protocol::chains::ChainAttempt {
        id: Uuid::new_v4(),
        dispatch_id: Uuid::new_v4(),
        definition_version: 1,
        employee_id: None,
        status: StepStatus::Waiting,
        starting_revision: None,
        workspace: None,
        execution_released: false,
        workspace_released: false,
        provisional_result: None,
        terminal: None,
        sealed: None,
        handoff_accepted: false,
        reconciled_retry_revision: None,
        retry_workspace_lineage: None,
        created_at: 0,
    }
}

fn test_chain(status: ChainStatus) -> EmployeeChain {
    let step = ChainStep {
        project_metadata: None,
        definition: waku_protocol::chains::ChainStepDefinition {
            purpose: None,
            title: "step".into(),
            prompt: "work".into(),
            project_id: Uuid::new_v4(),
            project: None,
            persona_id: None,
            provider: ProviderKind::Codex,
            model: "gpt-5".into(),
            reasoning_effort: None,
            service_tier: None,
            permissions: PersonaPermissions::default(),
            resources: Default::default(),
            workspace: Default::default(),
            base_revision: None,
            boundary: waku_protocol::chains::HandoffBoundary::ArtifactsReady,
            required_checks: Vec::new(),
            required_artifacts: Vec::new(),
            required_approvals: Vec::new(),
            max_retries: 0,
            plan_id: None,
            item_id: None,
            successor_brief: String::new(),
        },
        status: StepStatus::Waiting,
        attempts: vec![chain_attempt()],
        approvals: Vec::new(),
    };
    EmployeeChain {
        schema_version: 1,
        id: Uuid::new_v4(),
        request_id: Uuid::new_v4(),
        supervisor_id: None,
        definition_version: 1,
        revision: 0,
        current_step: 0,
        status,
        reason: None,
        finisher_reserved: false,
        request: waku_protocol::chains::ChainDefinition {
            outcome_id: Uuid::new_v4(),
            finishes_outcome: false,
            steps: Vec::new(),
        },
        steps: vec![step],
        attention: None,
        history: Vec::new(),
    }
}

/// The Chains detail offers only controls the reducer accepts: pause
/// and cancel while live; resume, retry, and accept only on a paused,
/// released attempt; nothing once terminal.
#[test]
fn chain_controls_follow_lifecycle_and_release() {
    let mut chain = test_chain(ChainStatus::Working);
    let controls = chain_controls(&chain);
    assert!(controls.pause && controls.cancel);
    assert!(!controls.resume && !controls.retry && !controls.accept);

    // Paused with a bound, unreleased attempt: only cancel is safe
    // until the daemon confirms release.
    chain.status = ChainStatus::Paused;
    chain.steps[0].attempts[0].employee_id = Some(Uuid::new_v4());
    let controls = chain_controls(&chain);
    assert!(!controls.pause && !controls.resume && !controls.retry && controls.cancel);
    assert!(!controls.accept);

    // Released with a sealed, unaccepted handoff: every recovery
    // control is offered.
    let attempt = &mut chain.steps[0].attempts[0];
    attempt.execution_released = true;
    attempt.workspace_released = true;
    attempt.sealed = Some(waku_protocol::chains::ChainHandoff {
        producer_attempt: attempt.id,
        definition_version: 1,
        terminal_message: "done".into(),
        result: waku_protocol::chains::ChainResult {
            disposition: waku_protocol::chains::ResultDisposition::Success,
            checks: Vec::new(),
            artifacts: Vec::new(),
            code: None,
            limitations: Vec::new(),
        },
        successor_step: None,
        accepted: false,
        reason: None,
        sealed_at: 0,
    });
    let controls = chain_controls(&chain);
    assert!(controls.resume && controls.retry && controls.cancel && controls.accept);
    assert!(!controls.pause);

    chain.steps[0].attempts[0].handoff_accepted = true;
    assert!(!chain_controls(&chain).accept);

    chain.status = ChainStatus::Completed;
    assert_eq!(chain_controls(&chain), ChainControls::default());
    chain.status = ChainStatus::Cancelled;
    assert_eq!(chain_controls(&chain), ChainControls::default());
}

/// Gate decisions key on the live attempt's definition version — a
/// decision under an older version never satisfies the current gate.
#[test]
fn chain_gate_decision_reads_the_latest_versioned_verdict() {
    let chain = test_chain(ChainStatus::Paused);
    let mut step = chain.steps[0].clone();
    let approval = |version: u64, approved: bool| waku_protocol::chains::ChainApproval {
        gate: "publish".into(),
        actor: waku_protocol::chains::ChainActor::Human,
        approved,
        definition_version: version,
        at: 0,
    };
    assert_eq!(chain_gate_decision(&step, "publish", 1), None);
    step.approvals.push(approval(1, true));
    assert_eq!(chain_gate_decision(&step, "publish", 1), Some(true));
    // A later rejection wins; an older approval does not cover a
    // revised attempt.
    step.approvals.push(approval(1, false));
    assert_eq!(chain_gate_decision(&step, "publish", 1), Some(false));
    assert_eq!(chain_gate_decision(&step, "publish", 2), None);
    assert_eq!(chain_gate_decision(&step, "other", 1), None);
}
