use super::*;

pub(super) type TaskReadVisit = (Uuid, TaskReadDelay, Option<Uuid>, gpui::Task<()>);
use waku_protocol::transcript::TranscriptWindow;

const SESSION_NAVIGATION_WAIT: Duration = Duration::from_millis(100);

/// One shared queue for navigation, runtime attachment and panel hydration.
/// Reserve one of the two read slots for the current selection.
#[derive(Default)]
pub(super) struct SessionHydrations {
    queued: VecDeque<Uuid>,
    running: HashSet<Uuid>,
    /// When each pending or running hydration was enqueued — the loading
    /// placeholder's reveal delay measures from this, so a long-running
    /// hydration selected late shows its mark immediately.
    started: HashMap<Uuid, Instant>,
    provider_refreshes: HashSet<Uuid>,
    retrying: HashSet<Uuid>,
    retry_attempts: HashMap<Uuid, u32>,
    oversized: HashSet<Uuid>,
}

impl SessionHydrations {
    pub(super) fn is_oversized(&self, session_id: Uuid) -> bool {
        self.oversized.contains(&session_id)
    }

    pub(super) fn contains(&self, session_id: Uuid) -> bool {
        self.running.contains(&session_id)
            || self.queued.contains(&session_id)
            || self.retrying.contains(&session_id)
    }

    /// When `session_id` entered the hydration set; `None` if it is not
    /// hydrating. Queue time counts toward it — a wait is still loading.
    pub(super) fn since(&self, session_id: Uuid) -> Option<Instant> {
        self.started.get(&session_id).copied()
    }

    fn enqueue(&mut self, session_id: Uuid) {
        if self.running.contains(&session_id)
            || self.retrying.contains(&session_id)
            || self.oversized.contains(&session_id)
        {
            return;
        }
        self.started.entry(session_id).or_insert_with(Instant::now);
        if !self.queued.contains(&session_id) {
            self.queued.push_back(session_id);
        }
    }

    /// Hydration finished or was abandoned — next enqueue restarts its clock.
    fn complete(&mut self, session_id: Uuid) {
        self.running.remove(&session_id);
        self.started.remove(&session_id);
        self.retrying.remove(&session_id);
        self.retry_attempts.remove(&session_id);
        self.oversized.remove(&session_id);
    }

    /// Keep the facade and its reveal clock while freeing the read slot.
    fn retry(&mut self, session_id: Uuid) -> Duration {
        self.running.remove(&session_id);
        self.retrying.insert(session_id);
        let attempt = self.retry_attempts.entry(session_id).or_default();
        let delay = Duration::from_millis(250 * (1u64 << (*attempt).min(5)));
        *attempt = attempt.saturating_add(1);
        delay
    }

    fn next(&mut self, visible: Option<Uuid>) -> Option<Uuid> {
        if self.running.len() >= 2 {
            return None;
        }
        let visible_position =
            visible.and_then(|id| self.queued.iter().position(|queued| *queued == id));
        let id = if let Some(position) = visible_position {
            self.queued.remove(position)?
        } else if self.running.is_empty() || visible.is_some_and(|id| self.running.contains(&id)) {
            self.queued.pop_front()?
        } else {
            // A background read already owns the warmup slot.
            return None;
        };
        self.running.insert(id);
        Some(id)
    }

    fn iter(&self) -> impl Iterator<Item = &Uuid> {
        self.running
            .iter()
            .chain(self.queued.iter())
            .chain(self.retrying.iter())
    }
}

type OpenPage = (
    AgentSession,
    Option<usize>,
    super::transcript_window::TranscriptViewState,
);

pub(super) fn open_transcript_page(
    session_id: Uuid,
    anchored: Option<anyhow::Result<TranscriptWindow>>,
    latest: impl FnOnce() -> anyhow::Result<TranscriptWindow>,
) -> std::io::Result<OpenPage> {
    let usable = |page: &TranscriptWindow| {
        page.session_id == session_id
            && !page.invalid_cursor
            && (!page.entries.is_empty() || page.entry_count == 0)
            && page
                .session_header
                .as_ref()
                .is_some_and(|s| s.id == session_id)
    };
    let mut page = match anchored {
        Some(Ok(page)) if usable(&page) => page,
        fallback => {
            match fallback {
                Some(Err(error)) => {
                    eprintln!("transcript anchor read failed for {session_id}: {error}")
                }
                Some(Ok(_)) => eprintln!("unusable transcript anchor page for {session_id}"),
                None => {}
            }
            latest().map_err(waku_client::persistence::hydration_error)?
        }
    };
    if !usable(&page) {
        return Err(std::io::Error::other("invalid transcript page"));
    }
    let mut session = *page.session_header.take().expect("validated page header");
    let view = super::transcript_window::materialize_session(&mut session, &page);
    session.migrate_legacy_state();
    // A checkpoint is keyed by the absolute turn count. Keep the view so
    // the partial transcript can never be saved as a full replacement.
    let interrupted = if page.has_more_after {
        None
    } else {
        settle_idle_session_detail(&mut session)
    };
    if interrupted.is_some() {
        eprintln!("settled interrupted turn for {session_id} from transcript page");
    }
    Ok((session, interrupted, view))
}

pub(super) fn settle_idle_session_detail(session: &mut AgentSession) -> Option<usize> {
    if session.status.is_busy() {
        return None;
    }
    let interrupted_turn = if let Some(turn) = session
        .turns
        .last_mut()
        .filter(|turn| turn.status == TurnStatus::Running)
    {
        turn.status = TurnStatus::Interrupted;
        turn.interruption = Some(waku_protocol::model::TurnInterruption::Daemon);
        turn.completed_at = Some(unix_time());
        Some(turn.turn_count)
    } else {
        None
    };
    for message in &mut session.messages {
        message.streaming = false;
    }
    for block in &mut session.transcript_blocks {
        block.activities.retain(|activity| {
            activity
                .reasoning
                .as_ref()
                .is_none_or(|reasoning| !reasoning.content.trim().is_empty())
        });
        for activity in &mut block.activities {
            activity.complete = true;
        }
    }
    session
        .transcript_blocks
        .retain(|block| !block.activities.is_empty());
    interrupted_turn
}

fn retain_runtime_after_cancel(provider: ProviderKind) -> bool {
    // Amp offers no interrupt on its stream — stopping it means ending the
    // process. The thread survives on Amp's side and the next prompt resumes
    // it with `threads continue`. Every other provider has a protocol
    // interrupt and keeps its runtime warm.
    !matches!(provider, ProviderKind::Amp)
}

#[cfg(test)]
mod startup_hydration_tests {
    use super::*;

    #[test]
    fn deferred_navigation_accepts_ready_detail_or_its_own_deadline_only() {
        let task = Uuid::new_v4();
        let other = Uuid::new_v4();
        let requested_at = Instant::now();
        let pending = PendingSessionActivation {
            session_id: task,
            deferred: Some((SessionActivationTransition::Visit, requested_at)),
            show_loading: false,
        };
        assert_eq!(pending.deferred_transition(task, false, None), None);
        assert_eq!(
            pending.deferred_transition(task, true, None),
            Some(SessionActivationTransition::Visit)
        );
        assert_eq!(
            pending.deferred_transition(task, false, Some(requested_at)),
            Some(SessionActivationTransition::Visit)
        );
        // A prior task's load and timer cannot finish the newer navigation.
        assert_eq!(pending.deferred_transition(other, true, None), None);
        assert_eq!(
            pending.deferred_transition(other, false, Some(requested_at)),
            None
        );
        // Re-selecting the same task replaces the deadline too.
        let replacement = PendingSessionActivation {
            deferred: Some((
                SessionActivationTransition::Inspect,
                requested_at + Duration::from_millis(1),
            )),
            ..pending
        };
        assert_eq!(
            replacement.deferred_transition(task, true, Some(requested_at)),
            None
        );
        assert_eq!(
            replacement.deferred_transition(task, true, None),
            Some(SessionActivationTransition::Inspect)
        );
        // After the timeout switches to loading, late detail does not navigate again.
        let loading = PendingSessionActivation {
            deferred: None,
            show_loading: true,
            ..pending
        };
        assert_eq!(loading.deferred_transition(task, true, None), None);
        assert_eq!(
            loading.deferred_transition(task, false, Some(requested_at)),
            None
        );
    }

    #[test]
    fn startup_async_detail_settles_interrupted_history_without_stopping_a_live_turn() {
        let mut idle = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        idle.begin_turn("Prompt before restart");
        idle.push_message(MessageRole::Assistant, "partial output");
        idle.messages.last_mut().unwrap().streaming = true;
        idle.status = SessionStatus::Idle;
        let mut live = idle.clone();
        live.status = SessionStatus::Working;

        assert_eq!(settle_idle_session_detail(&mut idle), Some(1));
        assert_eq!(idle.turns[0].status, TurnStatus::Interrupted);
        assert!(idle.messages.iter().all(|message| !message.streaming));
        assert_eq!(settle_idle_session_detail(&mut idle), None);

        assert_eq!(settle_idle_session_detail(&mut live), None);
        assert_eq!(live.turns[0].status, TurnStatus::Running);
        assert!(live.messages.last().unwrap().streaming);
    }

    #[test]
    fn failed_hydration_keeps_facade_without_blocking_other_tasks() {
        let task = Uuid::new_v4();
        let other = Uuid::new_v4();
        let mut queue = SessionHydrations::default();
        queue.enqueue(task);
        let started = queue.since(task);
        assert_eq!(queue.next(Some(task)), Some(task));
        for millis in [250, 500, 1000, 2000, 4000, 8000, 8000] {
            assert_eq!(queue.retry(task), Duration::from_millis(millis));
            assert!(queue.contains(task));
            assert_eq!(queue.since(task), started);
            queue.enqueue(task);
            assert_eq!(queue.next(Some(task)), None);
            // Waiting retries leave capacity for unrelated reads.
            queue.enqueue(other);
            assert_eq!(queue.next(Some(task)), Some(other));
            queue.complete(other);
            queue.retrying.remove(&task);
            queue.enqueue(task);
            assert_eq!(queue.next(Some(task)), Some(task));
        }
        queue.complete(task);
        assert!(!queue.contains(task));
        assert_eq!(queue.since(task), None);
        queue.enqueue(task);
        assert_eq!(queue.next(Some(task)), Some(task));
        assert_eq!(queue.retry(task), Duration::from_millis(250));
    }

    #[test]
    fn startup_hydration_prioritizes_selection_without_duplicate_or_unbounded_reads() {
        let ids = [
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        ];
        let mut queue = SessionHydrations::default();
        for id in ids {
            queue.enqueue(id);
        }
        assert_eq!(queue.next(None), Some(ids[0]));
        assert_eq!(queue.next(None), None, "reserve a slot while warming up");
        assert_eq!(queue.next(Some(ids[2])), Some(ids[2]));
        assert_eq!(queue.next(Some(ids[3])), None, "bound concurrent reads");

        queue.enqueue(ids[0]);
        queue.enqueue(ids[3]);
        queue.complete(ids[2]);
        assert_eq!(queue.next(Some(ids[3])), Some(ids[3]));
        assert_eq!(queue.next(Some(ids[3])), None);
        queue.complete(ids[0]);
        assert_eq!(queue.next(Some(ids[3])), Some(ids[1]));
        queue.complete(ids[1]);
        queue.complete(ids[3]);
        assert_eq!(queue.next(None), None, "no duplicate reads");
        assert!(!queue.contains(ids[0]));
    }
}

/// How long a cancelled turn's wire drain may park follow-ups before the
/// entry is treated as dead. A provider that never resolves the cancelled
/// prompt must not hold the queue forever.
pub(crate) const CANCEL_DRAIN_TIMEOUT: Duration = Duration::from_secs(15);

fn new_task_environment(
    current: Option<&AgentSession>,
    remembered: SessionEnvironment,
    enabled: bool,
    default: bool,
    provider: ProviderKind,
) -> SessionEnvironment {
    if !enabled {
        return SessionEnvironment::Local;
    }
    if default {
        return SessionEnvironment::Sandbox;
    }
    match current
        .map(|session| session.environment())
        .unwrap_or(remembered)
    {
        // A Cloud pick only carries to providers with a hosted environment
        // — carrying it to a local-only provider would fail at submit.
        SessionEnvironment::Cloud if !provider.supports_cloud() => SessionEnvironment::Local,
        environment => environment,
    }
}

/// Whether picking `mode` must pause on the one-time Full access
/// confirmation. A no-op re-pick of the already-active mode skips it — the
/// gate is on the change, not the menu item.
fn full_access_pick_needs_confirmation(
    mode: RuntimeMode,
    acknowledged: bool,
    changes_anything: bool,
) -> bool {
    mode == RuntimeMode::FullAccess && !acknowledged && changes_anything
}

/// The text an unclaimed keystroke should send to the composer, if any:
/// printable characters typed without command-level modifiers. `key_char`
/// carries the layout-resolved character, so Option digraphs and shifted
/// letters arrive as the text a field would have received. Keys whose
/// character is a control character — Tab's `\t`, Enter's `\n` — keep their
/// focus-navigation and activation meanings instead, which also keeps a
/// stray Enter from submitting an unseen draft.
pub(super) fn type_to_focus_text(keystroke: &gpui::Keystroke) -> Option<&str> {
    let modifiers = keystroke.modifiers;
    // Ctrl+Alt passes because it is AltGr on Windows: text composition,
    // not a shortcut chord. Bound chords never reach this listener anyway.
    if (modifiers.control && !modifiers.alt) || modifiers.platform || modifiers.function {
        return None;
    }
    keystroke
        .key_char
        .as_deref()
        .filter(|text| text.chars().all(|character| !character.is_control()))
}

/// Contexts that tell a root-level key listener the keystroke is spoken for:
/// a text surface — or a surface that consumes keystrokes itself — already
/// holds focus. "TextInput" covers every field in the app; the rest are
/// focused panes whose typing is not the composer's to take.
pub(super) const TYPING_OWNED_CONTEXTS: &[&str] = &[
    "TextInput",
    "Terminal",
    "Browser",
    "BrowserAddress",
    "Menu",
    "CommandPalette",
    "TaskSwitcher",
    "ProjectSwitcher",
    "FindBar",
    "FileEditorPane",
];

/// The projects the user starred — the set `next_attention_target` leads
/// inside each attention tier and the sidebar's Project grouping hoists
/// above the rest.
pub(super) fn starred_project_ids(projects: &[Project]) -> HashSet<Uuid> {
    projects
        .iter()
        .filter(|project| project.starred)
        .map(|project| project.id)
        .collect()
}

/// The gate every archive entry point applies: a started, unarchived,
/// top-level task other than the Boss chat. Only `/clear` resets that chat.
/// A planning session passes it like any other row —
/// `planning` is a kind marker, not a separate lifecycle. A side chat is
/// delete-only: it hides in its parent's panel rather than an archive row.
pub(super) fn session_archivable(session: &AgentSession, is_boss_chat: bool) -> bool {
    !is_boss_chat
        && session.has_started()
        && session.archived_at.is_none()
        && !session.is_side_chat()
}

/// The sessions keyboard navigation must never land on. A dormant row can
/// be revealed on screen — expanded Dormant section, revealed dormant tail —
/// and still be non-busy or unread, so visibility alone is not a filter.
pub(super) fn dormant_session_ids(
    sessions: &[AgentSession],
    dormant_after_days: Option<u32>,
) -> HashSet<Uuid> {
    let now = unix_time();
    let threshold = sidebar::dormant_threshold_secs(dormant_after_days);
    sessions
        .iter()
        .filter(|session| sidebar::session_dormant(session, now, threshold))
        .map(|session| session.id)
        .collect()
}

/// Where a "next unread" jump lands. Session rows — ordinary tasks,
/// planning sessions, and boss chats — resolve to the session itself; a
/// boss-published deliverable lands on its boss chat with the file armed,
/// the same landing a row click produces.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum UnreadTarget {
    Session(Uuid),
    Deliverable(waku_client::DaemonKey, Uuid),
}

impl UnreadTarget {
    /// The session the landing activates: the row's own session, or the
    /// deliverable's boss chat when that chat exists — a boss that has
    /// never opened its chat resolves to `None`.
    fn session_id(
        self,
        boss_states: &HashMap<waku_client::DaemonKey, waku_client::boss::BossState>,
    ) -> Option<Uuid> {
        match self {
            UnreadTarget::Session(id) => Some(id),
            UnreadTarget::Deliverable(key, _) => {
                boss_states.get(&key).and_then(|state| state.session_id)
            }
        }
    }
}

/// The unread rule a deliverable row's badge uses — never opened, or
/// re-published since the last open — plus the parked-row rule sessions
/// follow: a swept deliverable only opens on an explicit pick, so a
/// dormant row is never a jump target even when the fold reveals it.
fn sidebar_deliverable_unread(
    boss_states: &HashMap<waku_client::DaemonKey, waku_client::boss::BossState>,
    key: waku_client::DaemonKey,
    id: Uuid,
) -> bool {
    boss_states
        .get(&key)
        .and_then(|state| state.deliverables.iter().find(|d| d.id == id))
        .is_some_and(|deliverable| {
            deliverable.archived_at.is_none()
                && (deliverable.dormant_at.is_none() || deliverable.pinned_at.is_some())
                && deliverable
                    .viewed_at
                    .is_none_or(|viewed| viewed < deliverable.updated_at)
        })
}

/// The topmost unread target in the sidebar — shared by
/// GoToNextUnreadCompletion (⌘D), the unseen-completion
/// bell, and the session-departure fallbacks. "Unread" is the
/// unseen-completion set plus a task blocked on its user — a pending
/// permission or question cannot make progress until someone answers —
/// and, for boss surfaces, each surface's own unread marker: a deliverable
/// is unread until viewed, a boss chat until its unseen turns are seen.
/// Sessions with queued prompts are about to be busy again, so they are
/// skipped, and the on-screen or pending-activation session is never a
/// candidate. `excluded` lets the ⌘⇧D chain and the departure fallback pass
/// the sessions the chain has already shown, so neither can land back on
/// one of them; ⌘D itself keeps them as candidates. `dormant` sessions are
/// never candidates — parked tasks only open on an explicit pick.
///
/// `starred_tier` scopes the scan: `Some((set, true))` considers only
/// sessions in starred projects, `Some((set, false))` only sessions in
/// unstarred ones, and `None` ignores starring. Sessions whose project is
/// gone sort as unstarred. Deliverables belong to no project and the boss
/// workspaces live outside `projects`, so both count as unstarred.
///
/// Sidebar order is the importance order, so pinned tasks lead by default.
/// The Boss rows sit first in the sidebar but scan last.
pub(super) fn next_unread_completion(
    sessions: &[AgentSession],
    unseen_completions: &HashMap<Uuid, u64>,
    boss_states: &HashMap<waku_client::DaemonKey, waku_client::boss::BossState>,
    rows: &[sidebar::SidebarRow],
    selected_session: Option<Uuid>,
    pending_activation: Option<Uuid>,
    dormant: &HashSet<Uuid>,
    excluded: Option<&HashSet<Uuid>>,
    starred_tier: Option<(&HashSet<Uuid>, bool)>,
) -> Option<UnreadTarget> {
    let by_id = sessions
        .iter()
        .map(|session| (session.id, session))
        .collect::<HashMap<_, _>>();
    let session_available = |session_id: Uuid, has_chat_events: bool| {
        Some(session_id) != selected_session
            && Some(session_id) != pending_activation
            && !dormant.contains(&session_id)
            && excluded.map_or(true, |excluded| !excluded.contains(&session_id))
            && by_id.get(&session_id).is_some_and(|session| {
                (has_chat_events || session.has_started())
                    && session.archived_at.is_none()
                    && session.queued_messages.is_empty()
                    && starred_tier
                        .is_none_or(|(starred, want)| starred.contains(&session.project_id) == want)
                    // Intermediate turns in an active goal are not final unread
                    // completions. Explicit user-input waits still take priority.
                    && (session.status == SessionStatus::Waiting
                        || (unseen_completions.contains_key(&session_id)
                            && !session.thread_goal.as_ref().is_some_and(|goal| {
                                goal.status == crate::model::ThreadGoalStatus::Active
                            })))
            })
    };
    for row in rows {
        match row {
            sidebar::SidebarRow::Session(id) | sidebar::SidebarRow::Planning(id)
                if session_available(*id, false) =>
            {
                return Some(UnreadTarget::Session(*id));
            }
            sidebar::SidebarRow::Deliverable(key, id) => {
                // A chain's seen set is session ids, and a deliverable's
                // landing is its boss chat — the deliverable leaves the
                // candidates once the chain has shown that chat.
                let chat_shown = boss_states
                    .get(key)
                    .and_then(|state| state.session_id)
                    .is_some_and(|chat| excluded.is_some_and(|excluded| excluded.contains(&chat)));
                if !chat_shown
                    && starred_tier.is_none_or(|(_, want)| !want)
                    && sidebar_deliverable_unread(boss_states, *key, *id)
                {
                    return Some(UnreadTarget::Deliverable(*key, *id));
                }
            }
            _ => {}
        }
    }
    // The Boss rows sit atop the sidebar but answer last — an unseen boss
    // turn never outranks the tasks, plans, and deliverables below it.
    for row in rows {
        let sidebar::SidebarRow::Boss(key) = row else {
            continue;
        };
        let Some(state) = boss_states.get(key) else {
            continue;
        };
        // The Boss catalog session can have an empty provider transcript
        // even though the separate Boss Chat timeline holds results.
        if let Some(session_id) = state.session_id
            && session_available(session_id, !state.chat_appearances.is_empty())
        {
            return Some(UnreadTarget::Session(session_id));
        }
    }
    None
}

/// The ⌘D landing, tiered by attention then starred projects: unseen
/// completions and tasks parked on their user — starred projects first —
/// then the idle rotation, again starred first. A seen task never jumps
/// ahead of genuinely new activity just because its project is starred.
/// `starred_idle_first` instead drains a starred project fully — a
/// seen-but-idle task on one outranks unseen completions elsewhere — so a
/// sweep works through every reachable starred task before unread
/// elsewhere leads. With nothing starred the tiers collapse to today's
/// unread-then-idle order either way. Disabling `prefer_starred_when_nothing_unread`
/// uses sidebar order across all projects for the idle rotation, unless
/// `starred_idle_first` explicitly puts starred idle tasks before unread.
///
/// `excluded` filters both scans. `idle_excluded` filters only the idle
/// rotation.
pub(super) fn next_attention_target(
    sessions: &[AgentSession],
    projects: &[Project],
    unseen_completions: &HashMap<Uuid, u64>,
    boss_states: &HashMap<waku_client::DaemonKey, waku_client::boss::BossState>,
    rows: &[sidebar::SidebarRow],
    selected_session: Option<Uuid>,
    pending_activation: Option<Uuid>,
    dormant: &HashSet<Uuid>,
    excluded: Option<&HashSet<Uuid>>,
    idle_excluded: Option<&HashSet<Uuid>>,
    starred_idle_first: bool,
    prefer_starred_when_nothing_unread: bool,
) -> Option<UnreadTarget> {
    let starred = starred_project_ids(projects);
    // (attention, optional starred filter). With idle priority disabled,
    // the drained queue uses one sidebar-ordered pass across all projects.
    // The separate opt-in to put starred idle tasks before unread still wins.
    let tiers: &[(bool, Option<bool>)] = if starred_idle_first {
        &[
            (true, Some(true)),
            (false, Some(true)),
            (true, Some(false)),
            (false, Some(false)),
        ]
    } else if prefer_starred_when_nothing_unread {
        &[
            (true, Some(true)),
            (true, Some(false)),
            (false, Some(true)),
            (false, Some(false)),
        ]
    } else {
        &[(true, Some(true)), (true, Some(false)), (false, None)]
    };
    for &(attention, want) in tiers {
        let target = if attention {
            next_unread_completion(
                sessions,
                unseen_completions,
                boss_states,
                rows,
                selected_session,
                pending_activation,
                dormant,
                excluded,
                want.map(|want| (&starred, want)),
            )
        } else {
            next_idle_session(
                sessions,
                rows,
                selected_session,
                pending_activation,
                dormant,
                excluded,
                idle_excluded,
                want.map(|want| (&starred, want)),
            )
            .map(UnreadTarget::Session)
        };
        if target.is_some() {
            return target;
        }
    }
    None
}

/// The next non-busy session at-or-below `start_row` in the sidebar's
/// displayed order, wrapping to the top — the shared walk behind the idle
/// rotation and ⌘⇧D's park-and-jump chain. The selected or
/// pending-activation session is never a candidate, `dormant` sessions are
/// never candidates either, and `excluded`/`also_excluded` are both
/// honored — the ⌘⇧D chain skips the sessions it has shown and ⌘D's sweep
/// skips the ones it has.
pub(super) fn next_non_busy_session(
    sessions: &[AgentSession],
    rows: &[sidebar::SidebarRow],
    selected_session: Option<Uuid>,
    pending_activation: Option<Uuid>,
    start_row: usize,
    dormant: &HashSet<Uuid>,
    excluded: Option<&HashSet<Uuid>>,
    also_excluded: Option<&HashSet<Uuid>>,
    starred_tier: Option<(&HashSet<Uuid>, bool)>,
) -> Option<Uuid> {
    let by_id = sessions
        .iter()
        .map(|session| (session.id, session))
        .collect::<HashMap<_, _>>();
    sidebar::next_sidebar_session_in_rows(rows, start_row, |session_id| {
        Some(session_id) != selected_session
            && Some(session_id) != pending_activation
            && !dormant.contains(&session_id)
            && excluded.map_or(true, |excluded| !excluded.contains(&session_id))
            && also_excluded.map_or(true, |also_excluded| !also_excluded.contains(&session_id))
            && by_id.get(&session_id).is_some_and(|session| {
                !session.is_busy()
                    && starred_tier
                        .is_none_or(|(starred, want)| starred.contains(&session.project_id) == want)
            })
    })
}

/// The drained-queue landing for the unread jumps: when nothing is unread a
/// press cycles through the non-busy sessions instead of dead-ending on the
/// New task page. A selected session that is itself in the rotation
/// continues the walk below its row — wrapping to the top — while anything
/// else enters at the topmost non-busy row: sidebar order is the importance
/// order, so a drained queue restarts at the most important task.
pub(super) fn next_idle_session(
    sessions: &[AgentSession],
    rows: &[sidebar::SidebarRow],
    selected_session: Option<Uuid>,
    pending_activation: Option<Uuid>,
    dormant: &HashSet<Uuid>,
    excluded: Option<&HashSet<Uuid>>,
    also_excluded: Option<&HashSet<Uuid>>,
    starred_tier: Option<(&HashSet<Uuid>, bool)>,
) -> Option<Uuid> {
    let start = selected_session
        .filter(|session_id| {
            sessions
                .iter()
                .any(|session| session.id == *session_id && !session.is_busy())
        })
        .and_then(|session_id| sidebar::sidebar_session_row_index(rows, session_id))
        .map_or(0, |index| index + 1);
    next_non_busy_session(
        sessions,
        rows,
        selected_session,
        pending_activation,
        start,
        dormant,
        excluded,
        also_excluded,
        starred_tier,
    )
}

/// Summon-card employees a selected boss chat keeps hydrated and pinned —
/// see [`Waku::summon_card_employees`].
const SUMMON_CARD_LIVE_LIMIT: usize = 12;

/// Fingerprint of the `boss_summon` markers [`Waku::summon_card_employees`]
/// scans — the card payloads in transcript order, so a stream commit that
/// touches anything else leaves the cache warm.
fn summon_card_fingerprint(session: &AgentSession) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = transcript::mix_uuid(transcript::EMPTY_TRANSCRIPT_FINGERPRINT, session.id);
    for block in &session.transcript_blocks {
        for activity in &block.activities {
            if activity.tool_name.as_deref() == Some(crate::model::BOSS_SUMMON_TOOL_NAME) {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                activity.arguments.hash(&mut hasher);
                hash = transcript::mix(hash, hasher.finish());
            }
        }
    }
    hash
}

impl Waku {
    pub(crate) fn open_task_from_notification(
        &mut self,
        session_id: Uuid,
        report: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        self.select_session(session_id, cx);
        if let Some(id) = report
            && self.state.selected_session == Some(session_id)
            && let Some(key) = self.transcript_boss_chat_key()
        {
            // Original appearances share their event ID. The existing reply
            // jump also loads older pages if the result is outside the window.
            let target = waku_protocol::boss_chat::ReplyTarget { event_id: id, appearance_id: id };
            self.jump_to_boss_reply_source(key, target, cx);
        }
    }

    /// Employee sessions the selected transcript's `boss_summon` markers
    /// reference — the summon cards stream their live status and latest
    /// line, so these details stay hydrated and pinned while the boss chat
    /// is on screen. Capped to the most recent [`SUMMON_CARD_LIVE_LIMIT`]
    /// employees: a long-running chat names a new one per job, and
    /// rehydrating all of them after the resident window evicted their
    /// transcripts made every return to the chat a burst of full-session
    /// transfers. Cards past the cap still render — the marker carries the
    /// employee's identity and the skeleton keeps its status — they just
    /// lose the streamed commentary until the session is opened itself.
    pub(super) fn summon_card_employees(&self) -> Vec<Uuid> {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| Some(session.id) == self.state.selected_session)
        else {
            return Vec::new();
        };
        let fingerprint = summon_card_fingerprint(session);
        if let Some((cached, ids)) = &*self.summon_card_cache.borrow()
            && *cached == fingerprint
        {
            return ids.clone();
        }
        let mut seen = HashSet::new();
        let mut ids: Vec<Uuid> = session
            .transcript_blocks
            .iter()
            .flat_map(|block| &block.activities)
            .filter_map(transcript_view::boss_summon_session_id)
            .filter(|id| seen.insert(*id))
            .collect();
        ids.drain(..ids.len().saturating_sub(SUMMON_CARD_LIVE_LIMIT));
        *self.summon_card_cache.borrow_mut() = Some((fingerprint, ids.clone()));
        ids
    }

    /// Whether a "Sent by agent" chip's source task can still be opened: it
    /// exists and isn't archived. Deleted tasks are gone from `sessions`, and
    /// an archived one stays put — tapping the chip is provenance, not intent
    /// to bring the task back, so it skips the unarchive-on-activation path.
    pub(super) fn sent_by_task_openable(&self, task_id: Uuid) -> bool {
        self.state
            .sessions
            .iter()
            .any(|session| session.id == task_id && session.archived_at.is_none())
    }

    pub(super) fn open_sent_by_task(&mut self, task_id: Uuid, cx: &mut Context<Self>) {
        if self.sent_by_task_openable(task_id) {
            self.select_session(task_id, cx);
        }
    }

    pub(super) fn select_project(&mut self, project_id: Uuid, cx: &mut Context<Self>) {
        self.state.selected_project = Some(project_id);
        if self
            .state
            .projects
            .iter()
            .any(|project| project.id == project_id && project.is_projectless())
        {
            // "No project" names a destination, not a workspace: the pick
            // provisions a fresh scratch directory. The row's pending draft
            // and any text filed under it move onto the new project rather
            // than resurrecting a finished task's directory.
            let draft_id = self
                .state
                .sessions
                .iter()
                .find(|session| {
                    session.project_id == project_id
                        && !session.has_started()
                        && !session.is_side_chat()
                        && !self.session_is_boss_managed(session)
                })
                .map(|session| session.id);
            self.create_projectless_session_inner(
                draft_id,
                Some(crate::persistence::ComposerDraftKey::NewSession(project_id)),
                false,
                cx,
            );
            return;
        }
        self.create_session_for(project_id, self.state.last_provider, cx);
    }

    /// The project "Focus project…" pinned the sidebar to, if it is still in
    /// the catalog — re-validated on read so a removed project can never
    /// hold the filter.
    pub(super) fn focused_project_id(&self) -> Option<Uuid> {
        self.focused_project
            .filter(|id| self.state.projects.iter().any(|project| project.id == *id))
    }

    /// "Focus project…": the sidebar filters to the project's tasks, ⌘D and
    /// the palette's task results stay inside it, and new tasks default to
    /// it until the banner or "Unfocus project" clears it.
    pub(super) fn focus_project(&mut self, project_id: Uuid, cx: &mut Context<Self>) {
        if self.focused_project != Some(project_id) {
            self.focused_project = Some(project_id);
            self.sidebar_rows_fingerprint.set(None);
            cx.notify();
        }
    }

    pub(super) fn unfocus_project(&mut self, cx: &mut Context<Self>) {
        if self.focused_project.take().is_some() {
            self.sidebar_rows_fingerprint.set(None);
            cx.notify();
        }
    }

    pub(super) fn select_session(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        // A selection change ends any group-local Option engagement — the
        // pointer or keypress that selected already got its effect, and no
        // modifier state should outlive the row it armed on.
        self.sidebar_group_alt.set(None);
        self.navigate_to_session(session_id, SessionActivationTransition::Visit, cx);
    }

    fn refresh_codex_history(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        use waku_protocol::provider_session::CodexHistoryRefresh;
        let Some(baseline) = self
            .state
            .sessions
            .iter()
            .find(|s| s.id == session_id)
            .and_then(CodexHistoryRefresh::capture)
        else {
            return;
        };
        if self.submission_preparations.contains(&session_id)
            || !self
                .session_hydrations
                .provider_refreshes
                .insert(session_id)
        {
            return;
        }
        let Some(daemon) = self.daemon_for_session(session_id) else {
            self.session_hydrations
                .provider_refreshes
                .remove(&session_id);
            return;
        };
        let progress_id = std::rc::Rc::new(std::cell::Cell::new(None));
        let progress = cx.spawn({
            let progress_id = progress_id.clone();
            async move |waku, cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let _ = waku.update(cx, |waku, cx| {
                    if waku.state.selected_session == Some(session_id) && waku.toast.is_none() {
                        progress_id.set(Some(waku.show_progress_toast(
                            tr!("session.refreshing_codex_history"),
                            Duration::from_secs(5),
                        )));
                        cx.notify();
                    }
                });
            }
        });
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    daemon.client().request(
                        session_id,
                        Uuid::nil(),
                        waku_client::Command::RefreshSessionHistory { windowed: true },
                    )
                })
                .await;
            drop(progress);
            let _ = waku.update(cx, |waku, cx| {
                if let Some(id) = progress_id.get() {
                    waku.dismiss_operation_toast(Some(id));
                    cx.notify();
                }
                waku.session_hydrations
                    .provider_refreshes
                    .remove(&session_id);
                match result {
                    Ok(waku_client::ResponsePayload::Ack) => {
                        if waku.transcript_views.contains_key(&session_id) {
                            waku.extend_window_after_provider_refresh(session_id, cx);
                        } else if waku
                            .state
                            .sessions
                            .iter()
                            .find(|s| s.id == session_id)
                            .is_some_and(|session| baseline.still_current(session))
                        {
                            // The suffix is already durable. Establish a page for
                            // a task previously held entirely in memory.
                            waku.stale_task_details.insert(session_id);
                            waku.ensure_session_loaded(session_id, cx);
                        }
                    }
                    Err(error) => {
                        eprintln!("could not refresh Codex task {session_id}: {error}");
                        if waku.state.selected_session == Some(session_id) {
                            waku.show_toast(tr!("errors.open_session", error = error));
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            });
        })
        .detach();
    }

    /// User navigation may keep the outgoing surface mounted briefly. Internal
    /// activations keep their synchronous contract for submission and panels.
    pub(super) fn navigate_to_session(
        &mut self,
        session_id: Uuid,
        transition: SessionActivationTransition,
        cx: &mut Context<Self>,
    ) {
        self.pending_session_activation = None;
        self.session_hydrations.oversized.remove(&session_id);
        let can_wait = self.state.selected_session != Some(session_id)
            && self.state.sessions.iter().any(|session| {
                session.id == session_id && session.side_chat_of.is_none() && !session.detail_loaded
            })
            && self
                .qa_window
                .as_ref()
                .is_none_or(|qa| qa.record.session_id == session_id);
        // Leave the Boss chat at once and let the destination own its load.
        let hold_outgoing = can_wait
            && !(self.session_surface_active()
                && self.live_deliverable_page().is_none()
                && self.boss_chat_key().is_some());
        if !hold_outgoing {
            self.request_session_activation(session_id, transition, cx);
            return;
        }
        // Replace the landing progress with feedback for the requested task
        // immediately. The landing monitor continues to update its own task.
        if self
            .selected_session()
            .is_some_and(|session| self.session_is_landing(session))
        {
            self.activate_navigation_destination(session_id, transition, true, cx);
            return;
        }
        let requested_at = Instant::now();
        self.pending_session_activation = Some(PendingSessionActivation {
            session_id,
            deferred: Some((transition, requested_at)),
            show_loading: false,
        });
        self.ensure_session_loaded(session_id, cx);
        cx.spawn(async move |waku, cx| {
            cx.background_executor()
                .timer(SESSION_NAVIGATION_WAIT)
                .await;
            let _ = waku.update(cx, |waku, cx| {
                waku.finish_deferred_session_activation(session_id, Some(requested_at), cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_deferred_session_activation(
        &mut self,
        session_id: Uuid,
        expired_request: Option<Instant>,
        cx: &mut Context<Self>,
    ) -> bool {
        let detail_loaded = self
            .state
            .sessions
            .iter()
            .any(|session| session.id == session_id && session.detail_loaded);
        let Some(transition) = self.pending_session_activation.and_then(|pending| {
            pending.deferred_transition(session_id, detail_loaded, expired_request)
        }) else {
            return false;
        };
        self.activate_navigation_destination(session_id, transition, expired_request.is_some(), cx);
        true
    }

    fn activate_navigation_destination(
        &mut self,
        session_id: Uuid,
        transition: SessionActivationTransition,
        show_loading: bool,
        cx: &mut Context<Self>,
    ) {
        self.pending_session_activation = None;
        self.request_session_activation(session_id, transition, cx);
        if let Some(pending) = self.pending_session_activation.as_mut()
            && pending.session_id == session_id
        {
            pending.show_loading = show_loading;
        }
        cx.notify();
    }

    pub(super) fn request_session_activation(
        &mut self,
        session_id: Uuid,
        transition: SessionActivationTransition,
        cx: &mut Context<Self>,
    ) {
        if self
            .qa_window
            .as_ref()
            .is_some_and(|qa| qa.record.session_id != session_id)
        {
            return;
        }
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        // A side chat is panel content, not a selection: opening one selects
        // its parent and reveals the chat's tab.
        if let Some(parent_id) = session.side_chat_of {
            if self.state.selected_session != Some(parent_id) {
                self.request_session_activation(parent_id, transition, cx);
            }
            self.open_right_panel_surface(RightPanelSurface::SideChat(session_id), cx);
            return;
        }
        // Archived tasks stay reachable through explicit activation paths like
        // notification clicks; opening one is intent to bring it back. An
        // employee's task is a boss record, not the user's own — a visit
        // from history or search is inspection, so its flag stays put and
        // the top bar marks the session Archived. Archived Boss tasks stay archived too.
        let visit_restores = !matches!(transition, SessionActivationTransition::Inspect)
            && self
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id && session.archived_at.is_some())
                .is_some_and(|session| {
                    !self.session_is_employee(session)
                        && !self.boss_ui.request_sessions.contains(&session.id)
                        && !self.session_is_retired_boss_chat(session)
                });
        if visit_restores {
            self.unarchive_session(session_id, false, cx);
        }
        // Opening a dormant task does not wake it: selection is browsing,
        // not use — the Dormant group holds it until a prompt's `updated_at`
        // bump overtakes `dormant_at`. Explicit restores (the context menu,
        // ⌥-click) still go through `restore_dormant_sessions`.
        self.fold_terminals_group_for_navigation();
        // Dormant containers stay put — the reveal only makes the selected
        // row exist inside them.
        self.reveal_landed_or_dormant_sidebar_session(session_id, cx);
        self.pending_session_activation = None;
        self.finish_session_activation(session_id, transition, cx);
    }

    fn finish_session_activation(
        &mut self,
        session_id: Uuid,
        transition: SessionActivationTransition,
        cx: &mut Context<Self>,
    ) {
        let target = session_id;
        match transition {
            SessionActivationTransition::Visit
            | SessionActivationTransition::Handoff
            | SessionActivationTransition::Inspect => {
                let current = self.navigation_location();
                self.session_navigation
                    .visit(current, NavigationLocation::Task(target));
            }
            SessionActivationTransition::Silent => {}
            SessionActivationTransition::Back { from } => {
                if self.navigation_location() != Some(from)
                    || self.session_navigation.back_target()
                        != Some(NavigationLocation::Task(session_id))
                {
                    return;
                }
                let _ = self.session_navigation.go_back(from);
            }
            SessionActivationTransition::Forward { from } => {
                if self.navigation_location() != Some(from)
                    || self.session_navigation.forward_target()
                        != Some(NavigationLocation::Task(session_id))
                {
                    return;
                }
                let _ = self.session_navigation.go_forward(from);
            }
        }
        self.activate_session(target, cx);
        // A deep link's prompt rides the activation so it also lands on a
        // draft whose projectless workspace was still provisioning.
        self.apply_deep_link_prompt(cx);
    }

    /// A retained transcript can render during refresh, but controls must wait
    /// for authoritative permissions and provider settings.
    pub(super) fn session_detail_is_ready(&self, session: &AgentSession) -> bool {
        session.detail_loaded
            && !(self.stale_task_details.contains(&session.id)
                && (self.session_hydrations.contains(session.id)
                    || self.session_hydrations.oversized.contains(&session.id)))
    }

    /// Queue detail reads off the UI thread. The selected task overtakes
    /// background warmup and the queue bounds concurrent transcript loads.
    pub(super) fn ensure_session_loaded(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        if self.state.sessions.iter().any(|session| {
            session.id == session_id
                && (!session.detail_loaded || self.stale_task_details.contains(&session_id))
        }) {
            self.session_hydrations.enqueue(session_id);
            self.start_pending_session_hydrations(cx);
        }
    }

    fn start_pending_session_hydrations(&mut self, cx: &mut Context<Self>) {
        let visible = self
            .pending_session_activation
            .map(|pending| pending.session_id)
            .or(self.state.selected_session);
        while let Some(session_id) = self.session_hydrations.next(visible) {
            if !self.state.sessions.iter().any(|session| {
                session.id == session_id
                    && (!session.detail_loaded || self.stale_task_details.contains(&session_id))
            }) {
                self.session_hydrations.complete(session_id);
                continue;
            }
            let Some(daemon) = self.daemon_for_session(session_id) else {
                self.retry_session_hydration(session_id, cx);
                if let waku_client::DaemonKey::Remote(host) = self.daemons.session_owner(session_id)
                {
                    self.use_remote_host(host, cx);
                }
                continue;
            };
            let client = daemon.client();
            // Only an entry anchor can identify a position in a cold page.
            let landing = self.saved_transcript_landing(session_id);
            let recovering = self
                .runtime_attach_misses
                .get(&session_id)
                .is_some_and(|misses| *misses >= super::runtime::MAX_RUNTIME_ATTACH_MISSES);
            // Boss appearance IDs belong to its event stream, not the task index.
            let boss_chat = self.state.sessions.iter().any(|session| {
                session.id == session_id && self.boss_chat_key_for(session).is_some()
            });
            let anchor = match landing {
                Some(TranscriptLanding::EntryPosition { entry_id, .. })
                    if !recovering && !boss_chat =>
                {
                    Some(entry_id)
                }
                _ => None,
            };
            // Private, employee and terminal sessions have separate ownership
            // and submission paths. Ordinary tasks always use the index.
            let windowed = self.state.sessions.iter().any(|session| {
                session.id == session_id
                    && (!session.boss_managed || self.boss_chat_key_for(session).is_some())
                    && !session.incognito
                    && !session.uses_antigravity_terminal()
            });
            let preload = (windowed && anchor.is_none())
                .then(|| self.transcript_preloads.take(session_id))
                .flatten();
            let store = self.store.clone();
            cx.spawn(async move |waku, cx| {
                let cached = match preload {
                    Some(read) => read.await,
                    None => None,
                };
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        if windowed {
                            let anchored = anchor.map(|entry_id| {
                                super::transcript_preload::read_window_around_entry(
                                    &client, session_id, entry_id,
                                )
                            });
                            let (session, interrupted, view) =
                                open_transcript_page(session_id, anchored, || {
                                    super::transcript_preload::read_latest_window(
                                        &client, session_id, cached,
                                    )
                                })?;
                            let keep_view = view.entry_count != 0 || session.has_started();
                            return Ok((session, interrupted, keep_view.then_some(view)));
                        }
                        let mut session =
                            store.load_session_detail(session_id)?.ok_or_else(|| {
                                std::io::Error::new(
                                    std::io::ErrorKind::NotFound,
                                    "the task no longer exists",
                                )
                            })?;
                        session.migrate_legacy_state();
                        let interrupted_turn = settle_idle_session_detail(&mut session);
                        Ok::<_, std::io::Error>((session, interrupted_turn, None))
                    })
                    .await;
                let _ = waku.update(cx, |waku, cx| {
                    if waku.state.selected_session == Some(session_id)
                        && let Some(started) = waku.session_hydrations.since(session_id)
                    {
                        eprintln!("transcript open: load_ms={}", started.elapsed().as_millis(),);
                    }
                    match result {
                        Ok((mut session, interrupted_turn, view)) => {
                            waku.session_hydrations.complete(session_id);
                            if waku.sidebar_intents.task_removed(session_id) {
                                waku.start_pending_session_hydrations(cx);
                                return;
                            }
                            waku.pending_task_metadata.observe_raw(&session);
                            waku.sidebar_intents.observe_task(&mut session);
                            waku.pending_task_metadata.overlay(&mut session);
                            waku.trim_resident_transcripts();
                            let refreshing = waku.stale_task_details.contains(&session_id);
                            let retained_detail = refreshing
                                && waku.state.sessions.iter().any(|session| {
                                    session.id == session_id && session.detail_loaded
                                });
                            let previous_rows = retained_detail
                                .then(|| waku.snapshot_selected_transcript_rows(session_id))
                                .flatten();
                            let refresh_anchor = previous_rows.as_deref().and_then(|rows| {
                                let offset = waku.active_transcript_rows().logical_scroll_top();
                                let row = *rows.get(offset.item_ix)?;
                                let existing =
                                    waku.state.sessions.iter().find(|s| s.id == session_id)?;
                                let row = super::transcript::transcript_row_after_refresh(
                                    row, existing, &session,
                                )?;
                                Some((row, offset.offset_in_item))
                            });
                            let applied = if let Some(existing) = waku
                                .state
                                .sessions
                                .iter_mut()
                                .find(|existing| existing.id == session_id)
                            {
                                let window_configuration = (view.is_some()
                                    && session.metadata_revision >= existing.metadata_revision)
                                    .then(|| {
                                        use waku_protocol::task_metadata::{
                                            TaskMetadataEdit, TaskMetadataField,
                                        };
                                        TaskMetadataEdit::capture(
                                            TaskMetadataField::Configuration,
                                            &session,
                                        )
                                    });
                                let merged = if view.is_some()
                                    && existing.history_generation > session.history_generation
                                {
                                    false
                                } else {
                                    super::runtime::merge_hydrated_session(
                                        existing, session, refreshing,
                                    )
                                };
                                if merged {
                                    if let Some(configuration) = window_configuration {
                                        configuration.apply(existing);
                                    }
                                    if let Some(view) = view {
                                        waku.transcript_views.insert(session_id, view);
                                    } else {
                                        waku.transcript_views.remove(&session_id);
                                    }
                                }
                                waku.pending_task_metadata.overlay(existing);
                                merged
                            } else {
                                false
                            };
                            if applied
                                && waku.state.sessions.iter().any(|session| {
                                    session.id == session_id && !session.status.is_busy()
                                })
                            {
                                waku.stale_task_details.remove(&session_id);
                            }
                            if applied
                                && let Some(turn_count) = interrupted_turn
                                && let Some(session) = waku
                                    .state
                                    .sessions
                                    .iter()
                                    .find(|session| session.id == session_id)
                                && let Some(identity) =
                                    waku_protocol::TurnCheckpointIdentity::for_turn(
                                        session, turn_count,
                                    )
                                && let Some(project_path) = waku
                                    .workspace_path_for_session(session)
                                    .map(Path::to_path_buf)
                            {
                                waku.pending_checkpoint_captures
                                    .push(PendingCheckpointCapture {
                                        session_id,
                                        identity,
                                        turn_count,
                                        project_path,
                                        untouched: false,
                                    });
                                waku.start_pending_checkpoint_captures(cx);
                            }
                            {
                                if applied && let Some(previous_rows) = previous_rows.as_deref() {
                                    // Refresh the visible data without replaying the navigation landing:
                                    // the reader may have scrolled since the request began.
                                    waku.splice_transcript_rows_after_visibility_change(
                                        previous_rows,
                                    );
                                    // A refresh can change text without changing row identities.
                                    waku.remeasure_transcript_rows(0..waku.transcript_row_count());
                                    if let Some((row, offset_in_item)) = refresh_anchor
                                        && let Some(item_ix) = waku
                                            .transcript_row_kinds
                                            .borrow()
                                            .iter()
                                            .position(|candidate| *candidate == row)
                                    {
                                        waku.active_transcript_rows().scroll_to(ListOffset {
                                            item_ix,
                                            offset_in_item,
                                        });
                                    }
                                    if waku.big_picture.rush_session_id().is_none() {
                                        waku.store_transcript_scroll_position();
                                        waku.transcript_landing = Some((
                                            session_id,
                                            waku.saved_transcript_landing(session_id)
                                                .unwrap_or(TranscriptLanding::Tail),
                                        ));
                                    }
                                }
                                if applied
                                    && previous_rows.is_none()
                                    && waku.big_picture.rush_session_id() == Some(session_id)
                                {
                                    waku.reset_transcript_rows(waku.transcript_row_count());
                                    waku.reapply_transcript_landing(session_id, cx);
                                }
                                waku.finish_selected_session_hydration(
                                    session_id,
                                    applied && previous_rows.is_none(),
                                    cx,
                                );
                            }
                            if waku.pending_queue_drains.contains(&session_id) {
                                waku.pending_queue_drains.retain(|id| *id != session_id);
                                waku.drain_queued_message(session_id, cx);
                            }
                            if matches!(
                                waku.pending_runtime_resumes.get(&session_id),
                                Some(super::runtime::RuntimeResume::Loading(_))
                            ) && !waku
                                .state
                                .sessions
                                .iter()
                                .any(|s| s.id == session_id && s.is_busy())
                            {
                                waku.pending_runtime_resumes.remove(&session_id);
                                waku.runtime_attach_misses.remove(&session_id);
                            }
                            if waku.state.sessions.iter().any(|session| {
                                session.id == session_id
                                    && (session.status.is_busy()
                                        || waku.pending_session_cancels.contains(&session_id)
                                        || waku.state.selected_session == Some(session_id))
                            }) {
                                waku.start_runtime_attachment(session_id, cx);
                            }
                        }
                        Err(error) => {
                            if error.kind() == std::io::ErrorKind::FileTooLarge {
                                // The same read cannot succeed on a timer. Keep the
                                // catalog row and let a later selection try again.
                                waku.session_hydrations.complete(session_id);
                                waku.session_hydrations.oversized.insert(session_id);
                                if waku.pending_runtime_resumes.remove(&session_id).is_some() {
                                    waku.runtime_attach_misses.remove(&session_id);
                                    waku.interrupt_orphaned_runtime(session_id, cx);
                                }
                                let opening = waku
                                    .pending_session_activation
                                    .is_some_and(|pending| pending.session_id == session_id);
                                if opening {
                                    waku.pending_session_activation = None;
                                }
                                if opening || waku.state.selected_session == Some(session_id) {
                                    waku.show_toast(tr!("errors.open_session", error = error));
                                }
                            } else if error.kind() == std::io::ErrorKind::NotFound {
                                // The owning daemon answered without the row:
                                // the task is gone, not still loading — a retry
                                // loop would hold the facade open forever.
                                eprintln!("hydrating removed task {session_id}; dropping the row");
                                waku.session_hydrations.complete(session_id);
                                if waku.state.selected_session == Some(session_id) {
                                    waku.show_toast(tr!("errors.open_session", error = error));
                                }
                                waku.remove_session_inner(session_id, None, false, cx);
                            } else {
                                eprintln!("could not hydrate task {session_id}; retrying: {error}");
                                waku.retry_session_hydration(session_id, cx);
                            }
                        }
                    }
                    waku.start_pending_session_hydrations(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn retry_session_hydration(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        let delay = self.session_hydrations.retry(session_id);
        cx.spawn(async move |waku, cx| {
            cx.background_executor().timer(delay).await;
            let _ = waku.update(cx, |waku, cx| {
                waku.session_hydrations.retrying.remove(&session_id);
                if waku
                    .state
                    .sessions
                    .iter()
                    .any(|session| session.id == session_id && !session.detail_loaded)
                {
                    waku.session_hydrations.enqueue(session_id);
                } else {
                    // A live snapshot or removal overtook the failed read.
                    waku.session_hydrations.complete(session_id);
                }
                waku.start_pending_session_hydrations(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_selected_session_hydration(
        &mut self,
        session_id: Uuid,
        detail_arrived: bool,
        cx: &mut Context<Self>,
    ) {
        if self.finish_deferred_session_activation(session_id, None, cx) {
            return;
        }
        if self.state.selected_session != Some(session_id)
            || !self
                .selected_session()
                .is_some_and(|session| session.detail_loaded)
        {
            return;
        }
        let landing_pending = self
            .pending_session_activation
            .is_some_and(|pending| pending.session_id == session_id);
        let mut attention = matches!(self.transcript_landing,
            Some((id, TranscriptLanding::LastTurn)) if id == session_id);
        if landing_pending {
            self.pending_session_activation = None;
            self.remember_selected_session_options();
            attention |= self.record_selected_session_attention(false);
            self.complete_deliverable_activation(session_id, cx);
            self.apply_deep_link_prompt(cx);
        }
        // Selection already reset the departing view and restored this draft.
        // A data arrival must preserve typing, annotations and an open paste editor.
        if detail_arrived && self.big_picture.rush_session_id().is_none() {
            self.reset_transcript_rows(self.transcript_row_count());
            // The loading view cannot scroll. Re-apply even a saved Position
            // that set `transcript_is_scrolled` before any rows existed.
            self.apply_transcript_landing(attention, cx);
        }
        for employee_id in self.summon_card_employees() {
            self.ensure_session_loaded(employee_id, cx);
        }
        self.refresh_codex_history(session_id, cx);
        self.refresh_composer_sources(cx);
        self.maybe_voice_brief(session_id, cx);
    }

    fn remember_selected_session_options(&mut self) {
        if let Some((
            project_id,
            provider,
            auto_route,
            environment,
            model,
            reasoning_effort,
            service_tier,
            context_window,
        )) = self
            .selected_session()
            .filter(|session| session.detail_loaded && updates_new_task_defaults(session))
            .map(|session| {
                (
                    session.project_id,
                    session.provider,
                    // A started session that came through Auto clears its draft
                    // flag when the decision lands; its route record still
                    // counts as the last-used Auto pick.
                    session.auto_route || session.route_decision.is_some(),
                    session.environment(),
                    session.model.clone(),
                    session.reasoning_effort.clone(),
                    session.service_tier.clone(),
                    session.context_window.clone(),
                )
            })
        {
            self.state.selected_project = Some(project_id);
            self.state.last_provider = provider;
            self.state.last_auto_route = auto_route;
            self.state.last_environment = environment;
            self.state.last_model = model;
            self.state.last_reasoning_effort = reasoning_effort;
            self.state.last_service_tier = service_tier;
            self.state.last_context_window = context_window;
        }
    }

    fn visible_task_read_sessions(&self, window: &Window) -> [Option<Uuid>; 2] {
        if !window.is_window_active() || self.settings_page.is_some() || self.weekly.dialog.is_some() {
            return [None, None];
        }
        if let Some(id) = self.big_picture.rush_session_id() {
            return [Some(id), None];
        }
        if self.big_picture_open() {
            return [None, None];
        }
        let main = (self.main_screen(self.live_deliverable_page().is_some())
            == render::MainScreen::Session)
            .then_some(self.state.selected_session)
            .flatten();
        [main, self.visible_side_chat_id()]
    }

    pub(super) fn sync_task_read_visits(&mut self, window: &Window, cx: &mut Context<Self>) {
        let delay = self.state.task_read_delay;
        let handle = window.window_handle();
        for (slot, visible) in self
            .visible_task_read_sessions(window)
            .into_iter()
            .enumerate()
        {
            let visit = visible.and_then(|id| {
                let session = self
                    .state
                    .sessions
                    .iter()
                    .find(|session| session.id == id && session.detail_loaded)?;
                Some((id, delay, Self::viewable_task_completion(session)))
            });
            if self.task_read_visits[slot]
                .as_ref()
                .map(|(id, delay, turn, _)| (*id, *delay, *turn))
                == visit
            {
                continue;
            }
            self.task_read_visits[slot] = visit.map(|(id, delay, turn)| {
                let task = cx.spawn(async move |waku, cx| {
                    cx.background_executor().timer(delay.duration()).await;
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = waku.update(cx, |waku, cx| {
                            if waku.visible_task_read_sessions(window)[slot] == Some(id)
                                && waku.state.task_read_delay == delay
                                && waku.state.sessions.iter().any(|session| {
                                    session.id == id
                                        && session.detail_loaded
                                        && Self::viewable_task_completion(session) == turn
                                })
                            {
                                waku.weekly.view(id);
                                waku.clear_task_unread(id, cx);
                            }
                        });
                    });
                });
                (id, delay, turn, task)
            });
        }
    }

    pub(super) fn clear_task_unread(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.mark_employee_viewed_for_session(id, cx);
        let has_unseen_reply = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == id)
            .is_some_and(|session| {
                session.task_completion.is_some()
                    && Self::viewable_task_completion(session).is_none()
            });
        if has_unseen_reply {
            return;
        }
        let queued = self.queue_task_completion_read(id, true, true, cx);
        if self.state.unseen_completions.remove(&id).is_some() || queued {
            if let Err(error) = self.store.defer_app_state(&self.state) {
                eprintln!("could not save task read state: {error}");
            }
            cx.notify();
        }
    }

    fn viewable_task_completion(session: &AgentSession) -> Option<Uuid> {
        let completion = session.task_completion?;
        let index = session
            .turns
            .binary_search_by_key(&completion.turn_count, |turn| turn.turn_count)
            .ok()?;
        let turn = &session.turns[index];
        (turn.id == completion.turn_id
            && matches!(turn.status, TurnStatus::Completed | TurnStatus::Failed))
        .then_some(turn.id)
    }

    fn queue_task_completion_read(
        &mut self,
        id: Uuid,
        read: bool,
        require_detail: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self.state.sessions.iter().find(|session| session.id == id) else {
            return false;
        };
        if session.incognito || session.boss_managed || self.friend_sessions.contains_key(&id) {
            return false;
        }
        let turn_id = if session.task_completion.is_some() {
            if require_detail {
                Self::viewable_task_completion(session)
            } else {
                session.task_completion.map(|completion| completion.turn_id)
            }
        } else if self.state.unseen_completions.contains_key(&id) {
            session
                .latest_readable_completion()
                .map(|completion| completion.turn_id)
        } else {
            None
        };
        let Some(turn_id) = turn_id else { return false };
        let pending = waku_client::persistence::PendingTaskCompletionRead { turn_id, read };
        let previous = self.state.pending_task_completion_reads.get(&id).copied();
        if previous == Some(pending)
            || (previous.is_none() && read && session.seen_task_completion == Some(turn_id))
        {
            return false;
        }
        self.state.pending_task_completion_reads.insert(id, pending);
        self.send_task_completion_read(id, cx);
        true
    }

    pub(super) fn send_task_completion_read(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(change) = self.state.pending_task_completion_reads.get(&id).copied() else {
            return;
        };
        let Some(daemon) = self
            .daemon_for_session(id)
            .filter(|daemon| daemon.is_connected())
        else {
            return;
        };
        if !self.task_completion_read_writes.insert(id) {
            return;
        }
        let client = daemon.client();
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.request(
                        id,
                        Uuid::nil(),
                        waku_client::Command::SetTaskCompletionRead {
                            turn_id: change.turn_id,
                            read: change.read,
                        },
                    )
                })
                .await;
            let _ = waku.update(cx, |waku, cx| {
                waku.task_completion_read_writes.remove(&id);
                if !matches!(result, Ok(waku_client::ResponsePayload::Ack)) {
                    return;
                }
                if waku.state.pending_task_completion_reads.get(&id) == Some(&change) {
                    waku.state.pending_task_completion_reads.remove(&id);
                    if let Err(error) = waku.store.defer_app_state(&waku.state) {
                        eprintln!("could not save task read acknowledgement: {error}");
                    }
                } else {
                    waku.send_task_completion_read(id, cx);
                }
            });
        })
        .detach();
    }

    fn record_selected_session_attention(&mut self, session_changed: bool) -> bool {
        let Some(session_id) = self.state.selected_session else {
            return false;
        };
        // Unread or waiting tasks land on the last turn.
        let had_unseen = self.state.unseen_completions.contains_key(&session_id);
        // ⌘⇧D's park signal: a chain departure re-stamps the session only
        // when it was unread on arrival or a turn settled while it was on
        // screen. A settle during the pending activation keeps its flag
        // across this landing; a different session's stint resets both.
        if had_unseen {
            self.unread_when_selected = Some(session_id);
        } else if session_changed {
            self.unread_when_selected = None;
        }
        if session_changed && self.turn_settled_while_visible != Some(session_id) {
            self.turn_settled_while_visible = None;
        }
        let attention = had_unseen
            || self.state.sessions.iter().any(|session| {
                session.id == session_id && session.status == SessionStatus::Waiting
            });
        // Archive reads this stamp to pick the viewed task's landing: a
        // visit that began on fresh attention keeps draining that queue,
        // while a revisit hands off to the sidebar neighbor instead.
        if attention {
            self.attention_when_selected = Some(session_id);
        } else if session_changed {
            self.attention_when_selected = None;
        }
        if had_unseen {
            self.transcript_new_content_dot = self
                .selected_session()
                .and_then(|session| {
                    session
                        .messages
                        .iter()
                        .rev()
                        .find(|message| message.role == MessageRole::Assistant)
                })
                .map(|message| NewContentDot {
                    message_id: message.id,
                    armed_at: Instant::now(),
                    fade_started: None,
                });
        } else if session_changed {
            self.transcript_new_content_dot = None;
        }
        attention
    }

    fn activate_session(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        if self.big_picture.rush_session_id().is_some() {
            self.dismiss_big_picture(cx);
        }
        self.transcript_preloads.cancel_hover();
        let session_changed = self.state.selected_session != Some(session_id);
        if session_changed {
            self.capture_and_save_current_composer_draft(cx);
            self.store_transcript_scroll_position();
            // A picker raised over the surface this activation replaces
            // lost the session its commit guards key off — close it rather
            // than let a stale commit target the new surface.
            if let Some(previous_focus) = self.project_switcher.dismiss() {
                let window_handle = self.window_handle;
                let _ = window_handle.update(cx, move |_, window, cx| {
                    window.focus(&previous_focus, cx);
                });
            }
        }
        if !session_changed && self.boss_chat_key().is_some() {
            self.store_transcript_scroll_position();
        }
        self.state.selected_session = Some(session_id);
        if session_changed && self.boss_chat_key().is_some() {
            self.index_boss_chat_rows();
        }
        self.remember_transcript_visit(session_id);
        let detail_loaded = self
            .selected_session()
            .is_some_and(|session| session.detail_loaded);
        self.pending_session_activation = (!detail_loaded).then_some(PendingSessionActivation {
            session_id,
            deferred: None,
            show_loading: false,
        });
        // The scratchpad's mic follows the visible chat — the outgoing
        // session's dictation pauses here, not when its panel repaints.
        self.sync_voice_scratchpad_capture(cx);
        // A landing the ⌘⇧D chain aimed keeps its seen set; any other
        // activation ends the chain, so its sessions become ordinary
        // candidates again.
        if self.sweep_target.take() != Some(session_id) {
            self.sweep_visited.clear();
        }
        // Turns that settled off screen get their marker evals now that the
        // session is on it.
        self.drain_pending_status_marker_turns(session_id, cx);
        self.drain_pending_action_prediction_turns(session_id, cx);
        self.drain_pending_inbox_suggestions(session_id, cx);
        // Landing on a boss chat consents to whatever voice it was holding.
        if let Some(key) = self.boss_chat_key() {
            self.flush_pending_boss_speech_for(key, cx);
            // Every landing on a boss chat — sidebar click, project
            // switcher, open intent, history navigation — folds a
            // finished-employee list the user expanded back down, and puts
            // the Errands group itself away.
            let mut folds_changed = self.boss_ui.sidebar_idle_visible.remove(&key).is_some();
            folds_changed |= self
                .boss_ui
                .sidebar_errand_idle_visible
                .remove(&key)
                .is_some();
            folds_changed |= self
                .boss_ui
                .sidebar_employee_idle_visible
                .remove(&key)
                .is_some();
            folds_changed |= self.sidebar_collapsed_groups.insert(SidebarGroup::Errands);
            if folds_changed {
                self.sidebar_rows_fingerprint.set(None);
            }
        }
        // The summon cards in a boss transcript stream their employees'
        // status and latest line — hydrate those details now; the marker
        // scan is empty for every ordinary session.
        for employee_id in self.summon_card_employees() {
            self.ensure_session_loaded(employee_id, cx);
        }
        // Session selection and terminal selection are mutually exclusive —
        // the transcript takes the main area back from the terminal.
        self.selected_terminal = None;
        let attention = self.record_selected_session_attention(session_changed);
        self.task_switcher.record_access(session_id);
        if let Some(project_id) = self
            .selected_session()
            .filter(|session| session.has_started() && !session.incognito)
            .map(|session| session.project_id)
        {
            self.state.record_project_access(project_id);
        }

        // Picking a task hands the main area back to the transcript; the
        // Projects, Automations, and Inbox pages keep their state
        // for the next visit.
        self.projects_page = None;
        self.automations_page = false;
        self.boss_ui.page = None;
        self.automations_detail = None;
        self.notifications.open = false;
        if let Some(session) = self.selected_session() {
            self.state.selected_project = Some(session.project_id);
        }
        self.remember_selected_session_options();
        if self
            .selected_session()
            .is_some_and(|session| !session.has_started() && !self.session_is_boss_managed(session))
        {
            self.session_navigation.remember_new_task(session_id);
        }
        // The owner swap runs whether or not the session id changed — a
        // page may have been mounted over this same session, in which case
        // the page's strip is what needs parking.
        self.sync_right_panel_owner(cx);
        // The preview page and its armed boss command belong to the
        // activation that carried them in — a landing that is not re-arming
        // one drops both even on the same session: a history hop back to
        // the chat re-shows the transcript. The arm dies first so the
        // page's own unmount files its text under the deliverable's draft
        // key and hands the composer back to the unarmed surface.
        self.boss_ui.command_deliverable = None;
        let deliverable_page_dropped = self.unmount_deliverable_page(cx);
        if session_changed {
            if !deliverable_page_dropped {
                self.restore_selected_composer_draft(cx);
            }
            self.sync_user_input_answer(session_id, cx);
            self.restore_missing_worktree(session_id, cx);
            // An open Git panel follows the newly selected session's checkout.
            self.sync_git_panel_workspace(cx);
        } else {
            self.ensure_right_panel_terminals(cx);
        }
        // A deliverable row's own navigation re-arms its composer context and
        // opens its file preview once the boss chat it opened is on
        // screen — the click parks both behind this landing.
        if detail_loaded {
            self.complete_deliverable_activation(session_id, cx);
        }
        self.reset_visible_state();
        if session_changed {
            // Each materialized worktree has its own cache entry. A task that
            // finished while another session was selected could otherwise
            // retain the clean snapshot captured before its agent made edits.
            self.refresh_selected_branch_snapshot(cx);
        }
        self.refresh_composer_sources(cx);
        self.reset_transcript_rows(self.transcript_row_count());
        if detail_loaded {
            self.apply_transcript_landing(attention, cx);
        } else {
            // A search reveal needs real rows, and unread attention still
            // targets the last turn even though the skeleton has no turns.
            let saved = self.saved_transcript_landing(session_id);
            let landing = if attention && (self.boss_chat_key().is_none() || saved.is_none()) {
                TranscriptLanding::LastTurn
            } else {
                saved.unwrap_or(TranscriptLanding::Tail)
            };
            self.transcript_landing = Some((session_id, landing));
        }
        self.save();
        if let Some(session) = self.selected_session()
            && session.has_started()
        {
            // Reopen and focus the terminal for legacy Antigravity tasks.
            if session.uses_antigravity_terminal() {
                self.agy_last_visible.insert(session_id, Instant::now());
                self.ensure_agy_terminal(session_id, cx);
                if let Some(terminal) = self.agy_terminal(session_id) {
                    let focus = terminal.read(cx).focus_handle(cx);
                    let window_handle = self.window_handle;
                    let _ = window_handle.update(cx, move |_, window, cx| {
                        window.focus(&focus, cx);
                    });
                }
            } else {
                self.start_runtime_attachment(session_id, cx);
            }
        }
        // A dormant task's queued worktree teardown defers while it is
        // selected; moving off it lets the drain proceed.
        if session_changed {
            self.drain_pending_workspace_cleanups(cx);
        }
        if detail_loaded {
            self.refresh_codex_history(session_id, cx);
            self.maybe_voice_brief(session_id, cx);
        }
        self.ensure_session_loaded(session_id, cx);
        self.trim_resident_transcripts();
        cx.notify();
    }

    /// Mirror runtime-only UI state — back/forward history, scroll positions,
    /// open panels — into `self.state` so the next `save` carries it to disk.
    /// The dev watcher's relaunch can SIGTERM the app past its quit hooks, so
    /// state survives only when a routine save already holds it.
    pub(super) fn capture_ui_state(&mut self) {
        self.store_transcript_scroll_position();
        self.state.navigation_back = self
            .session_navigation
            .back
            .iter()
            .filter_map(|location| persisted_location(*location))
            .collect();
        self.state.navigation_forward = self
            .session_navigation
            .forward
            .iter()
            .filter_map(|location| persisted_location(*location))
            .collect();
        self.state.recent_sessions = self.task_switcher.recent_sessions().to_vec();
        let mut briefed: Vec<Uuid> = self.briefed_messages.iter().copied().collect();
        briefed.sort_unstable();
        self.state.briefed_messages = briefed;
        self.state.transcript_scroll_positions = self
            .transcript_scroll_positions
            .iter()
            .map(|(session_id, position)| {
                (*session_id, persisted_transcript_scroll_position(*position))
            })
            .collect();
        let sidebar_top = self.sidebar_list_state.logical_scroll_top();
        self.state.sidebar_scroll = (sidebar_top.item_ix > 0
            || sidebar_top.offset_in_item > Pixels::ZERO)
            .then(|| persisted_list_offset(sidebar_top));
        let mut collapsed_groups: Vec<PersistedSidebarGroup> = self
            .sidebar_collapsed_groups
            .iter()
            .map(|group| group.persisted())
            .collect();
        collapsed_groups.sort_unstable();
        self.state.sidebar_collapsed_groups = collapsed_groups;
        self.state.projects_page = self.projects_page;
        self.state.settings_page = self.settings_page.map(persisted_settings_page);
        self.state.drafts_page = false; // Clear the legacy page flag on the next checkpoint.
        self.state.automations_page = self.automations_page;
        self.state.inbox_open = self.notifications.open;
        let mut panels: HashMap<Uuid, PersistedRightPanelState> = self
            .right_panel_states
            .iter()
            .filter_map(|(owner, state)| {
                let RightPanelOwner::Session(session_id) = owner else {
                    return None;
                };
                Some((
                    *session_id,
                    persist_right_panel_state(
                        state.visible,
                        state.git_panel_open,
                        &state.surfaces,
                        state.active_surface,
                        &state.expanded_paths,
                        &state.files_selected_path,
                        state.file_tree_width,
                        state.diff_selected_file,
                        &state.diff_expanded_paths,
                        state.diff_source,
                        &state.fullscreen,
                    ),
                ))
            })
            .collect();
        // Only a session's own strip may persist under its id — the live
        // strip belongs to `right_panel_live_owner`, which a page can hold
        // even while a session stays selected underneath.
        if let RightPanelOwner::Session(session_id) = self.right_panel_live_owner {
            // Persist the pre-drag panel selection while a floating-card
            // preview borrows its terminal. Other state continues saving.
            let active = self.terminal_drag_preview.as_ref().map_or(
                self.right_panel_active_surface,
                |preview| {
                    preview.panel_active.as_ref().and_then(|surface| {
                        self.right_panel_surfaces
                            .iter()
                            .position(|candidate| candidate == surface)
                    })
                },
            );
            let fullscreen = self
                .terminal_drag_preview
                .as_ref()
                .map_or(&self.fullscreen_surface, |preview| &preview.fullscreen);
            panels.insert(
                session_id,
                persist_right_panel_state(
                    self.right_panel_visible,
                    self.git_panel_visible,
                    &self.right_panel_surfaces,
                    active,
                    &self.right_panel_expanded_paths,
                    &self.right_panel_files_selected_path,
                    self.right_panel_file_tree_width,
                    self.right_panel_diff_selected_file,
                    &self.right_panel_diff_expanded_paths,
                    self.right_panel_diff_source,
                    fullscreen,
                ),
            );
        }
        self.state.right_panel_sessions = panels;

        self.state.terminals = self
            .terminal_order
            .iter()
            .filter_map(|terminal_id| {
                self.terminal_records
                    .get(terminal_id)
                    .map(|record| PersistedTerminal {
                        id: *terminal_id,
                        session: record.session,
                        pinned: record.pinned,
                        working_directory: record.working_directory.clone(),
                        last_working_directory: record.last_working_directory.clone(),
                        opened_at: record.opened_at,
                        custom_title: record.custom_title.clone(),
                        pane_of: record.pane_of,
                        panes: record.panes.clone(),
                        pane_layout: record.pane_layout.clone(),
                    })
            })
            .collect();
        self.state.selected_terminal = self
            .selected_terminal
            .filter(|terminal_id| self.terminal_records.contains_key(terminal_id));
        self.state.last_visible_terminal = self
            .last_visible_terminal
            .filter(|terminal_id| self.terminal_records.contains_key(terminal_id));
        let mut terminal_panels: HashMap<Uuid, PersistedRightPanelState> = self
            .right_panel_states
            .iter()
            .filter_map(|(owner, state)| {
                let RightPanelOwner::Terminal(terminal_id) = owner else {
                    return None;
                };
                self.terminal_records.contains_key(terminal_id).then(|| {
                    (
                        *terminal_id,
                        persist_right_panel_state(
                            state.visible,
                            state.git_panel_open,
                            &state.surfaces,
                            state.active_surface,
                            &state.expanded_paths,
                            &state.files_selected_path,
                            state.file_tree_width,
                            state.diff_selected_file,
                            &state.diff_expanded_paths,
                            state.diff_source,
                            &state.fullscreen,
                        ),
                    )
                })
            })
            .collect();
        if let RightPanelOwner::Terminal(terminal_id) = self.right_panel_live_owner
            && self.terminal_records.contains_key(&terminal_id)
        {
            terminal_panels.insert(
                terminal_id,
                persist_right_panel_state(
                    self.right_panel_visible,
                    self.git_panel_visible,
                    &self.right_panel_surfaces,
                    self.right_panel_active_surface,
                    &self.right_panel_expanded_paths,
                    &self.right_panel_files_selected_path,
                    self.right_panel_file_tree_width,
                    self.right_panel_diff_selected_file,
                    &self.right_panel_diff_expanded_paths,
                    self.right_panel_diff_source,
                    &self.fullscreen_surface,
                ),
            );
        }
        self.state.right_panel_terminals = terminal_panels;
    }

    /// Rehydrate the UI state persisted across the last quit — history,
    /// scroll positions, panel tabs — once the entity exists. Entries naming
    /// sessions or projects that vanished while the app was down are dropped.
    pub(super) fn restore_ui_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task_exists = |id: &Uuid| {
            self.state
                .sessions
                .iter()
                .any(|session| session.id == *id && session.has_started())
        };
        let session_exists =
            |id: &Uuid| self.state.sessions.iter().any(|session| session.id == *id);
        let project_exists = |id: &Uuid| {
            self.state
                .projects
                .iter()
                .any(|project| project.id == *id && !project.is_projectless())
        };
        let location = |entry: &PersistedNavigationLocation| match *entry {
            PersistedNavigationLocation::Task(id) => {
                task_exists(&id).then_some(NavigationLocation::Task(id))
            }
            PersistedNavigationLocation::ProjectsPage(id) => {
                project_exists(&id).then_some(NavigationLocation::ProjectsPage(id))
            }
            PersistedNavigationLocation::DraftsPage => None,
            PersistedNavigationLocation::AutomationsPage => self
                .state
                .automations_enabled
                .then_some(NavigationLocation::AutomationsPage),
            PersistedNavigationLocation::Inbox => self
                .state
                .github
                .inbox_enabled
                .then_some(NavigationLocation::Inbox),
        };
        self.session_navigation.back = self
            .state
            .navigation_back
            .iter()
            .filter_map(|entry| location(entry))
            .collect();
        self.session_navigation.forward = self
            .state
            .navigation_forward
            .iter()
            .filter_map(|entry| location(entry))
            .collect();
        // Resolved while the read-only closures are still in scope; the
        // mutable work below happens after their borrows end.
        let projects_page = self.state.projects_page.filter(|id| project_exists(id));
        self.transcript_scroll_positions = self
            .state
            .transcript_scroll_positions
            .iter()
            .filter(|(id, _)| task_exists(id))
            .map(|(id, position)| (*id, transcript_scroll_position_from_persisted(*position)))
            .collect();
        self.pending_sidebar_scroll
            .set(self.state.sidebar_scroll.map(list_offset_from_persisted));
        // Folds for sections that no longer exist — a removed project's
        // group — drop rather than dangle.
        self.sidebar_collapsed_groups = self
            .state
            .sidebar_collapsed_groups
            .iter()
            .filter_map(|group| SidebarGroup::from_persisted(*group))
            .filter(|group| match group {
                SidebarGroup::Project(id) => project_exists(id),
                _ => true,
            })
            .collect();
        if !self.state.sidebar_errands_initialized {
            self.sidebar_collapsed_groups.insert(SidebarGroup::Errands);
            self.state.sidebar_errands_initialized = true;
        }
        self.briefed_messages = self.state.briefed_messages.iter().copied().collect();
        let terminal_records = self
            .state
            .terminals
            .iter()
            .filter(|terminal| {
                terminal
                    .session
                    .is_none_or(|session_id| session_exists(&session_id))
            })
            .cloned()
            .collect::<Vec<_>>();
        self.terminal_records = terminal_records
            .iter()
            .map(|terminal| {
                (
                    terminal.id,
                    TerminalRecord {
                        session: terminal.session,
                        pinned: terminal.pinned,
                        working_directory: terminal.working_directory.clone(),
                        last_working_directory: terminal.last_working_directory.clone(),
                        workspace_directory: terminal
                            .working_directory
                            .is_none()
                            .then(|| {
                                terminal
                                    .session
                                    .and_then(|session_id| {
                                        self.state
                                            .sessions
                                            .iter()
                                            .find(|session| session.id == session_id)
                                    })
                                    .and_then(|session| self.workspace_path_for_session(session))
                                    .map(Path::to_path_buf)
                            })
                            .flatten(),
                        opened_at: terminal.opened_at,
                        custom_title: terminal.custom_title.clone(),
                        pane_of: terminal.pane_of,
                        panes: terminal.panes.clone(),
                        pane_layout: terminal.pane_layout.clone(),
                    },
                )
            })
            .collect();
        // Restore-time repair in both directions: an anchor's list keeps
        // only records that still exist and still point back at it, then
        // a pane the anchor no longer claims stands alone again.
        let records = &self.terminal_records;
        let stale_panes = records
            .iter()
            .flat_map(|(anchor_id, record)| {
                record.panes.iter().copied().filter_map(move |pane_id| {
                    let claimed = records
                        .get(&pane_id)
                        .is_some_and(|pane| pane.pane_of == Some(*anchor_id));
                    (!claimed).then_some((*anchor_id, pane_id))
                })
            })
            .collect::<Vec<_>>();
        for (anchor_id, pane_id) in stale_panes {
            if let Some(record) = self.terminal_records.get_mut(&anchor_id) {
                record.panes.retain(|pane| *pane != pane_id);
            }
        }
        let orphaned_panes = self
            .terminal_records
            .iter()
            .filter_map(|(terminal_id, record)| {
                record.pane_of.and_then(|anchor_id| {
                    let claimed = self
                        .terminal_records
                        .get(&anchor_id)
                        .is_some_and(|anchor| anchor.panes.contains(terminal_id));
                    (!claimed).then_some(*terminal_id)
                })
            })
            .collect::<Vec<_>>();
        for terminal_id in orphaned_panes {
            if let Some(record) = self.terminal_records.get_mut(&terminal_id) {
                record.pane_of = None;
            }
        }
        self.terminal_order = terminal_records
            .iter()
            .map(|terminal| terminal.id)
            .collect();
        self.terminal_restore_directories = terminal_records
            .iter()
            .filter_map(|terminal| {
                terminal
                    .last_working_directory
                    .clone()
                    .map(|working_directory| (terminal.id, working_directory))
            })
            .collect();
        let terminal_ids = self
            .terminal_records
            .keys()
            .copied()
            .collect::<HashSet<_>>();
        self.selected_terminal = self
            .state
            .selected_terminal
            .filter(|terminal_id| terminal_ids.contains(terminal_id));
        self.last_visible_terminal = self
            .state
            .last_visible_terminal
            .filter(|terminal_id| terminal_ids.contains(terminal_id));

        self.right_panel_states = self
            .state
            .right_panel_sessions
            .iter()
            .filter(|(id, _)| session_exists(id))
            .map(|(id, state)| {
                (
                    RightPanelOwner::Session(*id),
                    right_panel_state_from_persisted_with_terminals(state, &terminal_ids),
                )
            })
            .collect();
        self.right_panel_states.extend(
            self.state
                .right_panel_terminals
                .iter()
                .filter(|(terminal_id, _)| terminal_ids.contains(terminal_id))
                .map(|(terminal_id, state)| {
                    (
                        RightPanelOwner::Terminal(*terminal_id),
                        right_panel_state_from_persisted_with_terminals(state, &terminal_ids),
                    )
                }),
        );
        // A side-chat tab outlives an unsent chat — those are never
        // catalogued — and a chat deleted while the app was down.
        let dead_side_chats: Vec<Uuid> = self
            .right_panel_states
            .values()
            .flat_map(|state| state.surfaces.iter())
            .filter_map(|surface| match surface {
                RightPanelSurface::SideChat(id) => Some(*id),
                _ => None,
            })
            .filter(|id| !task_exists(id))
            .collect();
        for id in dead_side_chats {
            self.remove_side_chat_surface(id, cx);
        }
        if let Some(session_id) = self.state.selected_session {
            self.remember_transcript_visit(session_id);
            let panel_state = RightPanelSessionState::take_or_closed(
                &mut self.right_panel_states,
                RightPanelOwner::Session(session_id),
            );
            self.restore_right_panel_state(panel_state, cx);
            // The strip just mounted answers to this owner until a page
            // restore below swaps it out again.
            self.right_panel_live_owner = self.active_right_panel_owner();
            // Boss Tasks is runtime-only strip furniture, so recreate it
            // after loading a persisted chat strip that cannot contain it.
            self.sync_boss_tasks_panel(cx);
            if let Some(landing) = self.saved_transcript_landing(session_id) {
                // The runtime attach that lands after this resets the rows
                // again — `transcript_landing` re-applies the position there.
                self.transcript_landing = Some((session_id, landing.clone()));
                self.scroll_to_transcript_landing(landing, cx);
            }
        }
        if let Some(terminal_id) = self.selected_terminal {
            let _ = self.activate_terminal_state(terminal_id, false, cx);
        }
        // Page restores ride the open paths so their side effects — the
        // Terminals fold, the strip owner swap, search focus — land the same
        // as a click. Settings stays last: it overlays whichever page sits
        // underneath.
        if self.state.automations_page && self.state.automations_enabled {
            self.show_automations_page(window, cx);
        }
        if self.state.inbox_open {
            self.show_inbox(window, cx);
        }
        if let Some(project_id) = projects_page {
            self.show_projects_page(project_id, window, cx);
        }
        if let Some(page) = self.state.settings_page {
            // The open path, so Usage's scan and the Skills catalog kick off
            // the same way a click on their page would.
            self.open_settings_page(settings_page_from_persisted(page), window, cx);
            self.automatic_updates_enabled = cx
                .try_global::<crate::updater::UpdaterState>()
                .and_then(|updater| updater.0.as_ref())
                .is_some_and(|updater| updater.automatically_checks_for_updates());
        }
    }

    /// Park the departing session's scroll position for back/forward history.
    /// Runs while `selected_session` still points at the session being left.
    pub(super) fn store_transcript_scroll_position(&mut self) {
        if self.big_picture.rush_session_id().is_some() {
            return;
        }
        let Some(session_id) = self.state.selected_session else {
            return;
        };
        if self
            .selected_session()
            .is_some_and(|session| !session.detail_loaded)
        {
            return;
        }
        let rows = self.active_transcript_rows();
        let offset = rows.logical_scroll_top();
        // A bottom-aligned list reports a past-the-end index while parked on
        // the tail; there is nothing to restore — the tail is the default.
        if offset.item_ix < rows.item_count() {
            let boss_chat = self.transcript_boss_chat_key().is_some();
            let needs_anchor = boss_chat || self.transcript_views.contains_key(&session_id);
            let entry_id = needs_anchor
                .then(|| self.transcript_scroll_entry(offset.item_ix))
                .flatten();
            // A raw row index can point elsewhere after paging or after
            // the Boss timeline changes.
            if needs_anchor && entry_id.is_none() {
                self.transcript_scroll_positions.remove(&session_id);
                return;
            }
            self.transcript_scroll_positions.insert(
                session_id,
                TranscriptScrollPosition {
                    offset,
                    tail_while_busy: !boss_chat && self.transcript_watches_live_turn(),
                    entry_id,
                },
            );
        } else {
            self.transcript_scroll_positions.remove(&session_id);
        }
    }

    /// Drops cached answers about the workspace on disk.
    ///
    /// These queries cache to keep `git` and directory walks out of frames, but
    /// nothing tells us when the working tree changes underneath. Rather than
    /// expire on a timer, they are dropped at the moments the answer plausibly
    /// moved — coming back to the window, or a turn finishing.
    pub(super) fn invalidate_workspace_queries(&mut self, cx: &mut Context<Self>) {
        // A Git operation in another checkout can move this task's base.
        self.turn_land_suggestions.clear();
        let Some(workspace_path) = self.resolve_right_panel_files_root(cx) else {
            self.refresh_turn_land_suggestion(cx);
            return;
        };
        self.branch_snapshots.invalidate(&workspace_path);
        self.invalidate_workspace_remote_files(&workspace_path);
        self.refresh_turn_land_suggestion(cx);
        self.invalidate_base_push_state(&workspace_path);
        self.mention_files
            .invalidate_where(|key| key.0 == workspace_path);
        self.invalidate_sidebar_git_scans(
            self.daemon_key_for_path(&workspace_path),
            &workspace_path,
        );
        self.refresh_workspace_surfaces(cx);
        self.invalidate_composer_sources(cx);
        if self.file_finder.is_open() {
            self.refresh_file_finder_results(cx);
        }
        // The panel's working-tree snapshot moved with the same moments.
        if self.git_panel.is_some() {
            self.refresh_git_panel(cx);
        }
    }

    /// The turn-settle version of [`invalidate_workspace_queries`] for a
    /// session that is not necessarily on screen: its own checkout's cached
    /// answers drop and its sidebar status becomes stale, whichever workspace
    /// the right panel is showing. The visible workspace's surfaces stay
    /// untouched — `workspace_queries_stale` handles the selected session.
    ///
    /// [`invalidate_workspace_queries`]: Self::invalidate_workspace_queries
    pub(super) fn invalidate_session_workspace_queries(&mut self, session_id: Uuid) {
        let Some(path) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| self.workspace_path_for_session(session))
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };
        self.invalidate_sidebar_git_scans(self.session_host(session_id), &path);
        self.branch_snapshots.invalidate(&path);
        self.invalidate_workspace_remote_files(&path);
        self.invalidate_base_push_state(&path);
        self.mention_files.invalidate_where(|key| key.0 == path);
    }

    pub(super) fn create_session_for(
        &mut self,
        project_id: Uuid,
        provider: ProviderKind,
        cx: &mut Context<Self>,
    ) {
        // A projectless project is one task's scratch workspace, not a
        // destination to join: a caller handed one means "no project", so
        // provision a fresh directory rather than bind the draft to a
        // workspace another task may have already used.
        if self
            .state
            .projects
            .iter()
            .any(|project| project.id == project_id && project.is_projectless())
        {
            self.create_projectless_session_inner(None, None, false, cx);
            return;
        }
        self.create_session_under_project(project_id, provider, true, false, cx);
    }

    /// Start a separate local task even when this project has an unused draft.
    pub(super) fn create_fresh_local_session_for(
        &mut self,
        project_id: Uuid,
        provider: ProviderKind,
        cx: &mut Context<Self>,
    ) -> Uuid {
        self.create_session_under_project(project_id, provider, false, true, cx)
    }

    /// `create_session_for` once the destination is known to be a real
    /// project. The projectless provisioning completion calls this
    /// directly — routing back through `create_session_for` would delegate
    /// the fresh project to another provisioning pass.
    fn create_session_under_project(
        &mut self,
        project_id: Uuid,
        provider: ProviderKind,
        reuse_draft: bool,
        local: bool,
        cx: &mut Context<Self>,
    ) -> Uuid {
        // Opening a remote project is use — start its interactive connect
        // now so the daemon is warm by the first prompt.
        if let waku_client::DaemonKey::Remote(host) = self.daemons.project_owner(project_id)
            && self.daemons.daemon_for_project(project_id).is_none()
        {
            self.use_remote_host(host, cx);
        }
        if let Some(draft_id) = self
            .state
            .sessions
            .iter()
            // A side chat is never a reusable draft — an empty one still
            // belongs to its parent's panel.
            .find(|session| {
                reuse_draft
                    && session.project_id == project_id
                    && !session.has_started()
                    && !session.is_side_chat()
                    // An unstarted boss-owned session — a queued employee —
                    // is not a draft the New task page may reuse.
                    && !self.session_is_boss_managed(session)
            })
            .map(|session| session.id)
        {
            self.select_session(draft_id, cx);
            return draft_id;
        }
        let environment = new_task_environment(
            self.selected_session(),
            self.state.last_environment(),
            self.state.sandbox_experiment_enabled,
            self.state.sandbox_default_enabled,
            provider,
        );
        let mut session = self.state.new_session(project_id, provider);
        session.environment = if local {
            SessionEnvironment::Local
        } else {
            environment
        };
        if local || self.project_workspace_confirmed_non_git(project_id) {
            session.workspace = SessionWorkspace::Local;
        }
        let id = session.id;
        self.daemons
            .claim_session(id, self.daemons.project_owner(project_id));
        self.track_task_created(&session, "interactive");
        self.record_action(Some(id), action_predictions::JournalAction::SessionNew);
        self.state.push_session(session);
        self.select_session(id, cx);
        id
    }

    /// `create_session_for` for an incognito task — always a fresh draft.
    /// The project's standing draft is never reused: it may already hold
    /// persisted composer text, and incognito text must never reach the
    /// draft store.
    pub(super) fn create_incognito_session_for(
        &mut self,
        project_id: Uuid,
        provider: ProviderKind,
        cx: &mut Context<Self>,
    ) -> Uuid {
        if let waku_client::DaemonKey::Remote(host) = self.daemons.project_owner(project_id)
            && self.daemons.daemon_for_project(project_id).is_none()
        {
            self.use_remote_host(host, cx);
        }
        let environment = new_task_environment(
            self.selected_session(),
            self.state.last_environment(),
            self.state.sandbox_experiment_enabled,
            self.state.sandbox_default_enabled,
            provider,
        );
        let mut session = self.state.new_session(project_id, provider);
        session.incognito = true;
        session.environment = environment;
        session.workspace = SessionWorkspace::Local;
        let id = session.id;
        self.daemons
            .claim_session(id, self.daemons.project_owner(project_id));
        self.track_task_created(&session, "interactive");
        self.state.push_session(session);
        // SessionNew journals only for ordinary tasks — `record_action`
        // itself skips incognito sessions, but the ordering here also keeps
        // the check honest: the row must exist before the gate can see it.
        self.record_action(Some(id), action_predictions::JournalAction::SessionNew);
        self.select_session(id, cx);
        id
    }

    /// Report a session record joining the catalog. `origin` names the path
    /// that created it: `interactive` for UI-made tasks, `side_chat`,
    /// `imported` for provider-history imports, `external` for sessions that
    /// arrived through a daemon's task-state sync (automations, the CLI,
    /// other clients).
    pub(super) fn track_task_created(&self, session: &AgentSession, origin: &'static str) {
        let projectless = self
            .state
            .projects
            .iter()
            .find(|project| project.id == session.project_id)
            .is_some_and(|project| project.is_projectless());
        self.analytics.track(crate::analytics::Event::TaskCreated {
            provider: session.provider.id(),
            workspace: if session.workspace.is_worktree() {
                "worktree"
            } else {
                "local"
            },
            projectless,
            origin,
        });
    }

    pub(super) fn workspace_for_project_draft(&self, project_id: Uuid) -> SessionWorkspace {
        if self.project_workspace_confirmed_non_git(project_id) {
            SessionWorkspace::Local
        } else {
            self.state.workspace_for_new_session(project_id)
        }
    }

    /// Moves an unstarted session to another project — the composer project
    /// picker's retarget, where the draft the user was typing into follows
    /// the pick instead of leaving a second "New task" row behind. The
    /// claim points it at the destination's daemon ahead of the first
    /// prompt.
    pub(super) fn retarget_draft_session(&mut self, session_id: Uuid, project_id: Uuid) {
        let workspace = self.workspace_for_project_draft(project_id);
        // A pick that carries a temporary chat's draft elsewhere retires
        // its incognito flag with the chat's destination — the draft
        // arrives as an ordinary one.
        let retires_temporary_chat = self.is_temporary_chat_draft(session_id);
        if let Some(session) = self.state.session_mut(session_id) {
            if retires_temporary_chat {
                session.incognito = false;
            }
            session.project_id = project_id;
            session.workspace = workspace;
        }
        self.daemons
            .claim_session(session_id, self.daemons.project_owner(project_id));
    }

    /// A `/side` invocation's session: a fresh task that shares its parent's
    /// workspace and launch configuration but owns none of its history — the
    /// agent reaches the parent's transcript through `goddard-agent` instead.
    pub(super) fn create_side_chat(
        &mut self,
        parent_id: Uuid,
        cx: &mut Context<Self>,
    ) -> Option<Uuid> {
        let parent = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == parent_id)?
            .clone();
        let mut session = AgentSession::new(parent.project_id, parent.provider);
        session.model = parent.model.clone();
        session.runtime_mode = parent.runtime_mode;
        session.environment = parent.environment();
        session.reasoning_effort = parent.reasoning_effort.clone();
        session.service_tier = parent.service_tier.clone();
        session.context_window = parent.context_window.clone();
        session.agent_preset = parent.agent_preset.clone();
        session.auto_route = routing::pending_auto_route(&parent);
        // The parent's privacy boundary applies: a side chat of an incognito
        // session is incognito too.
        session.incognito = parent.incognito;
        session.side_chat_of = Some(parent.id);
        session.workspace = match &parent.workspace {
            // A materialized or plain checkout is a place the chat can share.
            // `NewWorktree` is only intent — it has no directory until the
            // parent's first prompt materializes one — so the chat works in
            // the project's ordinary checkout rather than minting a second.
            SessionWorkspace::NewWorktree { .. } => SessionWorkspace::Local,
            workspace => workspace.clone(),
        };
        let id = session.id;
        self.daemons
            .claim_session(id, self.daemons.project_owner(parent.project_id));
        self.track_task_created(&session, "side_chat");
        self.record_action(Some(id), action_predictions::JournalAction::SessionNew);
        self.state.push_session(session);
        self.save();
        cx.notify();
        Some(id)
    }

    /// Every side chat under `session_id`. Nested side chats are not offered,
    /// but the walk is breadth-first so a stray one still dies with its root.
    pub(super) fn side_chat_descendants(&self, session_id: Uuid) -> Vec<Uuid> {
        let mut descendants = vec![session_id];
        let mut cursor = 0;
        while cursor < descendants.len() {
            let parent = descendants[cursor];
            cursor += 1;
            descendants.extend(
                self.state
                    .sessions
                    .iter()
                    .filter(|session| session.side_chat_of == Some(parent))
                    .map(|session| session.id),
            );
        }
        descendants.remove(0);
        descendants
    }

    /// The session a workspace choice from the composer lands on, resolving
    /// the workspace subject: the selection normally, the armed card under
    /// Big Picture, or — untargeted — the destination project's unstarted
    /// draft, materialized on first choice so the pick has somewhere to
    /// live. That draft is the same session the submit path's
    /// `create_session_for` finds and sends on.
    pub(super) fn ensure_workspace_subject_session(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Uuid> {
        let (session_id, project_id) = self.workspace_subject();
        if session_id.is_some() || !self.big_picture.is_open() {
            // An existing draft keeps routing to its project's owner —
            // claiming here also repairs drafts made before ownership was
            // recorded.
            if let (Some(session_id), Some(project_id)) = (session_id, project_id) {
                self.daemons
                    .claim_session(session_id, self.daemons.project_owner(project_id));
            }
            return session_id;
        }
        let project_id = project_id?;
        // Targeting a remote project is use — start its interactive
        // connect.
        if let waku_client::DaemonKey::Remote(host) = self.daemons.project_owner(project_id)
            && self.daemons.daemon_for_project(project_id).is_none()
        {
            self.use_remote_host(host, cx);
        }
        let mut session = self.state.new_session(project_id, self.state.last_provider);
        if self.project_workspace_confirmed_non_git(project_id) {
            session.workspace = SessionWorkspace::Local;
        }
        let session_id = session.id;
        self.daemons
            .claim_session(session_id, self.daemons.project_owner(project_id));
        self.track_task_created(&session, "interactive");
        self.record_action(
            Some(session_id),
            action_predictions::JournalAction::SessionNew,
        );
        self.state.push_session(session);
        self.save();
        cx.notify();
        Some(session_id)
    }

    pub(super) fn select_workspace(&mut self, workspace: SessionWorkspace, cx: &mut Context<Self>) {
        let Some(session_id) = self.state.selected_session else {
            return;
        };
        self.select_workspace_for(session_id, workspace, cx);
    }

    /// `select_workspace` against an explicit session — the workspace subject
    /// under Big Picture is not necessarily the session selected underneath.
    pub(super) fn select_workspace_for(
        &mut self,
        session_id: Uuid,
        workspace: SessionWorkspace,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        if session.has_started() || session.is_busy() {
            return;
        }
        let project_id = session.project_id;
        // Reopening "New worktree" restores the base branch last used for
        // this project; the branch selector is how it changes from there.
        let workspace = match workspace {
            SessionWorkspace::NewWorktree { base_branch: None } => SessionWorkspace::NewWorktree {
                base_branch: self.state.remembered_base_branch(project_id),
            },
            workspace => workspace,
        };
        let abandoned_worktree = match &session.workspace {
            SessionWorkspace::Worktree { path, .. }
                if workspace != session.workspace && !session.workspace.is_borrowed() =>
            {
                Some(path.clone())
            }
            _ => None,
        };
        let changed = session.workspace != workspace;
        if changed && let Some(session) = self.state.session_mut(session_id) {
            session.workspace = workspace;
        }
        self.save();
        if changed {
            // A materialized worktree the draft walked away from frees its
            // checkout on disk; Git refuses to remove a dirty worktree.
            if let Some(path) = abandoned_worktree {
                self.remove_draft_worktree(path, cx);
            }
            // An open terminal keeps the old workspace's cwd; respawn it
            // where the draft now points. Only the visible session's
            // surfaces can be open — a Big Picture subject's are not.
            if self.state.selected_session == Some(session_id) {
                self.ensure_right_panel_terminals(cx);
                self.sync_git_panel_workspace(cx);
                // The `@` index's file set moves with the workspace pick —
                // a planned worktree lists its base ref's tree.
                self.refresh_composer_sources(cx);
            }
            cx.notify();
        }
    }

    /// Primary modifier + Shift + T: flip the draft between the local checkout
    /// Primary modifier + Shift + T opens the available workspace choices in
    /// a centered modal. Mouse clicks continue to use the footer menu.
    pub(super) fn toggle_workspace_action(
        &mut self,
        _: &ToggleWorkspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A second ⌘⌥N during the hold steps the open picker rather than
        // reopening it; the release that ends the hold commits the pick.
        if self.cycle_keyboard_options_chord(
            keyboard_options::KeyboardOptionsChord::Workspace,
            window,
            cx,
        ) {
            return;
        }
        if self.settings_page.is_some() {
            return;
        }
        let (subject_session_id, subject_project_id) = self.workspace_subject();
        let session = subject_session_id.and_then(|session_id| {
            self.state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
        });
        if session.is_some_and(|session| session.has_started() || session.is_busy()) {
            return;
        }
        let Some(project_id) = session
            .map(|session| session.project_id)
            .or(subject_project_id)
        else {
            return;
        };
        if self
            .state
            .projects
            .iter()
            .any(|project| project.id == project_id && project.is_projectless())
        {
            return;
        }
        let current = session
            .map(|session| session.workspace.clone())
            .unwrap_or_else(|| self.state.workspace_for_new_session(project_id));
        // A checkout the probe proved holds no repository cannot offer a
        // worktree choice — Local is the only destination left.
        let project_gitless = self.project_workspace_confirmed_non_git(project_id);
        let mut items = vec![keyboard_options::KeyboardOptionItem::Choice(
            keyboard_options::KeyboardOptionChoice::new(
                tr!("workspace.local"),
                None,
                Some("icons/local.svg"),
                current.is_local(),
                true,
                keyboard_options::KeyboardOptionAction::Workspace(SessionWorkspace::Local),
            ),
        )];
        if !project_gitless {
            items.push(keyboard_options::KeyboardOptionItem::Choice(
                keyboard_options::KeyboardOptionChoice::new(
                    tr!("workspace.new_worktree"),
                    None,
                    Some("icons/fork.svg"),
                    matches!(&current, SessionWorkspace::NewWorktree { .. }),
                    true,
                    keyboard_options::KeyboardOptionAction::Workspace(
                        SessionWorkspace::NewWorktree { base_branch: None },
                    ),
                ),
            ));
        }
        if let SessionWorkspace::Worktree { branch, .. } = &current {
            let label = branch
                .as_deref()
                .filter(|branch| !branch.is_empty())
                .map(|branch| tr!("keyboard_options.current_worktree", branch = branch).to_string())
                .unwrap_or_else(|| tr!("keyboard_options.current_worktree_unknown").to_string());
            items.push(keyboard_options::KeyboardOptionItem::Choice(
                keyboard_options::KeyboardOptionChoice::new(
                    label,
                    None,
                    Some("icons/fork.svg"),
                    true,
                    true,
                    keyboard_options::KeyboardOptionAction::Workspace(current.clone()),
                ),
            ));
        }
        let highlighted = items.iter().position(|item| {
            matches!(
                item,
                keyboard_options::KeyboardOptionItem::Choice(choice)
                    if choice.selected
            )
        });
        self.open_keyboard_options(
            tr!("keyboard_options.choose_workspace").to_string(),
            items,
            highlighted,
            keyboard_options::KeyboardOptionFocus::Modal,
            Some(keyboard_options::KeyboardOptionsChord::Workspace),
            window,
            cx,
        );
    }

    /// Remove a project from its owning daemon and drop every task it owns.
    /// The project directory and started-task worktrees stay on disk; this is
    /// catalog/history removal, not filesystem deletion.
    pub(super) fn remove_project(&mut self, project_id: Uuid, cx: &mut Context<Self>) {
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .cloned()
        else {
            return;
        };
        if project.is_projectless() {
            return;
        }
        let session_ids = self
            .state
            .sessions
            .iter()
            .filter(|session| session.project_id == project_id)
            .map(|session| session.id)
            .collect::<Vec<_>>();
        if session_ids
            .iter()
            .any(|id| self.response_fork_preparations.contains_key(id))
        {
            self.show_toast(tr!("session.response_fork_in_progress"));
            cx.notify();
            return;
        }
        let owner = self.daemons.project_owner(project_id);
        if let Err(error) = self.store.remove_project(project_id) {
            eprintln!("could not remove project {project_id}: {error}");
            cx.notify();
            return;
        }
        if let waku_client::DaemonKey::Remote(host) = owner
            && let Some(catalog) = self.remote_catalogs.get_mut(&host)
        {
            catalog.projects.retain(|project| project.id != project_id);
            catalog
                .sessions
                .retain(|session| session.project_id != project_id);
            self.save_remote_catalogs();
        }

        // Project-keyed surfaces and drafts die with the catalog row; session
        // cleanup below handles task-scoped state.
        self.remove_parked_github_surfaces(project_id);
        if let Some(index) = self.right_panel_surfaces.iter().position(
            |surface| matches!(surface, RightPanelSurface::GitHub(id) if *id == project_id),
        ) {
            self.close_right_panel_surface(index, cx);
        }
        self.github_browsers.remove(&project_id);
        self.projects_page_states.remove(&project_id);
        self.missing_projects.remove(&project_id);
        self.session_navigation.remove_project(project_id);
        self.remove_composer_draft(
            crate::persistence::ComposerDraftKey::NewSession(project_id),
            cx,
        );
        self.remove_project_drafts(project_id);
        if self.projects_page == Some(project_id) {
            self.projects_page = None;
            // The page's own strip dies with it — nothing selects it again.
            self.right_panel_states
                .remove(&RightPanelOwner::Projects(project_id));
            // A live strip belonging to the deleted page transfers to Bare
            // rather than parking under a dead key.
            if self.right_panel_live_owner == RightPanelOwner::Projects(project_id) {
                self.right_panel_live_owner = RightPanelOwner::Bare;
            }
            self.sync_right_panel_owner(cx);
        }
        if self.last_projects_page_project == Some(project_id) {
            self.last_projects_page_project = None;
        }
        if self.state.selected_project == Some(project_id) {
            self.state.selected_project = self
                .state
                .projects
                .iter()
                .find(|project| project.id != project_id && !project.is_projectless())
                .map(|project| project.id);
        }
        if self.focused_project == Some(project_id) {
            self.focused_project = None;
        }
        self.state
            .projects
            .retain(|project| project.id != project_id);
        if self
            .project_files_panel
            .is_some_and(|(_, id)| id == project_id)
        {
            self.dismiss_project_files_panel(cx);
        }
        self.right_panel_states
            .remove(&RightPanelOwner::ProjectFiles(project_id));
        self.refresh_file_finder_results(cx);
        Project::resolve_display_names(&mut self.state.projects);
        self.project_switcher.project_removed(project_id);
        self.boss_ui.git_projects.retain(|_, id| *id != project_id);
        self.sync_boss_git_panel(cx);
        for session_id in session_ids {
            self.remove_session_inner(session_id, None, false, cx);
        }
        self.save();
        cx.notify();
    }

    pub(super) fn remove_session(
        &mut self,
        session_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remove_session_inner(session_id, Some(window), true, cx);
    }

    /// `remove_session` for a session that can never be selected — a side
    /// chat closed through its tab. The selection fallback takes the window,
    /// and a session that cannot be selected never reaches it.
    pub(super) fn remove_side_chat_session(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        self.remove_session_inner(session_id, None, false, cx);
    }

    pub(super) fn remove_session_inner(
        &mut self,
        session_id: Uuid,
        window: Option<&mut Window>,
        select_fallback: bool,
        cx: &mut Context<Self>,
    ) {
        self.stale_task_details.remove(&session_id);
        // "Remove" on a watched friend session just closes our view —
        // the friend's own task list is untouched.
        if self.is_friend_session(session_id) {
            self.stop_watching_friend_session(session_id, cx);
            return;
        }
        if self.response_fork_preparations.contains_key(&session_id) {
            self.show_toast(tr!("session.response_fork_in_progress"));
            cx.notify();
            return;
        }
        self.pending_session_cancels.remove(&session_id);
        self.deferred_steers.remove(&session_id);
        // A task's side chats are not independent sessions — closing or
        // archiving their parent deletes them with it.
        for child_id in self.side_chat_descendants(session_id) {
            self.remove_session_inner(child_id, None, false, cx);
        }
        let Some(index) = self
            .state
            .sessions
            .iter()
            .position(|session| session.id == session_id)
        else {
            return;
        };
        self.transcript_views.remove(&session_id);
        {
            let mut markdown = self.message_markdown.borrow_mut();
            for message in &self.state.sessions[index].messages {
                markdown.remove(&message.id);
            }
        }
        self.pending_task_metadata.remove(&session_id);
        let project_id = self.state.sessions[index].project_id;
        let composer_draft_key =
            crate::persistence::ComposerDraftKey::for_session(&self.state.sessions[index]);
        let projectless = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .is_some_and(Project::is_projectless);
        // Temporary projects share the projectless lifecycle: the catalog
        // entry exists for its tasks and dies with the last one.
        let temporary = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .is_some_and(|project| project.temporary);
        // Checkpoint refs live in the repository's shared namespace, so
        // delete them from the project checkout — the task's worktree may
        // already be gone, and a missing cwd would silently leave the
        // refs behind.
        let project_path = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| project.path.clone())
            .or_else(|| {
                self.state.sessions[index]
                    .workspace
                    .path()
                    .map(std::path::Path::to_path_buf)
            });
        // A draft's eagerly created worktree dies with it. Once a session has
        // started the worktree may hold the agent's work and stays on disk.
        // A side chat never owns a worktree: it shares its parent's, so even
        // an unstarted one must leave the directory alone.
        let draft_worktree = match &self.state.sessions[index].workspace {
            SessionWorkspace::Worktree { path, .. }
                if !self.state.sessions[index].has_started()
                    && !self.state.sessions[index].is_side_chat()
                    && !self.state.sessions[index].workspace.is_borrowed() =>
            {
                Some(path.clone())
            }
            _ => None,
        };
        let was_selected = self.state.selected_session == Some(session_id);
        self.submission_preparations.remove(&session_id);
        let pending_send = self.runtime_submission_checks.remove(&session_id);
        self.pending_runtime_resumes.remove(&session_id);
        self.runtime_attach_misses.remove(&session_id);
        self.submission_stages.remove(&session_id);
        self.control_runtime_starts.remove(&session_id);
        self.pending_runtime_operations.remove(&session_id);
        self.goal_observed_at.remove(&session_id);
        self.state.unseen_completions.remove(&session_id);
        self.drop_session_briefing(session_id);
        self.undoable_archive.retain(|id| *id != session_id);
        self.pending_workspace_cleanups.remove(&session_id);
        self.clean_archive_workspaces.remove(&session_id);
        self.project_switch_pending.remove(&session_id);
        self.reset_session_runtime(session_id);
        self.background_work.remove(&session_id);
        self.agy_terminals.remove(&session_id);
        self.agy_last_visible.remove(&session_id);
        self.agy_spawned_at.remove(&session_id);
        self.agy_pending_spawns.remove(&session_id);
        self.remove_right_panel_session_state(session_id, cx);
        self.remove_composer_draft(composer_draft_key, cx);
        self.state.sessions.remove(index);
        // A deleted chat's scratchpad goes with it — this also pauses the
        // mic when the removed row was the selected one.
        self.sync_voice_scratchpad_capture(cx);
        // A removed session can no longer journal an action — its pending
        // predictions are censored, not kept waiting.
        self.pending_action_predictions
            .retain(|prediction| prediction.session_id != session_id);
        self.pending_action_prediction_turns.remove(&session_id);
        self.pending_inbox_suggestions.remove(&session_id);
        if self
            .action_suggestion
            .as_ref()
            .is_some_and(|suggestion| suggestion.session_id == session_id)
        {
            self.action_suggestion = None;
        }
        // A departing side chat's tab lives in its parent's strip — the
        // active one, or whichever session parked it. It runs after the row
        // is gone so the close path's own session removal finds nothing.
        self.remove_side_chat_surface(session_id, cx);
        self.side_chat_views.remove(&session_id);
        self.side_chat_composers.remove(&session_id);
        if let Err(error) = self.store.remove_session(session_id) {
            eprintln!("could not remove task {session_id}: {error}");
        }
        if self
            .pending_session_activation
            .is_some_and(|pending| pending.session_id == session_id)
        {
            self.pending_session_activation = None;
        }
        self.session_navigation.remove(session_id);
        self.task_switcher.remove(session_id);
        self.project_switcher.session_removed(session_id);
        self.finish_sidebar_member(sidebar::SidebarSelection::Session(session_id));
        self.transcript_scroll_positions.remove(&session_id);
        self.viewed_transcripts.retain(|id| *id != session_id);
        if self
            .transcript_landing
            .as_ref()
            .is_some_and(|(landing_session, _)| *landing_session == session_id)
        {
            self.transcript_landing = None;
        }
        let project_still_used = self
            .state
            .sessions
            .iter()
            .any(|session| session.project_id == project_id);
        if (projectless || temporary) && !project_still_used {
            self.remove_composer_draft(
                crate::persistence::ComposerDraftKey::NewSession(project_id),
                cx,
            );
            self.state
                .projects
                .retain(|project| project.id != project_id);
            if self.state.selected_project == Some(project_id) {
                self.state.selected_project = None;
            }
        }
        if let Some(project_path) = project_path
            && let Some(workspace) = self.workspace_client_for_path(&project_path)
        {
            cx.background_executor()
                .spawn(async move {
                    let _ = workspace.request(waku_client::WorkspaceOperation::DeleteSessionRefs {
                        cwd: project_path,
                        session_id,
                    });
                })
                .detach();
        }
        if let Some(path) = draft_worktree {
            self.remove_draft_worktree(path, cx);
        }
        self.invalidate_checkpoint_refs();

        if was_selected {
            if select_fallback {
                // `None` callers delete sessions that can never be selected —
                // side chats — so the fallback always has its window here.
                if let Some(window) = window {
                    self.select_session_fallback(project_id, projectless || temporary, window, cx);
                }
            } else {
                self.state.selected_session = None;
                self.sync_voice_scratchpad_capture(cx);
                self.sync_right_panel_owner(cx);
                self.save();
                cx.notify();
            }
        } else {
            self.save();
            cx.notify();
        }

        if let Some(check) = pending_send {
            self.recover_runtime_submissions(session_id, project_id, check.submissions, cx);
            self.show_toast(
                "The task is no longer available. Your message was kept in Saved Drafts.",
            );
        }

        // Only now is the row gone, so the sweep can see which blobs are
        // genuinely unreferenced. It reads the database and walks the blob
        // directory, so it stays off the UI thread.
        let sweep = self.store.blob_sweep();
        cx.background_executor()
            .spawn(async move { sweep() })
            .detach();
    }

    /// Moves selection after the viewed task departs: the topmost unread
    /// session like GoToNextUnreadCompletion — skipping the tasks a live
    /// ⌘⇧D chain has already shown, so the departure cannot bounce
    /// selection straight back onto one — then the top of the idle
    /// rotation under the same exclusion, then the project's New task
    /// composer when nothing navigable remains.
    fn select_session_fallback(
        &mut self,
        project_id: Uuid,
        projectless: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.selected_session = None;
        self.sync_voice_scratchpad_capture(cx);
        self.settings_page = None;
        let rows = self.sidebar_rows_cached();
        let pending = self
            .pending_session_activation
            .map(|pending| pending.session_id);
        let dormant = dormant_session_ids(&self.state.sessions, self.state.dormant_after_days);
        match next_attention_target(
            &self.state.sessions,
            &self.state.projects,
            &self.state.unseen_completions,
            &self.boss_ui.states,
            &rows,
            self.state.selected_session,
            pending,
            &dormant,
            Some(&self.sweep_visited),
            None,
            self.state.starred_idle_before_unseen,
            self.state.prefer_starred_when_nothing_unread,
        ) {
            Some(UnreadTarget::Session(session_id)) => {
                self.request_session_activation(
                    session_id,
                    SessionActivationTransition::Handoff,
                    cx,
                );
            }
            Some(UnreadTarget::Deliverable(key, deliverable_id)) => {
                self.open_deliverable_task(key, deliverable_id, cx);
            }
            None => self.compose_new_task(project_id, projectless, window, cx),
        }
    }

    /// Opens the project's New task composer — the drained-queue landing for
    /// departures with nowhere left to navigate.
    fn compose_new_task(
        &mut self,
        project_id: Uuid,
        projectless: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if projectless {
            self.create_projectless_session(cx);
        } else {
            self.create_session_for(project_id, self.state.last_provider, cx);
        }
        let focus_handle = self.composer_focus(cx);
        window.focus(&focus_handle, cx);
    }

    /// Hides a task from the sidebar and search without deleting it.
    ///
    /// A task with a turn still running gets a confirmation first — archiving
    /// stops the turn — and so does a worktree still holding uncommitted or
    /// unpushed work — inspected on the background executor — so the user
    /// sees what the archive snapshot is about to carry. A settled local
    /// checkout skips it: its git state is the user's own and archive
    /// leaves it untouched. Inspection
    /// failures archive anyway: the snapshot ref keeps the state regardless.
    ///
    /// An active turn is stopped first — a hidden session must not keep
    /// working. A worktree-based task is then snapshotted into its archive
    /// ref and its worktree removed, so archived chats stop costing a full
    /// checkout of disk; a projectless task's workspace zips into
    /// `~/.goddard/archives` and removes the directory the same way. The
    /// daemon purges archives once they outlive the retention window.
    /// Terminals that ran inside the directory are closed once the removal
    /// lands.
    /// `landing_row` is the sidebar position the session's row occupied, so a
    /// revisited task's landing can hand selection to the neighbor that slid
    /// into its slot. `None` when the row is not on screen.
    pub(super) fn archive_session(
        &mut self,
        session_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // "Archive" on a watched friend session just closes our view —
        // the friend's own task list is untouched.
        if self.is_friend_session(session_id) {
            self.stop_watching_friend_session(session_id, cx);
            return;
        }
        self.hold_sidebar_peek();
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .filter(|session| {
                session_archivable(
                    session,
                    self.boss_ui
                        .states
                        .values()
                        .any(|state| state.session_id == Some(session.id)),
                )
            })
        else {
            return;
        };
        if self.archive_preview_pending.contains(&session_id) {
            return;
        }
        // Sidebar and keyboard archive actions follow the same gate as
        // the composer while the upstream is unknown or needs a sync.
        if let Some(follow) = self
            .git_panel_operation
            .as_mut()
            .and_then(|op| op.archive_follow_up.as_mut())
            .filter(|follow| follow.session_id == session_id)
            && matches!(follow.state, push_base::PushArchive::Waiting | push_base::PushArchive::Queued)
        {
            follow.state = push_base::PushArchive::Queued;
            cx.notify();
            return;
        }
        let busy = session.is_busy();
        let project_id = session.project_id;
        let boss_managed = self.session_is_boss_managed(session);
        let workspace = match &session.workspace {
            SessionWorkspace::Worktree {
                path, base_branch, ..
            } => Some((path.clone(), base_branch.clone())),
            _ => None,
        };
        let landing_row = self
            .sidebar_intents
            .landing_rows
            .remove(&session_id)
            .or_else(|| {
                sidebar::sidebar_session_row_index(&self.sidebar_rows_cached(), session_id)
            });
        let archive_intent = self.sidebar_intents.record(
            self.daemons.session_owner(session_id),
            waku_protocol::sidebar_intent::SidebarEdit::Task {
                id: session_id,
                edit: waku_protocol::task_metadata::TaskMetadataEdit::Archive {
                    archived_at: Some(unix_time()),
                },
            },
            None,
            true,
        );
        cx.notify();
        // Keep the checkout alive until the push settles. On success we
        // re-enter archive with fresh busy, dirty and unpushed checks.
        if let Some(follow) = self
            .git_panel_operation
            .as_mut()
            .and_then(|op| op.archive_follow_up.as_mut())
            .filter(|follow| follow.session_id == session_id)
        {
            follow.state = push_base::PushArchive::Hidden(archive_intent);
            if self.state.selected_session == Some(session_id) {
                self.capture_and_save_current_composer_draft(cx);
                self.store_transcript_scroll_position();
                self.handoff_archived_session(project_id, boss_managed, landing_row, window, cx);
            }
            return;
        }
        // Only a worktree gets a preview: archiving snapshots its checkout
        // into the archive ref and removes the directory. A local checkout
        // is the user's own git state — archive never touches it, so dirty
        // files and unpushed commits are nothing to warn about. An active
        // turn is still worth confirming: archiving stops it.
        let Some((workspace, base)) = workspace else {
            if busy {
                let focus_new_dialog = self.archive_dialog.is_none();
                let focus = self.open_archive_dialog(
                    session_id,
                    crate::git_commit::ArchivePreview::default(),
                    true,
                    landing_row,
                    cx,
                );
                // Like the other deferred surfaces, focus lands two frames
                // after the modal joins the dispatch tree.
                if focus_new_dialog {
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |window, cx| window.focus(&focus, cx));
                    });
                }
            } else if !busy {
                self.finish_archive_session(session_id, landing_row, window, cx);
            }
            return;
        };
        if !self.archive_preview_pending.insert(session_id) {
            return;
        }
        let Some(workspace_client) = self.workspace_client_for_session(session_id) else {
            self.archive_preview_pending.remove(&session_id);
            self.sidebar_intents
                .preflight_failed(session_id, tr!("sidebar.archive_inspection_offline"));
            self.show_toast(tr!("sidebar.archive_inspection_offline"));
            return;
        };
        let preview_toast =
            self.show_progress_toast(tr!("session.archive_preparing"), PROGRESS_TOAST_DURATION);
        self.archive_preview_toasts.insert(preview_toast);
        // The pending archive already hides the row. Move selection now
        // while inspection and any confirmation still gate the archive.
        if self.state.selected_session == Some(session_id) {
            // The user can return to this task if the archive is canceled.
            self.capture_and_save_current_composer_draft(cx);
            self.store_transcript_scroll_position();
            self.handoff_archived_session(project_id, boss_managed, landing_row, window, cx);
        }
        enum PreflightOutcome {
            Stopped,
            Confirmation(FocusHandle, bool),
            Ready,
        }
        let window_handle = window.window_handle();
        cx.spawn(async move |waku, cx| {
            let preview = cx
                .background_executor()
                .spawn(async move {
                    match workspace_client.request(
                        waku_client::WorkspaceOperation::InspectArchivePreview {
                            cwd: workspace,
                            base,
                            eligibility_only: false,
                        },
                    ) {
                        Ok(waku_client::WorkspaceResult::ArchivePreview { preview }) => preview,
                        _ => None,
                    }
                })
                .await;
            let finish = waku
                .update(cx, |waku, cx| {
                    waku.archive_preview_toasts.remove(&preview_toast);
                    if !waku
                        .sidebar_intents
                        .preflight_current(session_id, archive_intent)
                    {
                        return PreflightOutcome::Stopped;
                    }
                    waku.archive_preview_pending.remove(&session_id);
                    if waku
                        .toast
                        .as_ref()
                        .is_some_and(|toast| toast.id == preview_toast)
                    {
                        waku.hide_toast();
                    }
                    // The turn may have settled while the preview was being
                    // inspected — warn only about what is still true now.
                    let busy = waku
                        .state
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .is_some_and(|session| session.is_busy());
                    let Some(preview) = preview else {
                        waku.sidebar_intents
                            .preflight_failed(session_id, tr!("sidebar.archive_inspection_failed"));
                        waku.show_toast(tr!("sidebar.archive_inspection_failed"));
                        return PreflightOutcome::Stopped;
                    };
                    if busy || !preview.files.is_empty() || !preview.unpushed_commits.is_empty() {
                        // Queued warnings must not reset the current modal's
                        // keyboard choice when another preview finishes.
                        let focus_new_dialog = waku.archive_dialog.is_none();
                        let focus =
                            waku.open_archive_dialog(session_id, preview, busy, landing_row, cx);
                        PreflightOutcome::Confirmation(focus, focus_new_dialog)
                    } else {
                        PreflightOutcome::Ready
                    }
                })
                .unwrap_or(PreflightOutcome::Stopped);
            let _ = window_handle.update(cx, move |_, window, cx| {
                match finish {
                    PreflightOutcome::Confirmation(focus, true) => {
                        // Like the other deferred surfaces, focus lands two
                        // frames after the modal joins the dispatch tree.
                        window.on_next_frame(move |window, _| {
                            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
                        });
                    }
                    PreflightOutcome::Confirmation(_, false) | PreflightOutcome::Stopped => {}
                    PreflightOutcome::Ready => {
                        let _ = waku.update(cx, |waku, cx| {
                            if waku
                                .sidebar_intents
                                .preflight_current(session_id, archive_intent)
                            {
                                waku.finish_archive_session(session_id, landing_row, window, cx)
                            }
                        });
                    }
                }
            });
        })
        .detach();
    }

    /// Hides the task outright — the point every archive path reaches once
    /// the checkout proved clean or the user confirmed.
    pub(super) fn finish_archive_session(
        &mut self,
        session_id: Uuid,
        landing_row: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((project_id, is_busy, boss_managed)) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .filter(|session| {
                session_archivable(
                    session,
                    self.boss_ui
                        .states
                        .values()
                        .any(|state| state.session_id == Some(session.id)),
                )
            })
            .map(|session| {
                (
                    session.project_id,
                    session.is_busy(),
                    self.session_is_boss_managed(session),
                )
            })
        else {
            return;
        };
        if is_busy {
            self.cancel_session_turn(session_id, cx);
        }
        self.evict_session_runtime(session_id);
        self.detach_pinned_session_terminals(session_id, cx);
        // Side chats die with their parent rather than archiving: the
        // workspace cleanup below removes the checkout they work in.
        for child_id in self.side_chat_descendants(session_id) {
            self.remove_session_inner(child_id, None, false, cx);
        }
        if self
            .pending_session_activation
            .is_some_and(|pending| pending.session_id == session_id)
        {
            self.pending_session_activation = None;
        }
        self.session_navigation.remove(session_id);
        self.task_switcher.remove(session_id);
        self.project_switcher.session_removed(session_id);
        self.finish_sidebar_member(sidebar::SidebarSelection::Session(session_id));
        self.transcript_scroll_positions.remove(&session_id);
        self.viewed_transcripts.retain(|id| *id != session_id);
        if self
            .transcript_landing
            .as_ref()
            .is_some_and(|(landing_session, _)| *landing_session == session_id)
        {
            self.transcript_landing = None;
        }
        let now = unix_time();
        if let Some(session) = self.state.session_mut(session_id) {
            session.archived_at = Some(now);
            // Archiving is a mutation: bumping `updated_at` keeps merge
            // precedence honest so a stale client save cannot resurrect or
            // clobber the flag.
            session.updated_at = now;
        }
        self.record_task_metadata(
            session_id,
            waku_protocol::task_metadata::TaskMetadataField::Archive,
        );
        self.record_action(
            Some(session_id),
            action_predictions::JournalAction::SessionArchive,
        );
        // A cached transcript query predates this arrival in the archive.
        self.archived_message_searches.clear();
        self.queue_archived_workspace_cleanup(session_id, cx);
        if self.state.selected_session == Some(session_id) {
            self.handoff_archived_session(project_id, boss_managed, landing_row, window, cx);
        } else {
            self.save();
        }
        self.show_archived_toast(session_id);
        cx.notify();
    }

    /// Hands off from the selected task after its row leaves the sidebar.
    /// An attention visit follows the attention queue. A revisited task
    /// hands off to the next idle neighbor from its former row.
    fn handoff_archived_session(
        &mut self,
        project_id: Uuid,
        boss_managed: bool,
        landing_row: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let attention_at_visit = self.state.selected_session == self.attention_when_selected;
        // Boss workspaces take no user drafts, so the fallback is a scratch task.
        let projectless = boss_managed
            || self
                .state
                .projects
                .iter()
                .find(|project| project.id == project_id)
                .is_some_and(Project::is_projectless);
        self.state.selected_session = None;
        self.sync_voice_scratchpad_capture(cx);
        self.settings_page = None;
        self.sync_right_panel_owner(cx);
        if attention_at_visit {
            self.select_session_fallback(project_id, projectless, window, cx);
        } else if let Some(next_id) = self.next_sidebar_session_from_row(landing_row.unwrap_or(0)) {
            self.request_session_activation(next_id, SessionActivationTransition::Handoff, cx);
        } else {
            self.compose_new_task(project_id, projectless, window, cx);
        }
        self.flash_sidebar_session(self.state.selected_session, cx);
    }

    /// Returns an archived task to the sidebar and search.
    ///
    /// `announce` raises the "Task unarchived" toast with a "View now" jump;
    /// activation-driven unarchives skip it because the task is already
    /// opening.
    pub(super) fn unarchive_session(
        &mut self,
        session_id: Uuid,
        announce: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        if session.archived_at.is_none() {
            return;
        }
        let now = unix_time();
        if let Some(session) = self.state.session_mut(session_id) {
            session.archived_at = None;
            session.updated_at = now;
        }
        self.record_task_metadata(
            session_id,
            waku_protocol::task_metadata::TaskMetadataField::Archive,
        );
        // Restored by any path, it's no longer the palette's undoable
        // archive.
        self.undoable_archive.retain(|id| *id != session_id);
        self.record_action(
            Some(session_id),
            action_predictions::JournalAction::SessionUnarchive,
        );
        // A cached transcript query still counts this departed session.
        self.archived_message_searches.clear();
        // An unarchived session keeps its worktree: a queued cleanup must
        // not fire after the task is back.
        self.pending_workspace_cleanups.remove(&session_id);
        self.clean_archive_workspaces.remove(&session_id);
        // If cleanup already removed the worktree, bring it back now —
        // waiting for the next prompt's restore leaves terminals and file
        // surfaces pointing at a directory that does not exist. A
        // projectless workspace unzips its archive the same way.
        self.restore_missing_worktree(session_id, cx);
        self.restore_archived_projectless_workspace(session_id, cx);
        self.save();
        if announce {
            self.show_unarchived_toast(session_id);
        }
        cx.notify();
    }

    /// Parks a task in the sidebar's Dormant group — the sweep behind the
    /// Option-hover broom and the row menu's "Move to Dormant".
    ///
    /// Follows the archive shape: a live turn or a checkout with uncommitted
    /// or unpushed work confirms through the same dialog, and a clean task
    /// sweeps directly. Unlike archive the session keeps its row — dormant
    /// groups it instead of hiding it.
    pub(super) fn sweep_session(
        &mut self,
        session_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hold_sidebar_peek();
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .filter(|session| session.has_started() && session.archived_at.is_none())
        else {
            return;
        };
        if self.session_dormant_now(session) {
            return;
        }
        let landing_row =
            sidebar::sidebar_session_row_index(&self.sidebar_rows_cached(), session_id);
        let busy = session.is_busy();
        // Same split as archive: only a worktree gets a preview. A local
        // checkout is the user's own git state — sweeping never touches it.
        let Some((workspace, base)) = (match &session.workspace {
            SessionWorkspace::Worktree {
                path, base_branch, ..
            } => Some((path.clone(), base_branch.clone())),
            _ => None,
        }) else {
            if busy && self.archive_dialog.is_none() {
                let focus = self.open_dormant_dialog(
                    session_id,
                    crate::git_commit::ArchivePreview::default(),
                    true,
                    landing_row,
                    cx,
                );
                // Like the other deferred surfaces, focus lands two frames
                // after the modal joins the dispatch tree.
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |window, cx| window.focus(&focus, cx));
                });
            } else if !busy {
                self.finish_sweep_session(session_id, landing_row, window, cx);
            }
            return;
        };
        if self.archive_dialog.is_some() || !self.archive_preview_pending.insert(session_id) {
            return;
        }
        let Some(workspace_client) = self.workspace_client_for_session(session_id) else {
            self.archive_preview_pending.remove(&session_id);
            self.finish_sweep_session(session_id, landing_row, window, cx);
            return;
        };
        let window_handle = window.window_handle();
        cx.spawn(async move |waku, cx| {
            let preview = cx
                .background_executor()
                .spawn(async move {
                    match workspace_client.request(
                        waku_client::WorkspaceOperation::InspectArchivePreview {
                            cwd: workspace,
                            base,
                            eligibility_only: false,
                        },
                    ) {
                        Ok(waku_client::WorkspaceResult::ArchivePreview { preview }) => preview,
                        _ => None,
                    }
                })
                .await;
            let finish = waku
                .update(cx, |waku, cx| {
                    waku.archive_preview_pending.remove(&session_id);
                    // The turn may have settled while the preview was being
                    // inspected — warn only about what is still true now.
                    let busy = waku
                        .state
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .is_some_and(|session| session.is_busy());
                    let preview = preview.unwrap_or_default();
                    if busy || !preview.files.is_empty() || !preview.unpushed_commits.is_empty() {
                        let focus_new_dialog = waku.archive_dialog.is_none();
                        let focus =
                            waku.open_dormant_dialog(session_id, preview, busy, landing_row, cx);
                        Some((focus, focus_new_dialog))
                    } else {
                        None
                    }
                })
                .unwrap_or(None);
            let _ = window_handle.update(cx, move |_, window, cx| {
                match finish {
                    Some((focus, true)) => {
                        // Like the other deferred surfaces, focus lands two
                        // frames after the modal joins the dispatch tree.
                        window.on_next_frame(move |window, _| {
                            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
                        });
                    }
                    Some((_, false)) => {}
                    None => {
                        let _ = waku.update(cx, |waku, cx| {
                            waku.finish_sweep_session(session_id, landing_row, window, cx)
                        });
                    }
                }
            });
        })
        .detach();
    }

    /// The point every sweep path reaches once the checkout proved clean or
    /// the user confirmed. Stamps `dormant_at` as the newest mutation so the
    /// next activity wakes the task, drops the pin, and queues the worktree
    /// for the same snapshot-and-remove archive uses. `landing_row` is the
    /// sidebar position the session's row occupied, so a swept task that was
    /// selected hands selection to the neighbor that slid into its slot —
    /// the same landing archive computes — or a fresh composer when no live
    /// row remains.
    pub(super) fn finish_sweep_session(
        &mut self,
        session_id: Uuid,
        landing_row: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((project_id, is_busy)) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .filter(|session| session.has_started() && session.archived_at.is_none())
            .map(|session| (session.project_id, session.is_busy()))
        else {
            return;
        };
        if is_busy {
            self.cancel_session_turn(session_id, cx);
        }
        self.evict_session_runtime(session_id);
        let was_selected = self.state.selected_session == Some(session_id);
        let projectless = self
            .state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .is_some_and(Project::is_projectless);
        if self
            .pending_session_activation
            .is_some_and(|pending| pending.session_id == session_id)
        {
            self.pending_session_activation = None;
        }
        let now = unix_time();
        if let Some(session) = self.state.session_mut(session_id) {
            session.pinned_at = None;
            session.dormant_at = Some(now);
            session.dormant_exempt_until = None;
            session.updated_at = now;
        }
        self.finish_sidebar_member(sidebar::SidebarSelection::Session(session_id));
        self.record_task_metadata(
            session_id,
            waku_protocol::task_metadata::TaskMetadataField::Placement,
        );
        // The sweep's own teardown goes through the archive drain, so an
        // earlier background sweep's bookkeeping starts over.
        self.dormant_worktrees_swept
            .borrow_mut()
            .remove(&session_id);
        self.queue_archived_workspace_cleanup(session_id, cx);
        if was_selected {
            self.state.selected_session = None;
            self.sync_voice_scratchpad_capture(cx);
            self.settings_page = None;
            // The departing session's strip is already stored; whatever the
            // navigation below lands on gets its own.
            self.sync_right_panel_owner(cx);
            // The row that followed the swept one now sits at its index;
            // dormant rows are never a landing, so the scan skips the swept
            // session wherever its group placed it.
            let next = self.next_sidebar_session_from_row(landing_row.unwrap_or(0));
            if let Some(next_id) = next {
                self.request_session_activation(next_id, SessionActivationTransition::Handoff, cx);
            } else {
                self.compose_new_task(project_id, projectless, window, cx);
            }
        }
        self.save();
        cx.notify();
    }

    /// Wakes tasks back into the ordinary groups: clears the sweep flag,
    /// snoozes auto-dormancy for one threshold period so a still-stale task
    /// does not fold straight back, and restores a worktree the sweep
    /// already removed. Same mutation-then-save shape as pin/archive.
    pub(super) fn restore_dormant_sessions(
        &mut self,
        session_ids: &[Uuid],
        cx: &mut Context<Self>,
    ) {
        self.hold_sidebar_peek();
        let now = unix_time();
        let exempt_until =
            sidebar::dormant_threshold_secs(self.state.dormant_after_days).map(|secs| now + secs);
        let mut changed = false;
        for session_id in session_ids {
            let dormant = self
                .state
                .sessions
                .iter()
                .find(|session| session.id == *session_id)
                .is_some_and(|session| self.session_dormant_now(session));
            if !dormant {
                continue;
            }
            if let Some(session) = self.state.session_mut(*session_id) {
                session.dormant_at = None;
                session.dormant_exempt_until = exempt_until;
                session.updated_at = now;
            }
            self.finish_sidebar_member(sidebar::SidebarSelection::Session(*session_id));
            self.record_task_metadata(
                *session_id,
                waku_protocol::task_metadata::TaskMetadataField::Placement,
            );
            // A queued sweep teardown must not fire once the task is back,
            // and a worktree the sweep already removed comes back now rather
            // than at the next prompt.
            self.pending_workspace_cleanups.remove(session_id);
            self.restore_missing_worktree(*session_id, cx);
            changed = true;
        }
        if changed {
            self.save();
            cx.notify();
        }
    }

    pub(super) fn archive_session_action(
        &mut self,
        _: &ArchiveSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A sidebar multi-selection archives as a batch; each member keeps
        // its own row position for the neighbor-selection fallback.
        // Selected deliverables archive through their daemon alongside the
        // task members.
        let targets = self.sidebar_multi_selection_targets();
        let deliverables = self.sidebar_deliverable_multi_selection_targets();
        if !targets.is_empty() || !deliverables.is_empty() {
            self.archive_sidebar_targets(targets, deliverables, window, cx);
            return;
        }
        if let Some(session_id) = self.composer_session_id() {
            self.archive_session(session_id, window, cx);
        }
    }

    pub(super) fn archive_sidebar_targets(
        &mut self,
        targets: Vec<Uuid>,
        deliverables: Vec<(waku_client::DaemonKey, Uuid)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_intents.batch = Some(Uuid::new_v4());
        let rows = self.sidebar_rows_cached();
        for id in &targets {
            if let Some(row) = sidebar::sidebar_session_row_index(&rows, *id) {
                self.sidebar_intents.landing_rows.insert(*id, row);
            }
        }
        let mut seen = HashSet::new();
        let targets = targets
            .into_iter()
            .filter(|id| seen.insert(*id))
            .collect::<Vec<_>>();
        for id in &targets {
            if self.is_friend_session(*id) {
                continue;
            }
            if !self.state.sessions.iter().any(|session| {
                session.id == *id
                    && session_archivable(
                        session,
                        self.boss_ui
                            .states
                            .values()
                            .any(|state| state.session_id == Some(*id)),
                    )
            }) {
                continue;
            }
            self.sidebar_intents.record(
                self.daemons.session_owner(*id),
                waku_protocol::sidebar_intent::SidebarEdit::Task {
                    id: *id,
                    edit: waku_protocol::task_metadata::TaskMetadataEdit::Archive {
                        archived_at: Some(unix_time()),
                    },
                },
                None,
                true,
            );
        }
        for id in targets {
            self.archive_session(id, window, cx);
        }
        let mut seen = HashSet::new();
        for (key, id) in deliverables
            .into_iter()
            .filter(|target| seen.insert(*target))
        {
            self.set_deliverable_archived(key, id, true, cx);
        }
        self.sidebar_intents.batch = None;
        cx.notify();
    }

    /// Moves a task into or out of the sidebar's top Pinned group.
    ///
    /// Like archiving, the toggle is a mutation: bumping `updated_at` keeps
    /// merge precedence honest so a stale client save cannot resurrect or
    /// clobber the flag. Returns the new pinned state — `None` when the task
    /// was not pinnable — so the ⌘⌥P toast can report what actually changed.
    pub(super) fn toggle_session_pin(
        &mut self,
        session_id: Uuid,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        self.hold_sidebar_peek();
        let Some(pinned) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .filter(|session| session.has_started() && session.archived_at.is_none())
            .map(|session| session.pinned_at.is_some())
        else {
            return None;
        };
        let now = unix_time();
        if let Some(session) = self.state.session_mut(session_id) {
            session.pinned_at = if pinned { None } else { Some(now) };
            session.updated_at = now;
        }
        self.record_task_metadata(
            session_id,
            waku_protocol::task_metadata::TaskMetadataField::Placement,
        );
        self.save();
        cx.notify();
        Some(!pinned)
    }

    /// Lift a received-file session out of quarantine: from here the daemon
    /// accepts prompts for it and the agent may touch the transfer's files.
    /// Same mutation-then-save shape as pin/archive.
    pub(super) fn trust_transfer_session(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        let now = unix_time();
        if let Some(session) = self.state.session_mut(session_id) {
            if !session.quarantined {
                return;
            }
            session.quarantined = false;
            session.updated_at = now;
        }
        self.save();
        cx.notify();
    }

    /// Pin or unpin a batch outright — the multi-selection's uniform result,
    /// where a per-row toggle would leave a mixed set still mixed. Returns
    /// how many tasks actually changed so the ⌘⌥P toast can count them.
    pub(super) fn set_sessions_pinned(
        &mut self,
        session_ids: &[Uuid],
        pinned: bool,
        cx: &mut Context<Self>,
    ) -> usize {
        self.hold_sidebar_peek();
        let now = unix_time();
        let mut changed = 0;
        for session_id in session_ids {
            let Some(current) = self
                .state
                .sessions
                .iter()
                .find(|session| session.id == *session_id)
                .filter(|session| session.has_started() && session.archived_at.is_none())
                .map(|session| session.pinned_at.is_some())
            else {
                continue;
            };
            self.finish_sidebar_member(sidebar::SidebarSelection::Session(*session_id));
            if current == pinned {
                continue;
            }
            if let Some(session) = self.state.session_mut(*session_id) {
                session.pinned_at = pinned.then_some(now);
                session.updated_at = now;
            }
            self.record_task_metadata(
                *session_id,
                waku_protocol::task_metadata::TaskMetadataField::Placement,
            );
            changed += 1;
        }
        if changed > 0 {
            self.save();
            cx.notify();
        }
        changed
    }

    /// The pin chord's confirmation toast — its target is a sidebar row the
    /// composer may not have on screen, so the chord reports what it did.
    /// Menu and click paths mutate through the helpers directly and stay
    /// silent.
    fn show_pin_toast(&mut self, count: usize, pinned: bool, terminal: bool) {
        let message = match (count, pinned, terminal) {
            (1, true, false) => tr!("session.pinned"),
            (1, false, false) => tr!("session.unpinned"),
            (_, true, false) => tr!("session.pinned_many", count = count),
            (_, false, false) => tr!("session.unpinned_many", count = count),
            (_, true, true) => tr!("terminal.pinned"),
            (_, false, true) => tr!("terminal.unpinned"),
        };
        self.show_success_toast(message);
    }

    pub(super) fn toggle_session_pin_action(
        &mut self,
        _: &ToggleSessionPin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The chord pins whichever surface it plausibly means: the
        // full-width terminal while one owns the main area, the right-panel
        // terminal while it holds focus, the selected task otherwise.
        if self.big_picture.is_open() {
            if let Some(session_id) = self.composer_session_id()
                && let Some(pinned) = self.toggle_session_pin(session_id, cx)
            {
                self.show_pin_toast(1, pinned, false);
            }
            return;
        }
        if let Some(terminal_id) = self.selected_terminal {
            if let Some(pinned) = self.toggle_terminal_pin(terminal_id, cx) {
                self.show_pin_toast(1, pinned, true);
            }
            return;
        }
        let focused_terminal = self
            .active_right_panel_surface()
            .and_then(RightPanelSurface::terminal_id)
            .filter(|terminal_id| {
                self.right_panel_terminals
                    .get(terminal_id)
                    .is_some_and(|terminal| terminal.read(cx).focus_handle(cx).is_focused(window))
            });
        if let Some(terminal_id) = focused_terminal {
            if let Some(pinned) = self.toggle_terminal_pin(terminal_id, cx) {
                self.show_pin_toast(1, pinned, true);
            }
            return;
        }
        // A sidebar multi-selection pins as a batch: pin every member unless
        // all are already pinned, in which case the chord unpins the set.
        // Deliverable members pin through their daemon with the same
        // all-or-nothing rule.
        let targets = self.sidebar_multi_selection_targets();
        let deliverables = self.sidebar_deliverable_multi_selection_targets();
        if !targets.is_empty() || !deliverables.is_empty() {
            let pin = targets.iter().any(|session_id| {
                self.state
                    .sessions
                    .iter()
                    .find(|session| session.id == *session_id)
                    .is_some_and(|session| session.pinned_at.is_none())
            }) || deliverables.iter().any(|(key, id)| {
                self.boss_deliverable(*key, *id)
                    .is_some_and(|deliverable| deliverable.pinned_at.is_none())
            });
            let sessions_changed = self.set_sessions_pinned(&targets, pin, cx);
            let mut deliverables_changed = 0;
            for (key, id) in deliverables {
                if self
                    .boss_deliverable(key, id)
                    .is_some_and(|deliverable| deliverable.pinned_at.is_some() != pin)
                {
                    self.set_deliverable_pinned(key, id, pin, cx);
                    deliverables_changed += 1;
                } else if self.boss_deliverable(key, id).is_some() {
                    self.finish_sidebar_member(sidebar::SidebarSelection::Deliverable(key, id));
                }
            }
            // The toast counts the kind it names: tasks first, then
            // deliverables when the batch held no tasks.
            if sessions_changed > 0 {
                self.show_pin_toast(sessions_changed, pin, false);
            } else if deliverables_changed > 0 {
                let message = match (deliverables_changed, pin) {
                    (1, true) => tr!("deliverable.pinned"),
                    (1, false) => tr!("deliverable.unpinned"),
                    (_, true) => tr!("deliverable.pinned_many", count = deliverables_changed),
                    (_, false) => tr!("deliverable.unpinned_many", count = deliverables_changed),
                };
                self.show_success_toast(message);
            }
            return;
        }
        if let Some(session_id) = self.state.selected_session
            && let Some(pinned) = self.toggle_session_pin(session_id, cx)
        {
            self.show_pin_toast(1, pinned, false);
        }
    }

    pub(super) fn new_session_action(
        &mut self,
        _: &NewSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // In Big Picture a new task is the untargeted composer: peel an armed
        // card off and drop the caret in the field.
        if self.big_picture.is_open() {
            self.set_big_picture_target(None, cx);
            let focus_handle = self.composer_focus(cx);
            window.focus(&focus_handle, cx);
            cx.notify();
            return;
        }
        self.settings_page = None;
        // On the Projects page the destination is the project on screen,
        // not the session the page covers — the page keeps it selected
        // underneath like every other page does.
        let project_id = self
            .projects_page
            .or(self.focused_project_id())
            .or(self.state.selected_project);
        self.open_new_task_for_project(project_id, window, cx);
    }

    pub(super) fn open_new_task_for_project(
        &mut self,
        project_id: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current_project = project_id
            .and_then(|id| self.state.projects.iter().find(|project| project.id == id))
            .map(|project| (project.id, project.is_projectless()));
        match current_project {
            Some((_, true)) => self.create_projectless_session(cx),
            Some((project_id, false)) => {
                if let Some(session_id) = self.session_navigation.remembered_new_task(
                    &self.state.sessions,
                    project_id,
                    |session| self.session_is_boss_managed(session),
                ) {
                    self.select_session(session_id, cx);
                } else {
                    self.create_session_for(project_id, self.state.last_provider, cx);
                }
            }
            None => self.create_projectless_session(cx),
        }
        let focus_handle = self.composer_focus(cx);
        window.focus(&focus_handle, cx);
    }

    /// The palette's "New incognito task": same destination rules as
    /// `new_session_action`, but the draft is always fresh — the standing
    /// draft may already hold persisted text — and starts off the record.
    pub(super) fn new_incognito_session_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let return_focus = self.composer_focus(cx);
        if self.require_incognito_disclosure(
            crate::app::incognito_dialog::IncognitoDisclosureAction::NewTask,
            return_focus,
            cx,
        ) {
            return;
        }
        if self.big_picture.is_open() {
            self.set_big_picture_target(None, cx);
            self.big_picture.new_task_incognito = true;
            let focus_handle = self.composer_focus(cx);
            window.focus(&focus_handle, cx);
            cx.notify();
            return;
        }
        self.settings_page = None;
        let current_project = self
            .projects_page
            .or(self.focused_project_id())
            .or(self.state.selected_project)
            .and_then(|id| self.state.projects.iter().find(|project| project.id == id))
            .map(|project| (project.id, project.is_projectless()));
        match current_project {
            Some((_, true)) => self.create_incognito_projectless_session(cx),
            Some((project_id, false)) => {
                self.create_incognito_session_for(project_id, self.state.last_provider, cx);
            }
            None => self.create_incognito_projectless_session(cx),
        }
        let focus_handle = self.composer_focus(cx);
        window.focus(&focus_handle, cx);
    }

    /// "New task in same worktree": hand the selected task's materialized
    /// worktree to the project's next draft. The palette only offers this
    /// while the selected task has one; the lookup repeats here because the
    /// clicked item is a snapshot.
    pub(super) fn new_task_in_same_worktree(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_task_in_same_worktree_inner(false, window, cx);
    }

    /// The incognito counterpart — a fresh off-the-record draft bound to the
    /// same worktree.
    pub(super) fn new_incognito_task_in_same_worktree(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let return_focus = self.composer_focus(cx);
        if self.require_incognito_disclosure(
            crate::app::incognito_dialog::IncognitoDisclosureAction::SameWorktree,
            return_focus,
            cx,
        ) {
            return;
        }
        self.new_task_in_same_worktree_inner(true, window, cx);
    }

    fn new_task_in_same_worktree_inner(
        &mut self,
        incognito: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_page = None;
        let Some((project_id, workspace)) =
            self.selected_session()
                .and_then(|session| match &session.workspace {
                    workspace @ SessionWorkspace::Worktree { .. } if session.has_started() => {
                        Some((session.project_id, workspace.clone()))
                    }
                    _ => None,
                })
        else {
            return;
        };
        self.bind_new_draft_to_worktree(project_id, workspace, incognito, window, cx);
    }

    /// "New task in…": a task draft in the picked directory. An existing
    /// project at that path is reused; anything else becomes a temporary
    /// project — in the catalog while it has tasks, swept once none do.
    pub(super) fn create_task_in_directory(
        &mut self,
        path: PathBuf,
        incognito: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_page = None;
        let project_id = self.task_project_for_directory(path);
        if incognito {
            self.create_incognito_session_for(project_id, self.state.last_provider, cx);
        } else {
            self.create_session_for(project_id, self.state.last_provider, cx);
        }
        let focus = self.composer_focus(cx);
        window.focus(&focus, cx);
    }

    /// Start a fresh task in the checkout that owns a stopped Git operation.
    pub(super) fn create_conflict_resolution_task(
        &mut self,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Uuid {
        self.settings_page = None;
        let project_id = self.task_project_for_directory(path);
        self.create_fresh_local_session_for(project_id, self.state.last_provider, cx)
    }

    fn task_project_for_directory(&mut self, path: PathBuf) -> Uuid {
        match self
            .state
            .projects
            .iter()
            .find(|project| project.path == path)
        {
            Some(project) => project.id,
            None => {
                let mut project = Project::from_path(path);
                project.temporary = true;
                project.bookmark = crate::bookmarks::create(&project.path);
                let project_id = project.id;
                self.state.projects.push(project);
                Project::resolve_display_names(&mut self.state.projects);
                project_id
            }
        }
    }

    /// "New task in…" → "No project": a task draft bound to no project —
    /// draft reuse and workspace provisioning live in
    /// `create_projectless_session_inner`.
    pub(super) fn create_projectless_task(
        &mut self,
        incognito: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_page = None;
        if incognito {
            self.create_incognito_projectless_session(cx);
        } else {
            self.create_projectless_session(cx);
        }
        let focus = self.composer_focus(cx);
        window.focus(&focus, cx);
    }

    /// Flips a project's starred flag. The mutation rides the ordinary
    /// `SaveTaskState` partition, so a remote-owned project's star reaches
    /// its owning daemon on the same save as a local one's.
    pub(super) fn toggle_project_starred(&mut self, project_id: Uuid, cx: &mut Context<Self>) {
        let Some(project) = self
            .state
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        else {
            return;
        };
        project.starred = !project.starred;
        self.save();
        cx.notify();
    }

    /// The project's new-task draft — an unstarted one it already had, or a
    /// fresh session — bound to a materialized worktree, with the composer
    /// focused. The draft owns the checkout from there.
    pub(super) fn bind_new_draft_to_worktree(
        &mut self,
        project_id: Uuid,
        workspace: SessionWorkspace,
        incognito: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if incognito {
            self.create_incognito_session_for(project_id, self.state.last_provider, cx);
        } else {
            self.create_session_for(project_id, self.state.last_provider, cx);
        }
        if let Some(session_id) = self.state.selected_session
            && let Some(session) = self.state.session_mut(session_id)
            && !session.has_started()
        {
            session.workspace = workspace;
            self.save();
        }
        let focus = self.composer_focus(cx);
        window.focus(&focus, cx);
    }

    pub(super) fn new_project_action(
        &mut self,
        _: &NewProject,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_project(cx);
    }

    pub(super) fn open_settings_action(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Re-invoking while settings is already open records a visit to
        // the root page like any other, so the way back to the pane it
        // interrupted stays reachable; a closed settings starts a fresh
        // pane history inside `open_settings_page`.
        self.open_settings_page(SettingsPage::General, window, cx);
        // Sparkle owns this value and its consent prompt can flip it outside
        // the settings UI, so re-mirror it each time settings opens.
        self.automatic_updates_enabled = cx
            .try_global::<crate::updater::UpdaterState>()
            .and_then(|updater| updater.0.as_ref())
            .is_some_and(|updater| updater.automatically_checks_for_updates());
        // Warm the Usage page's transcript scan while the user is still on
        // General, so clicking Usage lands on data instead of a spinner.
        self.ensure_usage_history(false, cx);
        // The search field holds real focus for the whole settings visit —
        // typing filters immediately, and up/down step through the pages.
        let focus = self.settings_search.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn toggle_sidebar_action(
        &mut self,
        _: &ToggleSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_sidebar_visible(!self.sidebar_visible, cx);
    }

    pub(super) fn toggle_right_panel_action(
        &mut self,
        _: &ToggleRightPanel,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hold_sidebar_peek();
        self.set_right_panel_visible(!self.right_panel_visible, cx);
    }

    pub(super) fn toggle_fps_counter_action(
        &mut self,
        _: &ToggleFpsCounter,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fps_counter_visible = !self.fps_counter_visible;
        cx.notify();
    }

    pub(super) fn set_sidebar_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.sidebar_visible == visible {
            return;
        }
        self.sidebar_visible = visible;
        self.sidebar_slide = self.begin_panel_slide(self.sidebar_rendered_width, cx);
        self.persist_panel_layout();
        cx.notify();
    }

    /// A toggle's slide, starting from the width the panel currently occupies
    /// so an interrupted one reverses from where its edge actually is.
    /// Reduce-motion gets `None`: the panel simply appears at its new width,
    /// and no frames are scheduled for it.
    pub(super) fn begin_panel_slide(&self, from: f32, cx: &App) -> Option<motion::WidthTween> {
        (!cx.reduce_motion()).then(|| motion::WidthTween::new(from))
    }

    pub(super) fn set_right_panel_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        // Opening the panel counts as focusing it — the surface's own
        // keybindings are live from the first keystroke.
        let opening = visible && !self.right_panel_visible;
        if visible {
            self.request_active_terminal_focus();
            // The Git panel shares this slot: opening the right panel
            // dismisses it without touching its width or slide.
            if self.git_panel_visible {
                self.close_git_panel_state();
            }
        } else {
            self.right_panel_pending_focus = None;
            self.right_panel_pending_terminal_focus = None;
            self.right_panel_pending_browser_focus = None;
        }
        if self.right_panel_visible == visible {
            return;
        }
        self.right_panel_visible = visible;
        self.right_panel_slide = self.begin_panel_slide(self.right_panel_rendered_width, cx);
        if opening {
            if self.active_right_panel_surface() == Some(&RightPanelSurface::BossCommits) {
                self.refresh_boss_commits(cx);
            }
            let surface = self
                .active_right_panel_surface()
                .map(RightPanelSurface::kind)
                .unwrap_or("none");
            self.analytics
                .track(crate::analytics::Event::RightPanelOpened { surface });
            self.request_active_browser_focus();
            self.request_active_file_focus();
            if self.right_panel_pending_terminal_focus.is_none()
                && self.right_panel_pending_browser_focus.is_none()
                && self.right_panel_pending_file_focus.is_none()
            {
                // The diff's file tree is a focusable surface in its own
                // right — its rows move with the arrow keys — so it takes
                // the landing; every other surface without a focusable
                // body falls back to the panel container.
                self.right_panel_pending_focus = Some(
                    if self.active_right_panel_surface() == Some(&RightPanelSurface::Diff) {
                        self.transcript_control_focus("right-panel-diff-tree", cx)
                    } else {
                        self.right_panel_focus.clone()
                    },
                );
            }
        }
        self.persist_panel_layout();
        cx.notify();
    }

    pub(super) fn persist_panel_layout(&mut self) {
        self.state.sidebar_visible = self.sidebar_visible;
        // A page that mounts no strip (Automations, Inbox) leaves
        // the panel hidden; its value must not overwrite the user's real one.
        if !matches!(
            self.right_panel_live_owner,
            RightPanelOwner::Boss(_)
                | RightPanelOwner::Automations
                | RightPanelOwner::Inbox
                | RightPanelOwner::ProjectFiles(_)
        ) {
            self.state.right_panel_visible = self.right_panel_visible;
        }
        // The Git panel's open flag parks with the owner's strip — it
        // persists through `state.right_panel_sessions`, not globally.
        self.state.sidebar_width = self.sidebar_width;
        self.state.right_panel_width = self.right_panel_width;
        self.state.boss_deliverable_width = self.boss_deliverable_width;
        self.state.git_panel_width = self.git_panel_width;
        self.state.git_panel_top_height = self.git_panel_top_height;
        self.save();
    }

    /// Mirror the live window frame into persisted state; disk waits for the
    /// app-quit save (any other `save` carries the frame along for free).
    /// macOS reports a zoomed window as `Windowed` with screen-filling bounds,
    /// so while maximized (and while fullscreen) the last floating frame is
    /// kept as the restore size — and the display it was captured on — and
    /// only the flag advances.
    pub(super) fn capture_window_state(&mut self, window: &Window, cx: &App) {
        // Bounds also change when the OS relocates the window — a monitor
        // unplugged, a display asleep. Those moves are not the user's; like
        // Zed, only capture while the window is the active one.
        if !window.is_window_active() {
            return;
        }
        let previous = self.state.window_state;
        let display = window.display(cx).and_then(|display| display.uuid().ok());
        self.state.window_state = Some(match window.window_bounds() {
            WindowBounds::Fullscreen(restore) => {
                previous.unwrap_or_else(|| persisted_window_state(restore, false, display))
            }
            WindowBounds::Maximized(restore) => persisted_window_state(restore, true, display),
            WindowBounds::Windowed(bounds) if window.is_maximized() => PersistedWindowState {
                maximized: true,
                ..previous.unwrap_or_else(|| persisted_window_state(bounds, true, display))
            },
            WindowBounds::Windowed(bounds) => persisted_window_state(bounds, false, display),
        });
    }

    /// The width each panel lays its content out at. A panel mid-slide counts
    /// as on screen and keeps its full width here: the slide narrows the
    /// container that clips it, so nothing inside reflows on the way out.
    /// What the panel actually occupies this frame is
    /// [`Waku::sidebar_rendered_width`] / [`Waku::right_panel_rendered_width`];
    /// the right slot's surface reads [`Waku::right_panel_content_width`],
    /// which this settles to except while the sidebar travels.
    pub(super) fn effective_panel_widths(&self, window: &Window) -> (f32, f32) {
        fitted_panel_widths(
            f32::from(window.viewport_size().width),
            self.sidebar_visible || self.sidebar_slide.is_some(),
            self.right_panel_content_visible()
                || self.git_panel_visible
                || (self.right_panel_slide.is_some()
                    && self.live_deliverable_page().is_none()
                    && self.boss_ui.page.is_none()),
            self.sidebar_width,
            self.right_panel_slot_width(),
        )
    }

    pub(super) fn begin_panel_resize(
        &mut self,
        target: PanelResizeTarget,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (sidebar_width, right_panel_width) = self.effective_panel_widths(window);
        // A drag tracks the pointer directly; whatever slide was still
        // finishing would fight it for the same edge.
        let start_size = match target {
            PanelResizeTarget::Sidebar => {
                self.sidebar_slide = None;
                // Settings paints its own sidebar even while the workspace's
                // is hidden — the drag starts from what is on screen.
                self.sidebar_width = if self.settings_page.is_some() {
                    self.settings_sidebar_width(window)
                } else {
                    sidebar_width
                };
                crate::platform::set_sidebar_material_width(window, self.sidebar_width);
                self.sidebar_width
            }
            PanelResizeTarget::RightPanel => {
                self.right_panel_slide = None;
                *self.right_panel_slot_width_mut() = right_panel_width;
                right_panel_width
            }
            PanelResizeTarget::FileTree => {
                let right_panel_width = if self.panel_fullscreen_active() {
                    self.panel_fullscreen_rendered_width
                } else {
                    right_panel_width
                };
                let width =
                    fitted_file_tree_width(right_panel_width, self.right_panel_file_tree_width);
                self.right_panel_file_tree_width = width;
                width
            }
            PanelResizeTarget::GitPanelTop => fitted_git_panel_top_height(
                f32::from(window.viewport_size().height),
                self.git_panel_top_height,
            ),
        };
        self.panel_resize_drag = Some(PanelResizeDrag {
            target,
            start_mouse_x: f32::from(event.position.x),
            start_mouse_y: f32::from(event.position.y),
            start_size,
        });
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn resize_panel_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.panel_resize_drag else {
            return;
        };
        let viewport_width = f32::from(window.viewport_size().width);
        let (sidebar_width, right_panel_width) = self.effective_panel_widths(window);
        let delta = f32::from(event.position.x) - drag.start_mouse_x;
        match drag.target {
            PanelResizeTarget::Sidebar => {
                let maximum = SIDEBAR_MAX_WIDTH
                    .min(viewport_width - MAIN_PANEL_MIN_WIDTH - right_panel_width)
                    .max(SIDEBAR_MIN_WIDTH);
                let width = (drag.start_size + delta).clamp(SIDEBAR_MIN_WIDTH, maximum);
                if (self.sidebar_width - width).abs() < 0.5 {
                    return;
                }
                self.sidebar_width = width;
                crate::platform::set_sidebar_material_width(window, width);
            }
            PanelResizeTarget::RightPanel => {
                let maximum = RIGHT_PANEL_MAX_WIDTH
                    .min(viewport_width - MAIN_PANEL_MIN_WIDTH - sidebar_width)
                    .max(RIGHT_PANEL_MIN_WIDTH);
                let width = (drag.start_size - delta).clamp(RIGHT_PANEL_MIN_WIDTH, maximum);
                let stored = self.right_panel_slot_width_mut();
                if (*stored - width).abs() < 0.5 {
                    return;
                }
                *stored = width;
            }
            PanelResizeTarget::FileTree => {
                let right_panel_width = if self.panel_fullscreen_active() {
                    self.panel_fullscreen_rendered_width
                } else {
                    right_panel_width
                };
                let maximum = FILE_TREE_MAX_WIDTH
                    .min(right_panel_width - FILE_EDITOR_MIN_WIDTH)
                    .max(FILE_TREE_MIN_WIDTH);
                let width = (drag.start_size - delta).clamp(FILE_TREE_MIN_WIDTH, maximum);
                if (self.right_panel_file_tree_width - width).abs() < 0.5 {
                    return;
                }
                self.right_panel_file_tree_width = width;
            }
            PanelResizeTarget::GitPanelTop => {
                let delta = f32::from(event.position.y) - drag.start_mouse_y;
                let height = fitted_git_panel_top_height(
                    f32::from(window.viewport_size().height),
                    drag.start_size + delta,
                );
                if delta.abs() >= 1.0
                    && let Some(panel) = self.git_panel.as_mut()
                {
                    panel.history_maximized = false;
                    panel.expand_clean = true;
                }
                if (self.git_panel_top_height - height).abs() < 0.5 {
                    return;
                }
                self.git_panel_top_height = height;
            }
        }
        cx.notify();
    }

    pub(super) fn finish_panel_resize(
        &mut self,
        event: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left
            && let Some(drag) = self.panel_resize_drag.take()
        {
            if !matches!(drag.target, PanelResizeTarget::FileTree) {
                self.persist_panel_layout();
            }
            cx.notify();
        }
    }

    /// Where the main column's back/forward history currently sits — the
    /// Projects, Automations, and Inbox pages while one claims the
    /// column, then the selected task's transcript, then the full-width
    /// terminal that parked it.
    pub(super) fn navigation_location(&self) -> Option<NavigationLocation> {
        if let Some((key, tab)) = self.boss_ui.page {
            Some(NavigationLocation::BossPage(key, tab))
        } else if self.automations_page {
            Some(NavigationLocation::AutomationsPage)
        } else if let Some(project_id) = self.projects_page {
            Some(NavigationLocation::ProjectsPage(project_id))
        } else if self.notifications.open {
            Some(NavigationLocation::Inbox)
        // The preview page ranks below the pages and above the transcript,
        // matching the render order — a page opened over a live deliverable
        // view is the surface history reports.
        } else if let Some((key, deliverable_id)) = self.live_deliverable_page() {
            Some(NavigationLocation::Deliverable(key, deliverable_id))
        } else if let Some(session_id) = self.state.selected_session {
            Some(NavigationLocation::Task(session_id))
        } else {
            self.selected_terminal.map(NavigationLocation::Terminal)
        }
    }

    /// Whether the session surface — a task transcript or the New Task
    /// composer — owns the main column. The pages (Projects,
    /// Automations, Inbox), a full-width terminal, and the Settings
    /// window each claim it instead; a page joining the family sets its
    /// flag here and clears the rest in its `show_*`, the contract they
    /// all share.
    pub(super) fn session_surface_active(&self) -> bool {
        self.settings_page.is_none()
            && self.selected_terminal.is_none()
            && !self.automations_page
            && self.boss_ui.page.is_none()
            && self.projects_page.is_none()
            && !self.notifications.open
    }

    /// Drop page targets whose project is gone — or whose experiment is off;
    /// a stale entry would leave a live-looking button that does nothing.
    pub(super) fn prune_navigation_stack(
        projects: &[Project],
        projects_page_enabled: bool,
        automations_enabled: bool,
        github_inbox_enabled: bool,
        stack: &mut Vec<NavigationLocation>,
    ) {
        loop {
            match stack.last() {
                Some(NavigationLocation::ProjectsPage(project_id))
                    if !(projects_page_enabled
                        && projects.iter().any(|project| {
                            project.id == *project_id && !project.is_projectless()
                        })) => {}
                Some(NavigationLocation::AutomationsPage) if automations_enabled => break,
                Some(NavigationLocation::AutomationsPage) => {}
                Some(NavigationLocation::Inbox) if github_inbox_enabled => break,
                Some(NavigationLocation::Inbox) => {}
                _ => break,
            }
            stack.pop();
        }
    }

    /// Drop leading task targets a hop can never leave on a different
    /// surface. A missing task or a duplicate of the visible task
    /// would otherwise swallow a navigation action.
    fn drop_dead_navigation_targets(&mut self, current: NavigationLocation, back: bool) {
        let current_task = match current {
            NavigationLocation::Task(id) => Some(id),
            _ => None,
        };
        loop {
            let target = if back {
                self.session_navigation.back_target()
            } else {
                self.session_navigation.forward_target()
            };
            let dead = match target {
                Some(NavigationLocation::Task(id)) => {
                    Some(id) == current_task || !self.state.sessions.iter().any(|session| session.id == id)
                }
                _ => false,
            };
            if !dead {
                return;
            }
            if back {
                self.session_navigation.back.pop();
            } else {
                self.session_navigation.forward.pop();
            }
        }
    }

    pub(super) fn navigate_back_action(
        &mut self,
        _: &NavigateBack,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.big_picture.is_open() {
            return;
        }
        if self.settings_page.is_some() {
            // Pane history first; running out — or the results column being
            // up — keeps back's old job of leaving settings.
            if self.navigate_settings_history(true, window, cx) {
                return;
            }
            let departed = self.current_settings_entry();
            self.settings_page = None;
            self.sync_voice_briefing_navigation();
            if let Some(session_id) = self.state.selected_session {
                self.maybe_voice_brief(session_id, cx);
            }
            // Leaving through back is a real hop: consume the surface the
            // visit pushed on open and park the departing pane where the
            // forward hop back in picks it up. When the recorded surface
            // is gone, skip the marker rather than pop an unrelated entry.
            if let Some(departed) = departed
                && let Some(underneath) = self.navigation_location()
                && self.session_navigation.back_target() == Some(underneath)
            {
                let _ = self
                    .session_navigation
                    .go_back(NavigationLocation::Settings);
                self.settings_navigation.leave(departed);
            }
            let focus_handle = self.composer_focus(cx);
            window.focus(&focus_handle, cx);
            cx.notify();
            return;
        }

        Self::prune_navigation_stack(
            &self.state.projects,
            self.state.projects_page_enabled,
            self.state.automations_enabled,
            self.state.github.inbox_enabled,
            &mut self.session_navigation.back,
        );
        let Some(current) = self.navigation_location() else {
            return;
        };
        self.drop_dead_navigation_targets(current, true);
        match self.session_navigation.back_target() {
            Some(NavigationLocation::Task(target)) => {
                self.navigate_to_session(
                    target,
                    SessionActivationTransition::Back { from: current },
                    cx,
                );
            }
            Some(NavigationLocation::Terminal(target)) => {
                let _ = self.session_navigation.go_back(current);
                self.activate_terminal(target, false, window, cx);
            }
            Some(NavigationLocation::ProjectsPage(project_id)) => {
                let _ = self.session_navigation.go_back(current);
                self.show_projects_page(project_id, window, cx);
            }
            Some(NavigationLocation::AutomationsPage) => {
                let _ = self.session_navigation.go_back(current);
                self.show_automations_page(window, cx);
            }
            Some(NavigationLocation::BossPage(key, tab)) => {
                let _ = self.session_navigation.go_back(current);
                self.show_boss_page(key, tab, window, cx);
            }
            Some(NavigationLocation::Deliverable(key, deliverable_id)) => {
                let _ = self.session_navigation.go_back(current);
                self.show_deliverable_page(key, deliverable_id, cx);
            }
            Some(NavigationLocation::Inbox) => {
                let _ = self.session_navigation.go_back(current);
                self.show_inbox(window, cx);
            }
            // The settings overlay never enters `back` — the surface it
            // opened over holds that slot.
            Some(NavigationLocation::Settings) | None => {}
        }
    }

    pub(super) fn navigate_forward_action(
        &mut self,
        _: &NavigateForward,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.big_picture.is_open() {
            return;
        }
        if self.settings_page.is_some() {
            self.navigate_settings_history(false, window, cx);
            return;
        }

        Self::prune_navigation_stack(
            &self.state.projects,
            self.state.projects_page_enabled,
            self.state.automations_enabled,
            self.state.github.inbox_enabled,
            &mut self.session_navigation.forward,
        );
        let Some(current) = self.navigation_location() else {
            return;
        };
        self.drop_dead_navigation_targets(current, false);
        match self.session_navigation.forward_target() {
            Some(NavigationLocation::Task(target)) => {
                self.navigate_to_session(
                    target,
                    SessionActivationTransition::Forward { from: current },
                    cx,
                );
            }
            Some(NavigationLocation::Terminal(target)) => {
                let _ = self.session_navigation.go_forward(current);
                self.activate_terminal(target, false, window, cx);
            }
            Some(NavigationLocation::ProjectsPage(project_id)) => {
                let _ = self.session_navigation.go_forward(current);
                self.show_projects_page(project_id, window, cx);
            }
            Some(NavigationLocation::AutomationsPage) => {
                let _ = self.session_navigation.go_forward(current);
                self.show_automations_page(window, cx);
            }
            Some(NavigationLocation::BossPage(key, tab)) => {
                let _ = self.session_navigation.go_forward(current);
                self.show_boss_page(key, tab, window, cx);
            }
            Some(NavigationLocation::Deliverable(key, deliverable_id)) => {
                let _ = self.session_navigation.go_forward(current);
                self.show_deliverable_page(key, deliverable_id, cx);
            }
            Some(NavigationLocation::Inbox) => {
                let _ = self.session_navigation.go_forward(current);
                self.show_inbox(window, cx);
            }
            Some(NavigationLocation::Settings) => {
                // Back out of settings parked the departing pane on the
                // settings forward stack; re-entering lands on it with the
                // pane history intact.
                if let Some(entry) = self.settings_navigation.forward.pop() {
                    let _ = self.session_navigation.go_forward(current);
                    // Set the page before `show_settings_page` so the
                    // Keybindings divert doesn't mistake the re-entry for a
                    // fresh visit and clear the pane stacks.
                    self.settings_page = Some(entry.page);
                    self.show_settings_page(entry.page, entry.offset, window, cx);
                } else {
                    // A marker without its parked pane reopens nothing —
                    // drop it so forward isn't wedged on a dead hop.
                    self.session_navigation.forward.pop();
                }
            }
            None => {}
        }
    }

    /// ⌘D visits unread tasks in sidebar order, then cycles through idle
    /// tasks. Rapid presses show each candidate once per sweep even when a
    /// brief visit leaves its unread marker in place.
    pub(super) fn go_to_next_unread_completion_action(
        &mut self,
        _: &GoToNextUnreadCompletion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.sidebar_rows_cached();
        let selected = self.state.selected_session;
        let pending = self
            .pending_session_activation
            .map(|pending| pending.session_id);
        let dormant = dormant_session_ids(&self.state.sessions, self.state.dormant_after_days);
        match self.next_unread_sweep_target(&rows, selected, pending, &dormant) {
            Some(target) => {
                // Deliverables land in a boss chat, which has no session row.
                let flash_target = match target {
                    UnreadTarget::Session(session_id)
                        if sidebar::sidebar_jump_skips_session(
                            &rows,
                            pending.or(selected),
                            session_id,
                        ) =>
                    {
                        Some(session_id)
                    }
                    _ => None,
                };
                self.flash_sidebar_session(flash_target, cx);
                self.go_to_unread_target(target, window, cx);
            }
            None => self.new_session_action(&NewSession, window, cx),
        }
    }

    pub(super) fn flash_sidebar_session(
        &mut self,
        session_id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_jump_flash_generation = self.sidebar_jump_flash_generation.wrapping_add(1);
        let generation = self.sidebar_jump_flash_generation;
        self.sidebar_jump_flash = session_id
            .filter(|_| self.sidebar_visible && !self.big_picture.is_open())
            .map(|id| (id, generation));
        if let Some(flash) = self.sidebar_jump_flash {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(450))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.sidebar_jump_flash == Some(flash) {
                        this.sidebar_jump_flash = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Where ⌘D would land right now: a press more than
    /// `UNREAD_SWEEP_TIMEOUT` after the last retires the seen set and
    /// sweeps fresh, then the on-screen and in-flight sessions count as
    /// shown so the rotation cannot turn straight back onto either. The
    /// topmost unread completion leads, then the idle rotation skips what
    /// a live sweep has shown; a sweep that has seen everything restarts
    /// clean.
    fn next_unread_sweep_target(
        &mut self,
        rows: &[sidebar::SidebarRow],
        selected: Option<Uuid>,
        pending: Option<Uuid>,
        dormant: &HashSet<Uuid>,
    ) -> Option<UnreadTarget> {
        if self
            .unread_sweep_at
            .is_none_or(|at| unix_time().saturating_sub(at) >= UNREAD_SWEEP_TIMEOUT.as_secs())
        {
            self.unread_sweep_visited.clear();
        }
        self.unread_sweep_at = Some(unix_time());
        self.unread_sweep_visited
            .extend([selected, pending].into_iter().flatten());
        let sweep = self.live_unread_sweep();
        let mut target = next_attention_target(
            &self.state.sessions,
            &self.state.projects,
            &self.state.unseen_completions,
            &self.boss_ui.states,
            rows,
            selected,
            pending,
            dormant,
            sweep,
            None,
            self.state.starred_idle_before_unseen,
            self.state.prefer_starred_when_nothing_unread,
        );
        if target.is_none() && sweep.is_some() {
            // The sweep has shown everything navigable — restart it clean.
            self.unread_sweep_visited.clear();
            target = next_attention_target(
                &self.state.sessions,
                &self.state.projects,
                &self.state.unseen_completions,
                &self.boss_ui.states,
                rows,
                selected,
                pending,
                dormant,
                None,
                None,
                self.state.starred_idle_before_unseen,
                self.state.prefer_starred_when_nothing_unread,
            );
        }
        // The seen set is session ids: a deliverable records the boss chat
        // it landed on, when that chat exists.
        if let Some(session_id) = target.and_then(|target| target.session_id(&self.boss_ui.states))
        {
            self.unread_sweep_visited.insert(session_id);
        }
        target
    }

    /// Shared landing for the unread-jump actions. With the overlay up the
    /// jump arms the card when it is on the grid and exits to the task when
    /// it is not — either way it never rewrites the selection invisibly
    /// behind the scrim. A deliverable lands like its row click: marked
    /// viewed, armed on its boss chat's composer, preview page mounted.
    fn go_to_unread_target(
        &mut self,
        target: UnreadTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match target {
            UnreadTarget::Session(session_id) => session_id,
            UnreadTarget::Deliverable(key, deliverable_id) => {
                if self.big_picture.is_open() {
                    self.close_big_picture(window, cx);
                }
                self.settings_page = None;
                self.open_deliverable_task(key, deliverable_id, cx);
                return;
            }
        };
        if self.big_picture.is_open() {
            if self.big_picture_card_visible(target) {
                self.arm_big_picture_card(target, cx);
            } else {
                self.close_big_picture(window, cx);
                self.select_session(target, cx);
            }
            return;
        }
        self.settings_page = None;
        self.navigate_to_session(target, SessionActivationTransition::Visit, cx);
    }

    /// The ⌘D sweep's seen set while the sweep is live — `None` once the
    /// last press ages past `UNREAD_SWEEP_TIMEOUT`, when the next press
    /// retires the set and sweeps fresh. The unread-completion bell reads
    /// it to preview the press's real landing.
    pub(super) fn live_unread_sweep(&self) -> Option<&HashSet<Uuid>> {
        let live = self
            .unread_sweep_at
            .is_some_and(|at| unix_time().saturating_sub(at) < UNREAD_SWEEP_TIMEOUT.as_secs());
        (live && !self.unread_sweep_visited.is_empty()).then_some(&self.unread_sweep_visited)
    }

    /// Context-menu "Mark as unread": the task rejoins the unseen-completion
    /// set — sidebar dot, GoToNextUnreadCompletion candidate — on demand,
    /// where `mark_unseen_turn_settled` only stamps off-screen finishes.
    /// Stamping now orders it newest. Returns whether the stamp landed —
    /// `false` for a task that has not started — so the ⌘⌥U/⌘⇧D toast only
    /// confirms a real change.
    pub(super) fn mark_session_unread(&mut self, session_id: Uuid, cx: &mut Context<Self>) -> bool {
        if !self
            .state
            .sessions
            .iter()
            .any(|session| session.id == session_id && session.has_started())
        {
            return false;
        }
        self.finish_sidebar_member(sidebar::SidebarSelection::Session(session_id));
        self.unread_sweep_visited.remove(&session_id);
        self.state
            .unseen_completions
            .insert(session_id, unix_time());
        self.queue_task_completion_read(session_id, false, false, cx);
        self.save();
        cx.notify();
        true
    }

    /// Command palette "Mark all tasks as read": drains the unseen-completion
    /// set in one pass — the same stamps selection clears one row at a time.
    pub(super) fn mark_all_sessions_read(&mut self, cx: &mut Context<Self>) {
        if self.state.unseen_completions.is_empty() {
            return;
        }
        let unseen: Vec<_> = self.state.unseen_completions.keys().copied().collect();
        for id in unseen {
            self.queue_task_completion_read(id, true, false, cx);
        }
        self.state.unseen_completions.clear();
        self.sweep_visited.clear();
        self.sweep_target = None;
        self.save();
        cx.notify();
    }

    /// ⌘⇧D: "I'll come back to this later — show me the next most important
    /// thing." The viewed task joins the chain's seen set, so consecutive
    /// presses can never revisit it or any earlier landing, then the jump
    /// picks ⌘D's target — the topmost unread completion, then the idle
    /// rotation — minus everything the chain has shown. The departure
    /// re-stamps the task unread only when it is non-busy and it carried an
    /// unseen stamp on arrival or settled a turn while on screen: parking
    /// preserves a dot the user never read, but never manufactures one for
    /// a task that was already read. A sidebar multi-selection makes the
    /// chord a no-op. The chain ends when an activation arrives from
    /// anywhere but this jump.
    pub(super) fn mark_unread_and_go_to_next_idle_action(
        &mut self,
        _: &MarkUnreadAndGoToNextIdle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sidebar_multi_selection.is_empty() {
            return;
        }
        let mut stamped = 0;
        if let Some(session_id) = self.composer_session_id() {
            self.sweep_visited.insert(session_id);
            let non_busy = self
                .state
                .sessions
                .iter()
                .any(|session| session.id == session_id && !session.is_busy());
            let parked_unread = self.unread_when_selected == Some(session_id)
                || self.turn_settled_while_visible == Some(session_id);
            if non_busy && parked_unread {
                stamped += self.mark_session_unread(session_id, cx) as usize;
            }
        }
        self.show_unread_toast(stamped);
        let rows = self.sidebar_rows_cached();
        let selected = self.state.selected_session;
        let pending = self
            .pending_session_activation
            .map(|pending| pending.session_id);
        let dormant = dormant_session_ids(&self.state.sessions, self.state.dormant_after_days);
        let target = next_attention_target(
            &self.state.sessions,
            &self.state.projects,
            &self.state.unseen_completions,
            &self.boss_ui.states,
            &rows,
            selected,
            pending,
            &dormant,
            Some(&self.sweep_visited),
            None,
            self.state.starred_idle_before_unseen,
            self.state.prefer_starred_when_nothing_unread,
        );
        match target {
            Some(target) => {
                // The chain's aimed landing is the session activation — a
                // deliverable's is its boss chat, absent until the chat
                // exists, in which case the arriving activation ends the
                // chain like any other.
                self.sweep_target = target.session_id(&self.boss_ui.states);
                self.go_to_unread_target(target, window, cx);
            }
            None => {
                self.sweep_target = None;
                self.new_session_action(&NewSession, window, cx);
            }
        }
    }

    /// The unread-stamp chords' confirmation toast — ⌘⌥U changes only a
    /// sidebar dot and ⌘⇧D navigates away, so both report what they did.
    /// Menu paths call `mark_session_unread` directly and stay silent.
    fn show_unread_toast(&mut self, stamped: usize) {
        match stamped {
            0 => {}
            1 => self.show_success_toast(tr!("session.marked_unread")),
            count => self.show_success_toast(tr!("session.marked_unread_many", count = count)),
        }
    }

    /// ⌘⌥U: the sidebar's "Mark as Unread" on the viewed task — the same
    /// rejoin-the-unseen-set stamp as ⌘⇧D, without leaving the session.
    pub(super) fn mark_session_unread_action(
        &mut self,
        _: &MarkSessionUnread,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.sidebar_multi_selection_targets();
        if !targets.is_empty() {
            let mut stamped = 0;
            for session_id in targets {
                stamped += self.mark_session_unread(session_id, cx) as usize;
            }
            self.show_unread_toast(stamped);
            return;
        }
        // A deliverable-only selection has no markable member — the chord
        // must not reach the viewed task while the batch shows.
        if self.sidebar_multi_selection.is_empty()
            && let Some(session_id) = self.composer_session_id()
        {
            let stamped = self.mark_session_unread(session_id, cx) as usize;
            self.show_unread_toast(stamped);
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn configure_navigation_swipes(
        enabled: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<crate::platform::NavigationMonitor> {
        let executor = cx.foreground_executor().clone();
        let app = cx.to_async();
        let view = cx.weak_entity();
        let handle = window.window_handle();
        crate::platform::configure_navigation_swipes(window, enabled, move |direction| {
            // Leave AppKit event dispatch before updating the GPUI window.
            let mut app = app.clone();
            let view = view.clone();
            executor
                .spawn(async move {
                    let _ = handle.update(&mut app, |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if this.navigation_monitor.is_some() {
                                this.navigate_direction(direction, window, cx);
                            }
                        });
                    });
                })
                .detach();
        })
    }

    pub(super) fn navigation_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let MouseButton::Navigate(direction) = event.button {
            cx.stop_propagation();
            self.navigate_direction(direction, window, cx);
        }
    }

    fn navigate_direction(
        &mut self,
        direction: NavigationDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match direction {
            NavigationDirection::Back => self.navigate_back_action(&NavigateBack, window, cx),
            NavigationDirection::Forward => {
                self.navigate_forward_action(&NavigateForward, window, cx)
            }
        }
    }

    pub(super) fn focus_composer_action(
        &mut self,
        _: &FocusComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_page = None;
        self.release_html_wireframe_keyboard(cx);
        // With a side chat open, ⌘L hands focus between its composer and the
        // main one. Elsewhere it keeps its original main-composer behavior.
        let focus_handle = self
            .visible_side_chat_id()
            .and_then(|session_id| self.side_chat_composers.get(&session_id))
            .map(|side_chat| {
                let side_focus = side_chat.composer.read(cx).focus();
                if side_focus.is_focused(window) {
                    self.composer.read(cx).focus()
                } else {
                    side_focus
                }
            })
            .unwrap_or_else(|| self.composer.read(cx).focus());
        window.focus(&focus_handle, cx);
        cx.notify();
    }

    /// Type-to-focus: a printable keystroke no binding or focused element
    /// claimed routes to the composer — typing with a session on screen
    /// means "write a prompt". The character is spliced in manually rather
    /// than left for the platform's `insertText`: the platform input handler
    /// was bound to whatever element held focus when the frame was painted,
    /// so after a mid-dispatch focus move it would land in a stale field (or
    /// nowhere). Stopping propagation keeps that delivery from arriving at
    /// all.
    pub(super) fn type_to_focus_composer(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The composer only exists once a project is on screen; settings
        // replaces the workspace root wholesale, a selected terminal owns the
        // main area's keystrokes, and the Projects page's filter owns theirs.
        if self.guided_qa_mounted()
            || self.selected_project().is_none()
            || self.git_commit_overview_visible()
            || self.settings_page.is_some()
            || self.selected_terminal.is_some()
            || self.projects_page.is_some()
            || self.boss_ui.page.is_some()
            // Keystrokes belong to the terminal on legacy Antigravity tasks.
            || self
                .selected_session()
                .is_some_and(|session| session.uses_antigravity_terminal())
        {
            return;
        }
        // An overlay owns the keyboard while it is up — including one whose
        // focus has not landed yet, which the context check cannot see.
        if self.keyboard_owning_overlay_open() {
            return;
        }
        // ⌥Space is press-to-talk's chord: while the mode claims it — an
        // eligible composer in front, or a hold already live — it is a
        // recording boundary, never a nonbreaking space.
        if self.press_to_talk_key_down(event, window, cx) {
            return;
        }
        // The scratchpad claims ⌥M in either posture: the pause key while
        // the panel owns the chat column — the same toggle the Mute pill
        // fires — and the VP button's opening act while the pad is closed
        // or hidden. The chord sits ahead of the text filter because it is
        // not typing: a layout that resolves ⌥M to no key_char must not
        // lose the key. A live transcript caret consumed the keystroke a
        // level deeper; here, the scratchpad's own composer is the one
        // typing-owned surface that yields, since the field is the resting
        // focus while dictating. Key repeat is kept out so holding the
        // chord can't strobe the tap.
        if !event.is_held
            && event.keystroke.modifiers == Modifiers::alt()
            && event.keystroke.key == "m"
            && self.voice_scratchpad_alt_m_claims()
        {
            let foreign_field = !self.composer.read(cx).focus().is_focused(window)
                && window.context_stack().iter().any(|context| {
                    TYPING_OWNED_CONTEXTS
                        .iter()
                        .any(|owned| context.contains(owned))
                });
            if !foreign_field {
                self.voice_scratchpad_alt_m(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if window.context_stack().iter().any(|context| {
            TYPING_OWNED_CONTEXTS
                .iter()
                .any(|owned| context.contains(owned))
        }) {
            return;
        }
        // A standing scratchpad selection or caret owns the edit keys
        // wherever focus actually landed — a pill or the panel chrome
        // holding focus must not divert typing into the draft, and a
        // dead caret swallows rather than leak.
        if self.voice_scratchpad_claims_edit_keys() {
            self.voice_scratchpad_edit_key(event, window, cx);
            return;
        }
        let Some(text) = type_to_focus_text(&event.keystroke) else {
            return;
        };
        let composer = self.typing_target_composer();
        let focus = composer.read(cx).focus();
        window.focus(&focus, cx);
        let text = text.to_owned();
        composer.update(cx, |composer, cx| composer.insert_text(&text, cx));
        cx.stop_propagation();
    }

    /// An overlay that owns the keyboard while it is up — including one
    /// whose focus has not landed yet, which a context-stack check cannot
    /// see. Type-to-focus, Enter-routing, and press-to-talk eligibility
    /// all read the same set.
    pub(super) fn keyboard_owning_overlay_open(&self) -> bool {
        self.command_palette.is_open()
            || self.task_switcher.is_open()
            || self.project_switcher.is_open()
            || self.keyboard_options_is_open()
            || self.commit_dialog.is_some()
            || self.archive_dialog.is_some()
            || self.full_access_dialog.is_some()
            || self.incognito_dialog.is_some()
            || self.provider_switch_dialog.is_some()
            || self.weekly.dialog.is_some()
            || self.shortcuts_dialog.is_some()
            || self.goal_dialog.is_some()
            || self.image_preview.is_some()
            || self.menus.borrow().values().any(|menu| menu.is_open())
    }

    /// The last-focused visible composer receives global composer shortcuts.
    fn typing_target_composer(&self) -> Entity<ComposerInput> {
        if let model_picker::ModelPickerTarget::SideChat(session_id) =
            self.last_focused_composer_target()
            && let Some(chat) = self.side_chat_composers.get(&session_id)
        {
            return chat.composer.clone();
        }
        self.composer.clone()
    }

    /// ⌘V outside every field: focus the last-used composer and run its own
    /// `Paste` action, so a media clipboard stages attachments and a large
    /// paste collapses exactly as if the field had held focus. A focused
    /// text surface claims the chord through its `TextInput`-context binding
    /// (the browser through `Browser`) before this listener ever sees the
    /// keystroke; what arrives here is a paste the menu would otherwise
    /// drop.
    pub(super) fn paste_into_composer(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "v" || event.keystroke.modifiers != Modifiers::secondary_key(cx) {
            return;
        }
        // The same reach as Enter outside the composer: a page that unmounts
        // the field or an overlay that owns the keyboard keeps its ⌘V.
        if !self.composer_mounted()
            || self.settings_page.is_some()
            || self.big_picture.is_open()
            || self.message_edit.is_some()
            || self.command_palette.is_open()
            || self.task_switcher.is_open()
            || self.project_switcher.is_open()
            || self.keyboard_options_is_open()
            || self.commit_dialog.is_some()
            || self.archive_dialog.is_some()
            || self.full_access_dialog.is_some()
            || self.incognito_dialog.is_some()
            || self.provider_switch_dialog.is_some()
            || self.weekly.dialog.is_some()
            || self.shortcuts_dialog.is_some()
            || self.goal_dialog.is_some()
            || self.image_preview.is_some()
            || self.menus.borrow().values().any(|menu| menu.is_open())
        {
            return;
        }
        if window.context_stack().iter().any(|context| {
            TYPING_OWNED_CONTEXTS
                .iter()
                .any(|owned| context.contains(owned))
        }) {
            return;
        }
        // A standing scratchpad selection or live caret owns edit keys
        // wherever focus sits — ⌘V must not write into the draft mid-edit.
        if self.voice_scratchpad_claims_edit_keys() {
            return;
        }
        let focus = self.typing_target_composer().read(cx).focus();
        window.focus(&focus, cx);
        focus.dispatch_action(&crate::input::Paste, window, cx);
        cx.stop_propagation();
    }

    /// Enter outside the composer. The field's own binding claims it while
    /// the composer is focused, and a focused control that activates on Enter
    /// — a transcript button, a rail item — stops it earlier in the bubble.
    /// What arrives here is a keystroke nobody wanted. A drafted composer
    /// sends it: Enter submits and ⌘⏎ steers, each exactly as the focused
    /// field's own chord would. An empty composer keeps Enter's older role —
    /// firing the stopped-turn Continue affordance exactly like the play
    /// button.
    pub(super) fn enter_outside_composer(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "enter" {
            return;
        }
        let steer = event.keystroke.modifiers == Modifiers::secondary_key(cx);
        if !steer && event.keystroke.modifiers != Modifiers::none() {
            return;
        }
        // The same reach as type-to-focus: a surface that owns its keys — or
        // an overlay whose focus has not landed yet — is not the composer's
        // to take over. Big Picture and an open message edit own Enter for
        // their own layers, and the pages that unmount the composer must not
        // send a draft the user can't see.
        if self.guided_qa_mounted()
            || self.selected_project().is_none()
            || self.git_commit_overview_visible()
            || self.settings_page.is_some()
            || self.selected_terminal.is_some()
            || self.projects_page.is_some()
            || self.big_picture.is_open()
            || self.message_edit.is_some()
            || self.notifications.open
            || self.automations_page
            || self.boss_ui.page.is_some()
            || self.selected_friend_watch().is_some()
            || self
                .selected_session()
                .is_some_and(|session| session.uses_antigravity_terminal())
        {
            return;
        }
        if self.keyboard_owning_overlay_open() {
            return;
        }
        if window.context_stack().iter().any(|context| {
            TYPING_OWNED_CONTEXTS
                .iter()
                .any(|owned| context.contains(owned))
        }) {
            return;
        }
        // A sendable scratchpad transcript takes Enter; otherwise let the
        // typed composer draft follow its normal send path.
        if self.voice_scratchpad_sendable() {
            self.submit_voice_scratchpad(cx);
            return;
        }
        // A lane that would take the keystroke by the typing rule takes
        // Enter too: its draft submits (⌘⏎ steers), an empty field fires
        // the stopped-turn Continue affordance — never the session
        // column's draft on its behalf.
        if let Some(session_id) = self.visible_side_chat_id()
            && let Some(chat) = self.side_chat_composers.get(&session_id)
        {
            let has_draft = !chat.composer.read(cx).content(cx).trim().is_empty()
                || self.side_chat_has_staged_content(session_id);
            if has_draft || self.last_sent_composer == Some(session_id) {
                if has_draft {
                    let prompt = chat.composer.read(cx).content(cx).trim().to_owned();
                    if !prompt.is_empty() {
                        chat.composer.update(cx, |composer, cx| composer.clear(cx));
                    }
                    self.send_side_chat_prompt(session_id, prompt, steer, cx);
                } else {
                    self.continue_interrupted_session_to(session_id, cx);
                }
                cx.stop_propagation();
                return;
            }
        }
        let session = self.composer_session();
        let preparing = session.is_some_and(|session| {
            self.submission_preparations.contains(&session.id)
                || self.response_fork_preparations.contains_key(&session.id)
        });
        let has_draft = !self.composer.read(cx).content(cx).trim().is_empty()
            || !self.composer_attachments.is_empty()
            || !self.composer_inline_atoms.is_empty()
            || self.has_annotations();
        let submit_action = if self.live_deliverable_page().is_some() {
            composer::ComposerSubmitAction::Send
        } else {
            self.composer_submit_action_for(session, preparing, has_draft)
        };
        match submit_action {
            composer::ComposerSubmitAction::Send if self.selected_session().is_some() => {
                // The focused field clears itself before the owner sees its
                // event; here the owner is acting on the field's behalf, so
                // the clear is its job too — including before a fork deferral
                // reads the field's emptiness.
                let prompt = self.composer.read(cx).content(cx).trim().to_owned();
                if !prompt.is_empty() {
                    self.composer.update(cx, |composer, cx| composer.clear(cx));
                }
                if let Some(session_id) = self.selected_session().and_then(|session| {
                    self.response_fork_preparations
                        .contains_key(&session.id)
                        .then_some(session.id)
                }) {
                    self.defer_restore_composer_after_fork(session_id, prompt, cx);
                } else if let Some(submission) = self.submission_with_attachments(&prompt, cx) {
                    if steer {
                        self.steer_composer_submission(submission, cx);
                    } else {
                        self.submit_composer_submission(submission, cx);
                    }
                }
                cx.stop_propagation();
            }
            composer::ComposerSubmitAction::Continue if !steer => {
                self.continue_interrupted_session(cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// The directory the session's agent runs in — its worktree once one is
    /// materialized, the project checkout until then.
    pub(super) fn copy_session_working_directory(&self, session_id: Uuid, cx: &mut App) {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        let Some(path) = self.workspace_path_for_session(session) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(
            path.to_string_lossy().into_owned(),
        ));
    }

    /// Every batch member's agent directory, one path per line — the same
    /// payload [`Self::copy_session_working_directory`] writes for one task.
    pub(super) fn copy_sessions_working_directory(&self, session_ids: &[Uuid], cx: &mut App) {
        let paths = session_ids
            .iter()
            .filter_map(|session_id| {
                self.state
                    .sessions
                    .iter()
                    .find(|session| session.id == *session_id)
            })
            .filter_map(|session| self.workspace_path_for_session(session))
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("\n");
        if !paths.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(paths));
        }
    }

    pub(super) fn copy_working_directory_action(
        &mut self,
        _: &CopyWorkingDirectory,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.sidebar_multi_selection_targets();
        if !targets.is_empty() {
            self.copy_sessions_working_directory(&targets, cx);
            return;
        }
        // A deliverable-only selection has no copyable member — the chord
        // must not reach the viewed task while the batch shows.
        if self.sidebar_multi_selection.is_empty()
            && let Some(session_id) = self.composer_session_id()
        {
            self.copy_session_working_directory(session_id, cx);
        }
    }

    pub(super) fn cancel_turn_action(
        &mut self,
        action: &CancelTurn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The dialog's focus lands after its deferred overlay is painted.
        // Bare Escape must dismiss it even while focus is still elsewhere.
        if !action.immediate && self.provider_switch_dialog.is_some() {
            self.close_provider_switch_dialog(window, cx);
            return;
        }
        // The modal can appear over any page. Escape dismisses even before
        // its deferred focus lands; an explicit stop still targets its task.
        if self.big_picture.rush_session_id().is_some() {
            if action.immediate {
                self.cancel_turn(cx);
            } else {
                self.close_big_picture(window, cx);
            }
            return;
        }
        // The switcher focus lands after its deferred overlay is painted.
        // Route the root Escape action here too so an immediate press always
        // cancels the provisional selection instead of reaching the session
        // — or, over Big Picture, the armed card's turn.
        if self.task_switcher.is_open() {
            self.cancel_task_switcher(window, cx);
            return;
        }
        if self.project_switcher.is_open() {
            self.cancel_project_switcher(window, cx);
            return;
        }
        // The search-less pickers' card focus sits under the root Workspace
        // context, and the search pickers' focus lands on a two-frame defer
        // — either way an Escape arrives here as CancelTurn. Dismiss the
        // modal rather than arming the stop confirmation or filing the
        // draft underneath it.
        if self.keyboard_options_is_open() {
            self.dismiss_keyboard_options(true, window, cx);
            return;
        }
        // The pickers' search focus lands on the same two-frame defer —
        // an Escape in that gap, or while anything else holds focus,
        // resolves to this root binding. Route it through the picker's
        // dismiss rather than the draft/stop paths below the scrim.
        if self.command_palette.is_open() {
            self.dismiss_command_palette(window, cx);
            return;
        }
        if self.file_finder.is_open() {
            self.close_file_finder(window, cx);
            return;
        }
        if self.boss_ui.page.is_some() || self.boss_ui.deliverable_page.is_some() {
            self.navigate_back_action(&NavigateBack, window, cx);
            return;
        }
        // Bare Escape never reaches here — the overlay's Dismiss binding is
        // deeper in the context stack — but ⌥Escape does, and it must stop
        // the armed card's turn, never the session idling underneath.
        if self.big_picture.is_open() {
            self.cancel_turn(cx);
            return;
        }
        if self.settings_page.take().is_some() {
            let focus_handle = self.composer_focus(cx);
            window.focus(&focus_handle, cx);
            cx.notify();
            return;
        }
        if self.message_edit.is_some() {
            self.cancel_message_edit(window, cx);
            return;
        }
        // A live press-to-talk hold peels off first — Escape cancels the
        // capture without sending or deleting prior content, ahead of
        // every deeper Escape meaning.
        if !action.immediate && self.press_to_talk_escape(cx) {
            return;
        }
        // The scratchpad owns bare Escape while it's the chat column's
        // content: an annotation box exits first, otherwise Esc cancels the
        // session — with its own confirm rule — rather than arming the
        // turn-stop path below.
        if !action.immediate && self.voice_scratchpad_visible() {
            self.voice_scratchpad_escape(window, cx);
            return;
        }
        // A pinned daemon request eats the first bare Escape — answering it
        // with the deny option is a real response, not a hide, so the
        // parked CLI call settles instead of hanging on a card the user
        // can no longer see.
        let daemon_deny = self.state.selected_session.and_then(|session_id| {
            self.runtimes
                .get(&session_id)
                .and_then(|runtime| runtime.pending_daemon_request.as_ref())
                .and_then(|pending| {
                    pending
                        .options
                        .iter()
                        .find(|option| !option.allow)
                        .map(|option| (session_id, pending.request_id.clone(), option.id.clone()))
                })
        });
        if !action.immediate
            && let Some((session_id, request_id, option_id)) = daemon_deny
        {
            self.respond_daemon_request(session_id, request_id, option_id, cx);
            return;
        }
        // Bare Escape drops the sidebar's multi-selection before it arms the
        // stop confirmation; ⌥Escape remains a deliberate one-press stop.
        if !action.immediate && !self.sidebar_multi_selection.is_empty() {
            self.clear_sidebar_multi_selection(cx);
            return;
        }
        if !action.immediate && self.composer_mounted() {
            let reply_key = self
                .boss_chat_key()
                .filter(|key| self.boss_ui.reply_drafts.contains_key(key));
            if self.composer_is_empty(cx) {
                if let Some(key) = reply_key {
                    self.boss_ui.reply_drafts.remove(&key);
                    cx.notify();
                    return;
                }
            } else if (reply_key.is_some()
                || self
                    .selected_session()
                    .is_some_and(|session| !session.has_started()))
                && self
                    .composer_draft_key()
                    .is_some_and(|key| !self.draft_key_incognito(key))
            {
                self.create_saved_draft(window, cx);
                return;
            }
        }
        // ⌥Escape is a deliberate chord, so it stops on a single press
        // instead of arming the second-press confirmation bare Escape needs.
        if action.immediate {
            self.cancel_turn(cx);
            return;
        }
        let Some(target) = self.selected_escape_stop_target() else {
            self.cancel_turn(cx);
            return;
        };
        match self.escape_stop_confirmation.press(target, Instant::now()) {
            EscapeStopPress::Stop => self.cancel_turn(cx),
            EscapeStopPress::Arm(arm) => {
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(ESCAPE_STOP_CONFIRMATION_TIMEOUT)
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.escape_stop_confirmation.expire(arm) {
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    fn selected_escape_stop_target(&self) -> Option<EscapeStopTarget> {
        let session = self.selected_session()?;
        // A session still preparing has no runtime to interrupt, but the
        // wait itself is stoppable — Escape arms the same confirmation.
        (self.submission_preparations.contains(&session.id)
            || self.runtime_submission_checks.contains_key(&session.id)
            || session.status.is_busy())
        .then(|| EscapeStopTarget::for_session(session))
    }

    pub(super) fn reset_visible_state(&mut self) {
        self.activities_expanded.clear();
        self.expanded_activity_items.clear();
        self.expanded_turns.clear();
        self.expanded_changed_files.clear();
        self.expanded_landed_notices.clear();
        self.landed_notice_show_all.clear();
        self.transfer_notice_show_all.clear();
        self.changed_files_diff_hover = None;
        self.changed_files_diffs.clear();
        self.changed_files_diff_generation = self.changed_files_diff_generation.wrapping_add(1);
        self.transcript_control_focuses.borrow_mut().clear();
        self.user_message_viewports.borrow_mut().clear();
        self.expanded_user_messages.clear();
        self.expanded_pasted_text.borrow_mut().clear();
        self.user_message_expand_focuses.borrow_mut().clear();
        self.hovered_response_row = None;
        // Selection belongs to the session being left.
        self.transcript_selection.selection.borrow_mut().clear();
        self.transcript_selection.registry.borrow_mut().clear();
        *self.transcript_selection.hovered_commit.borrow_mut() = None;
        self.transcript_selection
            .resolved_commits
            .borrow_mut()
            .clear();
        self.transcript_commit_hover = None;
        self.transcript_commit_details.clear();
        self.transcript_commit_press = None;
        // Annotations are session-scoped too, but survive a round trip: park
        // the departing set under its session id, then load the arriving
        // session's parked set (usually none). `annotation_session` tracks who
        // owns the live set because the transcript already targets the new
        // session by the time this runs.
        {
            let session_id = self.transcript_session_id();
            let mut annotations = self.transcript_selection.annotations.borrow_mut();
            if let Some(owner) = self.annotation_session.take() {
                self.transcript_annotations
                    .insert(owner, std::mem::take(&mut annotations.items));
            }
            annotations.hovered = None;
            annotations.hovered_ref = None;
            annotations.editing = None;
            self.annotation_session = session_id;
            if let Some(id) = self.annotation_session {
                annotations.items = self.transcript_annotations.remove(&id).unwrap_or_default();
            }
        }
        self.annotation_editor = None;
        self.pasted_text_editor = None;
        self.annotation_hover = None;
        self.annotation_ref_hover = None;
        self.annotation_press = None;
        self.transcript_annotations
            .retain(|id, _| self.state.sessions.iter().any(|session| session.id == *id));
        self.sent_annotations
            .retain(|id, _| self.state.sessions.iter().any(|session| session.id == *id));
        self.queued_annotations.retain(|id, _| {
            self.state.sessions.iter().any(|session| {
                session
                    .queued_messages
                    .iter()
                    .any(|message| message.id == *id)
            })
        });
        self.reset_transcript_search_for_session();
        let (streaming_messages, live_reasoning) = self.transcript_session().map_or_else(
            || (Vec::new(), Vec::new()),
            |session| {
                let messages = session
                    .messages
                    .iter()
                    .filter(|message| message.role == MessageRole::Assistant && message.streaming)
                    .map(|message| message.id)
                    .collect();
                let reasoning = session
                    .transcript_blocks
                    .iter()
                    .flat_map(|block| &block.activities)
                    .filter(|activity| activity.reasoning.is_some() && !activity.complete)
                    .map(|activity| activity.id)
                    .collect();
                (messages, reasoning)
            },
        );
        // Parsed messages are keyed by message id, which is unique across
        // sessions, so they stay cached — switching back to a recent session
        // then costs no re-parse. Only unvisited background transcripts obey
        // the source-byte budget; viewed transcripts stay ready for a return.
        let mut message_markdown = self.message_markdown.borrow_mut();
        let cached_bytes: usize = message_markdown
            .values()
            .map(md::render::MarkdownView::source_len)
            .sum();
        if cached_bytes > MAX_CACHED_MESSAGE_SOURCE_BYTES {
            let retained_messages: HashSet<_> = self
                .state
                .sessions
                .iter()
                .filter(|session| self.viewed_transcripts.contains(&session.id))
                .flat_map(|session| session.messages.iter().map(|message| message.id))
                .collect();
            message_markdown.retain(|id, _| retained_messages.contains(id));
        }
        for id in streaming_messages {
            message_markdown
                .entry(id)
                .or_insert_with(MarkdownView::new)
                .seed_streaming_baseline();
        }
        drop(message_markdown);
        // Block parses are keyed by position within the session, so they would
        // be read as another session's blocks.
        let mut activity_markdown = self.activity_markdown.borrow_mut();
        activity_markdown.clear();
        for id in live_reasoning {
            activity_markdown.insert(id, MarkdownView::seeded());
        }
        drop(activity_markdown);
        self.reasoning_window_starts.borrow_mut().clear();
        self.activity_scroll_viewports.borrow_mut().clear();
        self.menus.borrow_mut().clear();
        self.message_edit = None;
        self.hide_toast();
        self.navigation_rail_reset_generation
            .set(self.navigation_rail_reset_generation.get().wrapping_add(1));
        self.transcript_anchor.set(None);
        self.transcript_anchor_end_space.set(Pixels::ZERO);
        self.transcript_anchor_following.set(false);
    }

    pub(super) fn remember_transcript_visit(&mut self, session_id: Uuid) {
        self.viewed_transcripts.retain(|id| *id != session_id);
        self.viewed_transcripts.push_front(session_id);
        self.viewed_transcripts
            .truncate(self.state.recent_transcript_limit);
    }

    /// Release transcripts outside the retained visits and observable surfaces.
    /// Scroll positions survive eviction so a reload can restore the reader's place.
    /// The store's dirty set keeps unsaved work; the pin set
    /// covers everything that can be observed or mutated while off screen —
    /// a released session rehydrates through `ensure_session_loaded` like a
    /// cold open. The released ids also drop their `message_markdown` views,
    /// the one transcript cache that deliberately survives session switches.
    pub(super) fn trim_resident_transcripts(&mut self) {
        self.viewed_transcripts
            .truncate(self.state.recent_transcript_limit);
        let mut pinned: HashSet<Uuid> = self
            .runtimes
            .iter()
            .filter(|(_, runtime)| runtime.detail_visible != Some(false))
            .map(|(id, _)| *id)
            .collect();
        pinned.extend(self.viewed_transcripts.iter().copied());
        // Incognito transcripts have no persisted copy to reload after eviction.
        // A busy task with local follow-ups needs its active turn and queue
        // through settlement. The hidden-task snapshot defers to the local queue.
        pinned.extend(
            self.state
                .sessions
                .iter()
                .filter(|session| {
                    session.incognito
                        || (session.is_busy()
                            && session
                                .queued_messages
                                .iter()
                                .any(|queued| !queued.is_agent_owned()))
                })
                .map(|session| session.id),
        );
        if let Some(id) = self.state.selected_session {
            pinned.insert(id);
        }
        if let Some(pending) = &self.pending_session_activation {
            pinned.insert(pending.session_id);
        }
        pinned.extend(self.visible_side_chat_id());
        if self.big_picture_open() {
            pinned.extend(self.big_picture.slot_session_ids());
        }
        pinned.extend(self.summon_card_employees());
        pinned.extend(self.session_hydrations.iter().copied());
        pinned.extend(self.submission_preparations.iter().copied());
        pinned.extend(self.runtime_submission_checks.keys().copied());
        pinned.extend(self.pending_runtime_resumes.keys().copied());
        pinned.extend(self.pending_desktop_queue_writes.keys().copied());
        pinned.extend(self.pending_queue_drains.iter().copied());
        pinned.extend(self.cancel_drains.keys().copied());
        pinned.extend(self.response_fork_preparations.keys().copied());
        pinned.extend(self.provider_switch_in_flight.iter().copied());
        pinned.extend(self.control_runtime_starts.iter().copied());
        pinned.extend(self.worktree_move_pending.iter().copied());
        // Pending lands mutate their original transcript row even off screen.
        pinned.extend(
            self.landing_operations
                .values()
                .filter_map(|entry| entry.operation.transcript_session),
        );
        pinned.extend(
            self.git_panel_operation
                .as_ref()
                .and_then(|operation| operation.transcript_session),
        );
        let released = self.state.trim_idle_transcripts(&pinned, 0);
        if released.is_empty() {
            return;
        }
        let mut message_markdown = self.message_markdown.borrow_mut();
        for transcript in &released {
            self.transcript_views.remove(&transcript.session_id);
            for id in &transcript.message_ids {
                message_markdown.remove(id);
            }
        }
    }

    pub(super) fn reset_session_runtime(&mut self, session_id: Uuid) {
        if let Some(runtime) = self.runtimes.remove(&session_id) {
            runtime.driver.cancel();
            runtime.driver.close();
            self.mark_background_work_lost(session_id);
        }
        self.project_switch_reset_pending.remove(&session_id);
    }

    pub(super) fn evict_session_runtime(&mut self, session_id: Uuid) {
        if let Some(runtime) = self.runtimes.remove(&session_id) {
            // Busy tasks were cancelled by the caller. Closing this handle
            // now makes the daemon release the provider process.
            runtime.driver.close();
            self.mark_background_work_lost(session_id);
            self.cancel_drains.remove(&session_id);
            return;
        }

        // An idle daemon runtime may outlive this app's attachment. Close it
        // by session id on a worker so a Dormant/Archive action never waits
        // for daemon IPC on the UI thread.
        let Some(daemon) = self.daemons.daemon_for_session(session_id) else {
            return;
        };
        let client = daemon.client();
        if let Err(error) = std::thread::Builder::new()
            .name(format!("waku-evict-session-{session_id}"))
            .spawn(move || {
                match client.request(session_id, Uuid::nil(), waku_client::Command::CloseSession) {
                    Ok(waku_client::ResponsePayload::Ack) => {}
                    Ok(response) => eprintln!(
                        "could not evict provider runtime for task {session_id}: unexpected response {response:?}"
                    ),
                    Err(error) => {
                        eprintln!("could not evict provider runtime for task {session_id}: {error}");
                    }
                }
            })
        {
            eprintln!(
                "could not schedule provider runtime eviction for task {session_id}: {error}"
            );
        }
    }

    fn remember_selected_model_traits(&mut self) {
        let Some((provider, model, reasoning_effort, service_tier, context_window)) = self
            .model_picker_session()
            .filter(|session| updates_new_task_defaults(session))
            .and_then(|session| {
                Some((
                    session.provider,
                    self.model_for_session(session)?.to_owned(),
                    session.reasoning_effort.clone(),
                    session.service_tier.clone(),
                    session.context_window.clone(),
                ))
            })
        else {
            return;
        };
        self.state.remember_model_traits(
            provider,
            &model,
            reasoning_effort,
            service_tier,
            context_window,
        );
    }

    /// The session's effective model+effort+fast selection, in picker-row
    /// terms: the catalog model id (a suffix-encoded packed alias resolves to
    /// its base), the effort a turn would run at, and whether the fast tier
    /// is on. `None` when no model can be named at all.
    pub(super) fn session_model_combo(
        &self,
        session: &AgentSession,
    ) -> Option<(String, Option<String>, bool)> {
        let model_id = self.catalog_model_id_for_session(session)?.to_owned();
        let metadata = self.model_metadata_for_session(session);
        // Mirror the traits chip's suffix decode: a packed alias carries the
        // choice in the model id, so the suffix fills what the session fields
        // leave unset.
        let (suffix_effort, suffix_tier) = self
            .model_for_session(session)
            .and_then(|requested| {
                self.provider_probe_on(self.daemons.session_owner(session.id), session.provider)
                    .and_then(|probe| {
                        crate::model_catalog::packed_catalog_model(
                            &probe.models,
                            requested,
                            session.provider,
                        )
                    })
            })
            .map(|matched| {
                (
                    crate::model_catalog::packed_suffix_reasoning_effort(
                        &matched.suffix,
                        &matched.model.reasoning_efforts,
                    ),
                    crate::model_catalog::packed_suffix_service_tier(
                        &matched.suffix,
                        &matched.model.service_tiers,
                    ),
                )
            })
            .unwrap_or_default();
        let effort = session
            .reasoning_effort
            .as_deref()
            .filter(|selected| {
                metadata.is_some_and(|model| {
                    model
                        .reasoning_efforts
                        .iter()
                        .any(|option| option.id == *selected)
                })
            })
            .or(suffix_effort.as_deref())
            .map(str::to_owned)
            .or_else(|| {
                if super::model_picker::supports_reasoning_default_reset(session.provider) {
                    None
                } else {
                    metadata.and_then(|model| {
                        model.default_reasoning_effort.clone().or_else(|| {
                            model
                                .reasoning_efforts
                                .first()
                                .map(|option| option.id.clone())
                        })
                    })
                }
            });
        let tier = session
            .service_tier
            .as_deref()
            .filter(|selected| {
                *selected == "default"
                    || metadata.is_some_and(|model| {
                        model
                            .service_tiers
                            .iter()
                            .any(|option| option.id == *selected)
                    })
            })
            .or(suffix_tier.as_deref())
            .or_else(|| metadata.and_then(|model| model.default_service_tier.as_deref()))
            .unwrap_or("default");
        Some((model_id, effort, tier == "fast"))
    }

    /// Applies a picker row: the model plus the exact effort and fast-tier
    /// choice the row names, rather than the model's remembered traits.
    pub(super) fn choose_model(
        &mut self,
        provider: ProviderKind,
        model: String,
        effort: Option<String>,
        fast: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model_picker_target == model_picker::ModelPickerTarget::AutomationEditor {
            // The editor stores a bare provider/model pair — effort and tier
            // rows don't exist at its granularity.
            if let Some(editor) = self.automations_editor.as_mut() {
                editor.provider = provider;
                editor
                    .model
                    .update(cx, |input, cx| input.set_content(model, cx));
                cx.notify();
            }
            return;
        }
        let service_tier = fast.then(|| "fast".to_owned());
        // A switch in flight owns the session's provider row until the
        // compaction lands; a second pick must not race its mutation.
        if self
            .model_picker_session()
            .is_some_and(|session| self.provider_switch_in_flight.contains(&session.id))
        {
            return;
        }
        // A different provider on a started session is a provider switch, not
        // a model change: the pick waits on the compaction warning dialog,
        // which applies the whole row if confirmed.
        if matches!(
            self.model_picker_target,
            model_picker::ModelPickerTarget::Composer
                | model_picker::ModelPickerTarget::SideChat(_)
        ) && let Some(session) = self.model_picker_session()
            && session.provider != provider
            && session.provider_locked()
            && session.detail_loaded
            && !self.provider_switch_in_flight.contains(&session.id)
        {
            let session_id = session.id;
            let pick = provider_switch::ProviderSwitchPick {
                provider,
                model: Some(model),
                effort,
                fast,
            };
            self.open_provider_switch_dialog(session_id, pick, window, cx);
            return;
        }
        // Picking a concrete model exits an Auto draft even when provider and
        // model happen to match the draft's last-used carryover.
        let Some((session_id, provider_changed, was_routed, previous_model, session_locked)) = self
            .model_picker_session()
            .filter(|session| {
                session.can_choose_model(provider)
                    && (session.auto_route
                        || session.provider != provider
                        || session.model.as_deref() != Some(model.as_str())
                        || session.reasoning_effort != effort
                        || session.service_tier != service_tier)
            })
            .map(|session| {
                (
                    session.id,
                    session.provider != provider,
                    session.route_decision.is_some(),
                    session.model.clone(),
                    session.provider_locked(),
                )
            })
        else {
            return;
        };

        self.remember_selected_model_traits();
        // Effort and tier come from the row; the context window stays a
        // per-model memory like before.
        let (_, _, context_window) = self.state.model_traits_for(provider, &model);
        if let Some(session) = self.model_picker_session_mut() {
            session.provider = provider;
            session.model = Some(model.clone());
            session.auto_route = false;
            session.route_decision = None;
            if provider_changed {
                session.agent_preset = None;
            }
            session.reasoning_effort.clone_from(&effort);
            session.service_tier.clone_from(&service_tier);
            session.context_window.clone_from(&context_window);
            if provider_changed {
                session.pending_model_switch = None;
            } else if session_locked
                && let Some(previous_model) = previous_model
                && previous_model != model
            {
                let from = session
                    .pending_model_switch
                    .as_ref()
                    .map(|pending| pending.from.clone())
                    .unwrap_or(previous_model);
                session.pending_model_switch = (from != model).then(|| PendingModelSwitch {
                    from,
                    to: model.clone(),
                });
            }
            if updates_new_task_defaults(session) {
                self.state.last_provider = provider;
                self.state.last_auto_route = false;
                self.state.last_model = Some(model.clone());
                self.state.last_reasoning_effort.clone_from(&effort);
                self.state.last_service_tier = service_tier;
                self.state.last_context_window = context_window;
            }
            self.record_model_configuration(session_id, false);
            // A different provider is a different binary and protocol; only a
            // model change within one provider can be applied in session.
            if provider_changed {
                self.reset_session_runtime(session_id);
                // A different provider is also a different command registry.
                self.refresh_composer_sources(cx);
            } else {
                self.apply_session_options(session_id, cx);
            }
            // The picked combo becomes the model's remembered traits, so a
            // later plain pick of the same model lands back on it.
            self.remember_selected_model_traits();
            if was_routed {
                self.record_route_override(session_id, provider, Some(model), cx);
            }
            self.save();
            cx.notify();
            self.record_action(
                Some(session_id),
                action_predictions::JournalAction::ModelSwitch,
            );
        }
    }

    /// Pick the Auto row: the draft's provider/model stay as the last-used
    /// hint, and the first submission's route call resolves what actually
    /// runs. Only drafts reach here — a started session's picker does not
    /// offer the row.
    pub(super) fn choose_auto_route(&mut self, cx: &mut Context<Self>) {
        if self.model_picker_target == model_picker::ModelPickerTarget::AutomationEditor
            || !self.auto_route_available()
            || self.jev_credential_missing()
        {
            return;
        }
        let Some(session) = self.model_picker_session_mut() else {
            return;
        };
        if session.auto_route {
            return;
        }
        session.auto_route = true;
        session.updated_at = unix_time();
        if updates_new_task_defaults(session) {
            self.state.last_auto_route = true;
        }
        self.save();
        cx.notify();
    }

    /// Primary modifier + / opens the composer's complete model choices in a
    /// centered modal — the same rows the anchored model menu draws, minus
    /// the provider rail. Holding ⌘ and tapping / again steps the highlight;
    /// releasing ⌘ commits, or parks focus in the filter field when the hold
    /// never stepped. Mouse clicks continue to use the anchored model menu.
    pub(super) fn toggle_model_picker_action(
        &mut self,
        _: &ToggleModelPicker,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A second ⌘/ during the hold steps the open picker rather than
        // reopening it; the release that ends the hold commits the pick.
        if self.cycle_keyboard_options_chord(
            keyboard_options::KeyboardOptionsChord::Model,
            window,
            cx,
        ) {
            return;
        }
        if self.settings_page.is_some() {
            return;
        }
        if self.qa_setup.is_some() {
            return;
        }
        if self.automations_editor.is_some() {
            self.defer_menu_toggle(
                AUTOMATION_MODEL_PICKER_MENU_ID,
                crate::ui::menu::toggle_popover,
                window,
                cx,
            );
            return;
        }
        self.model_picker_target = self.last_focused_composer_target();
        let Some(session) = self.model_picker_session().cloned() else {
            return;
        };
        if !session.can_choose_model(session.provider) {
            return;
        }
        self.model_picker
            .search
            .update(cx, |input, cx| input.clear(cx));
        let items = self.model_keyboard_option_items("", cx);
        let highlighted = items
            .iter()
            .position(keyboard_options::KeyboardOptionItem::selected);
        self.open_keyboard_options(
            tr!("keyboard_options.choose_model").to_string(),
            items,
            highlighted,
            keyboard_options::KeyboardOptionFocus::Modal,
            Some(keyboard_options::KeyboardOptionsChord::Model),
            window,
            cx,
        );
    }

    pub(super) fn step_model_picker_backward_action(
        &mut self,
        _: &StepModelPickerBackward,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cycle_keyboard_options_chord_direction(
            keyboard_options::KeyboardOptionsChord::Model,
            -1,
            window,
            cx,
        );
    }

    /// The ⌘/ modal's rows: the composer picker's merged list carried as
    /// model items, so the modal lists exactly what the anchored panel
    /// draws — Auto stance, favorites, recents, provider blocks — and keeps
    /// each row's favorite/recent marks for the shared row chrome.
    fn model_keyboard_option_items(
        &self,
        normalized_query: &str,
        cx: &App,
    ) -> Vec<keyboard_options::KeyboardOptionItem> {
        let Some(session) = self.model_picker_session() else {
            return Vec::new();
        };
        let selection = self.model_picker_selection(cx);
        let auto_route = routing::pending_auto_route(session);
        let enabled = !session.is_busy();
        self.composer_picker_rows(normalized_query)
            .into_iter()
            .filter_map(|row| {
                let (selected, row_enabled) = match &row {
                    model_picker::PickerRow::Policy(
                        model_picker::PolicyRowId::Auto
                        | model_picker::PolicyRowId::AutoFavorite(_),
                    ) => (
                        auto_route,
                        enabled && self.auto_route_available() && !self.jev_credential_missing(),
                    ),
                    model_picker::PickerRow::Combo(combo) => {
                        let selected =
                            selection
                                .as_ref()
                                .is_some_and(|(provider, model, effort, fast)| {
                                    *provider == combo.provider
                                        && model == &combo.model.id
                                        && effort == &combo.effort
                                        && *fast == combo.fast
                                });
                        (
                            selected,
                            enabled && session.can_choose_model(combo.provider),
                        )
                    }
                    _ => return None,
                };
                Some(keyboard_options::KeyboardOptionItem::Model {
                    row,
                    selected,
                    enabled: row_enabled,
                })
            })
            .collect()
    }

    /// A search edit — or a star toggle — in the open ⌘/ modal rebuilds its
    /// rows in place, the same contract the anchored picker's filter holds:
    /// a live query pins the highlight on the first hit, clearing returns it
    /// to the current selection. `keep` lands the highlight back on a combo
    /// after a rebuild, so toggling a star under the pointer does not jump
    /// the cursor off the row.
    pub(super) fn refilter_model_keyboard_options(
        &mut self,
        keep: Option<(ProviderKind, String, Option<String>, bool)>,
        cx: &mut Context<Self>,
    ) {
        if self.open_keyboard_options_chord() != Some(keyboard_options::KeyboardOptionsChord::Model)
        {
            return;
        }
        let content = self.model_picker.search.read(cx).content().to_owned();
        // Wash the recognized values in structured tokens — `provider:pi`'s
        // `pi` — so a working filter reads differently from a mistyped one.
        let annotations = model_picker::picker_query_annotations(
            &content,
            Self::probes_on(&self.probes, self.model_picker_daemon_key()),
        );
        self.model_picker.search.update(cx, |search, cx| {
            search.set_annotation_ranges(annotations, cx);
        });
        let query = content.trim().to_lowercase();
        let items = self.model_keyboard_option_items(&query, cx);
        let highlighted = keep
            .and_then(|(provider, model, effort, fast)| {
                items.iter().position(|item| match item {
                    keyboard_options::KeyboardOptionItem::Model {
                        row: model_picker::PickerRow::Combo(row),
                        ..
                    } => {
                        row.provider == provider
                            && row.model.id == model
                            && row.effort == effort
                            && row.fast == fast
                    }
                    _ => false,
                })
            })
            .or(if query.is_empty() {
                items
                    .iter()
                    .position(keyboard_options::KeyboardOptionItem::selected)
            } else {
                items
                    .iter()
                    .position(keyboard_options::KeyboardOptionItem::selectable)
            });
        self.replace_keyboard_options_items(items, highlighted, cx);
    }

    /// Primary modifier + Shift + B opens branch choices in a centered modal.
    /// Mouse clicks continue to use the anchored branch popover.
    pub(super) fn toggle_branch_picker_action(
        &mut self,
        _: &ToggleBranchPicker,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A second ⌘⌥⇧N during the hold steps the open picker rather than
        // reopening it; the release that ends the hold commits the pick.
        if self.cycle_keyboard_options_chord(
            keyboard_options::KeyboardOptionsChord::Branch,
            window,
            cx,
        ) {
            return;
        }
        if self.settings_page.is_some() {
            return;
        }
        let Some((items, highlighted, workspace_path)) = self.branch_keyboard_option_items("", cx)
        else {
            return;
        };
        self.refresh_workspace_branch_snapshot(&workspace_path, cx);
        self.branch_picker_mode = BranchPickerMode::Browse;
        self.branch_search.update(cx, |input, cx| input.clear(cx));
        self.branch_create_input
            .update(cx, |input, cx| input.clear(cx));
        self.open_keyboard_options(
            tr!("keyboard_options.choose_branch").to_string(),
            items,
            highlighted,
            keyboard_options::KeyboardOptionFocus::Modal,
            Some(keyboard_options::KeyboardOptionsChord::Branch),
            window,
            cx,
        );
    }

    /// The workspace subject's branch rows for the ⌘⌥⇧N modal: the checkout
    /// candidates plus the create row, filtered and ranked by `query`. Also
    /// returns the workspace path (for the opener's snapshot refresh) and
    /// the index of the currently selected branch's row.
    fn branch_keyboard_option_items(
        &mut self,
        query: &str,
        cx: &mut Context<Self>,
    ) -> Option<(
        Vec<keyboard_options::KeyboardOptionItem>,
        Option<usize>,
        std::path::PathBuf,
    )> {
        let (subject_session_id, subject_project_id) = self.workspace_subject();
        let session = subject_session_id.and_then(|session_id| {
            self.state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .cloned()
        });
        if session.as_ref().is_some_and(AgentSession::is_busy) || self.branch_operation_pending {
            return None;
        }
        let project = subject_project_id
            .and_then(|project_id| self.state.projects.iter().find(|p| p.id == project_id))
            .filter(|project| !project.is_projectless())?;
        let workspace = session
            .as_ref()
            .map(|session| session.workspace.clone())
            .unwrap_or_else(|| self.state.workspace_for_new_session(project.id));
        let workspace_path = session
            .as_ref()
            .and_then(|session| session.workspace.path())
            .unwrap_or(&project.path)
            .to_path_buf();
        let snapshot = self.branch_snapshot_for_workspace(&workspace_path, cx)?;
        let picks_base = worktrees::workspace_picks_base(&workspace, session.as_ref());
        let selected_branch = match &workspace {
            SessionWorkspace::Local => snapshot.display_branch().map(str::to_owned),
            SessionWorkspace::NewWorktree { base_branch } => base_branch
                .clone()
                .or_else(|| snapshot.default_branch.clone())
                .or_else(|| snapshot.display_branch().map(str::to_owned)),
            SessionWorkspace::Worktree { base_branch, .. } if picks_base => snapshot
                .current
                .clone()
                .or_else(|| base_branch.clone())
                .or_else(|| snapshot.default_branch.clone())
                .or_else(|| snapshot.detached_head.clone()),
            SessionWorkspace::Worktree { branch, .. } => snapshot
                .current
                .clone()
                .or_else(|| branch.clone())
                .or_else(|| snapshot.detached_head.clone()),
        }
        .unwrap_or_else(|| tr!("branches.detached_head"));
        let now_unix_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0);
        let branches = composer::visible_branch_entries(
            &snapshot.branches,
            &selected_branch,
            query,
            now_unix_secs,
        );
        let mut items = branches
            .into_iter()
            .map(|branch| {
                let enabled = picks_base || !branch.checked_out_elsewhere;
                keyboard_options::KeyboardOptionItem::Choice(
                    keyboard_options::KeyboardOptionChoice::new(
                        branch.name.clone(),
                        None,
                        Some("icons/git-branch.svg"),
                        branch.name == selected_branch,
                        enabled,
                        keyboard_options::KeyboardOptionAction::Branch(branch.name),
                    ),
                )
            })
            .collect::<Vec<_>>();
        if !picks_base {
            items.push(keyboard_options::KeyboardOptionItem::Choice(
                keyboard_options::KeyboardOptionChoice::new(
                    tr!("branches.create_and_checkout_ellipsis"),
                    None,
                    Some("icons/plus.svg"),
                    false,
                    true,
                    keyboard_options::KeyboardOptionAction::CreateBranch,
                ),
            ));
        }
        let highlighted = items.iter().position(|item| {
            matches!(
                item,
                keyboard_options::KeyboardOptionItem::Choice(choice)
                    if choice.selected
            )
        });
        Some((items, highlighted, workspace_path))
    }

    /// A search edit in the open ⌘⌥⇧N modal rebuilds its rows in place.
    pub(super) fn refilter_branch_keyboard_options(&mut self, cx: &mut Context<Self>) {
        let query = self.branch_search.read(cx).content().trim().to_owned();
        let Some((items, highlighted, _)) = self.branch_keyboard_option_items(&query, cx) else {
            return;
        };
        let highlighted = if query.is_empty() {
            highlighted
        } else {
            items
                .iter()
                .position(|item| matches!(item, keyboard_options::KeyboardOptionItem::Choice(_)))
        };
        self.replace_keyboard_options_items(items, highlighted, cx);
    }

    /// Primary modifier + . opens access and environment choices in a
    /// centered modal. Mouse clicks continue to use the anchored menu.
    pub(super) fn toggle_runtime_mode_picker_action(
        &mut self,
        _: &ToggleRuntimeModePicker,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cycle_keyboard_options_chord(
            keyboard_options::KeyboardOptionsChord::RuntimeMode,
            window,
            cx,
        ) {
            return;
        }
        if self.settings_page.is_some() {
            return;
        }
        self.open_access_control_options(
            Some(keyboard_options::KeyboardOptionsChord::RuntimeMode),
            window,
            cx,
        );
        self.step_armed_keyboard_options(1, cx);
    }

    /// Primary modifier + Shift + . opens the access and environment
    /// choices together, instead of cycling the environment in isolation.
    pub(super) fn toggle_environment_action(
        &mut self,
        _: &ToggleEnvironment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_page.is_some() || !self.state.sandbox_experiment_enabled {
            return;
        }
        self.open_access_control_options(None, window, cx);
    }

    /// A keyboard toggle produces no mouse-down for another open menu's
    /// dismiss-on-down-out to see, so close the rest here. The pickers' toggle
    /// observers update this entity, so the toggle itself has to run after
    /// this listener releases it.
    fn defer_menu_toggle(
        &self,
        menu_id: &'static str,
        toggle: fn(&ContextMenuHandle, MenuAlign, &mut Window, &mut App),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menus = self.menus.borrow();
        let Some(handle) = menus.get(menu_id).cloned() else {
            return;
        };
        let other_open: Vec<_> = menus
            .iter()
            .filter(|(id, other)| id.as_ref() != menu_id && other.is_open())
            .map(|(_, other)| other.clone())
            .collect();
        drop(menus);
        window.defer(cx, move |window, cx| {
            for menu in other_open {
                menu.close(window, cx);
            }
            toggle(&handle, MenuAlign::AboveLeft, window, cx);
        });
    }

    /// ⌘⌥1 routes Auto; ⌘⌥2–⌘⌥9 apply the first eight starred selections to
    /// the composer session — a draft or an idle session, and only while its
    /// provider is one the session may still run.
    pub(super) fn select_favorite_model_action(
        &mut self,
        action: &SelectFavoriteModel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_page.is_some() {
            return;
        }
        // A pick from the chord dismisses an open options modal rather than
        // leaving it stacked over the choice it just applied.
        self.dismiss_keyboard_options(false, window, cx);
        self.model_picker_target = self.last_focused_composer_target();
        let Some(index) = model_picker::favorite_chord_target(action.index) else {
            return;
        };
        if self.state.auto_favorite_position == Some(index) {
            self.choose_auto_route(cx);
            return;
        }
        let Some(favorite) = self
            .state
            .favorite_concrete_index(index)
            .and_then(|index| self.state.favorite_models.get(index))
            .cloned()
        else {
            return;
        };
        let Some(session) = self.model_picker_session() else {
            return;
        };
        if !session.can_choose_model(favorite.provider) {
            return;
        }
        // A switched-off provider's favorite stays reachable only for the
        // session already locked to it — same rule the picker's rows follow.
        let locked = session.provider_locked() && session.provider == favorite.provider;
        if !locked
            && !self.provider_enabled_on(self.daemons.session_owner(session.id), favorite.provider)
        {
            return;
        }
        let (provider, model, effort, fast) = self.favorite_model_combo(&favorite);
        self.choose_model(provider, model, effort, fast, window, cx);
    }

    /// A starred selection in combo terms: packed aliases (`swe-2-high`,
    /// `grok-4.6-xhigh-fast`) written before the catalog folded them resolve
    /// to the base model plus the effort and tier their suffix carries — the
    /// same normalization the picker applies when it lands stars on folded
    /// rows. An unset effort then lands on the model's default rung, matching
    /// `favorite_matches_row`.
    fn favorite_model_combo(
        &self,
        favorite: &FavoriteModel,
    ) -> (ProviderKind, String, Option<String>, bool) {
        let (model, effort, fast) = model_picker::normalize_model_combo(
            Self::probes_on(&self.probes, self.composer_daemon_key()),
            favorite.provider,
            &favorite.model,
            favorite.effort.clone(),
            favorite.fast,
        );
        let effort = effort.or_else(|| {
            self.model_default_effort(self.composer_daemon_key(), favorite.provider, &model)
        });
        (favorite.provider, model, effort, fast)
    }

    /// The effort a `{provider, model}` selection with no stored effort
    /// resolves to: the catalog model's default, or its first ladder rung
    /// when it names none.
    fn model_default_effort(
        &self,
        key: waku_client::DaemonKey,
        provider: ProviderKind,
        model: &str,
    ) -> Option<String> {
        self.provider_probe_on(key, provider)
            .and_then(|probe| probe.model(model))
            .and_then(|model| {
                model.default_reasoning_effort.clone().or_else(|| {
                    model
                        .reasoning_efforts
                        .first()
                        .map(|option| option.id.clone())
                })
            })
    }

    /// ⌥Tab and ⌥⇧Tab open Auto, eligible starred combos, and the most recent
    /// selection together, so the user can choose directly. Holding ⌥ and
    /// tapping Tab again steps the highlight; releasing ⌥ commits.
    pub(super) fn cycle_favorite_model_action(
        &mut self,
        action: &CycleFavoriteModel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let direction = match action.direction {
            crate::FavoriteModelCycleDirection::Forward => 1,
            crate::FavoriteModelCycleDirection::Backward => -1,
        };
        // A second ⌥Tab during the hold steps the open picker rather than
        // reopening it; the release that ends the hold commits the pick.
        if self.cycle_keyboard_options_chord_direction(
            keyboard_options::KeyboardOptionsChord::Favorites,
            direction,
            window,
            cx,
        ) {
            return;
        }
        if self.settings_page.is_some() {
            return;
        }
        self.model_picker_target = self.last_focused_composer_target();
        let Some(session) = self.model_picker_session() else {
            return;
        };
        // Same gate the ⌘⌥n chords apply: a started session only runs its
        // locked provider; a draft runs whichever providers are enabled.
        let locked_provider = session.provider_locked().then_some(session.provider);
        let session_key = self.daemons.session_owner(session.id);
        let eligible = |provider: ProviderKind| {
            session.can_choose_model(provider)
                && (Some(provider) == locked_provider
                    || (locked_provider.is_none()
                        && self.provider_enabled_on(session_key, provider)))
        };
        let mut combos: Vec<(ProviderKind, String, Option<String>, bool)> = Vec::new();
        for favorite in &self.state.favorite_models {
            if !eligible(favorite.provider) {
                continue;
            }
            // Normalizing folds packed spellings onto their base combo — a
            // packed star and the matching base pick collapse to one entry
            // rather than two stops that apply the same selection.
            let combo = self.favorite_model_combo(favorite);
            if !combos.contains(&combo) {
                combos.push(combo);
            }
        }
        let recent = self
            .state
            .recent_model_uses
            .iter()
            .filter(|use_| eligible(use_.provider))
            .map(|use_| {
                let (model, effort, fast) = model_picker::normalize_model_combo(
                    Self::probes_on(&self.probes, session_key),
                    use_.provider,
                    &use_.model,
                    use_.effort.clone(),
                    use_.fast,
                );
                (use_.provider, model, effort, fast)
            })
            .find(|combo| !combos.contains(combo));
        if let Some(recent) = recent {
            combos.push(recent);
        }
        let auto_available = self.auto_route_available()
            && !self.jev_credential_missing()
            && self.state.auto_favorite_position.is_some();
        if combos.is_empty() && !auto_available {
            return;
        }
        let current = self
            .session_model_combo(session)
            .map(|(model, effort, fast)| (session.provider, model, effort, fast));
        let auto_route = routing::pending_auto_route(session);
        let mut items = Vec::with_capacity(combos.len() + if auto_available { 1 } else { 0 });
        items.extend(combos.iter().map(|(provider, model, effort, fast)| {
            let catalog_model = self
                .provider_probe_on(session_key, *provider)
                .and_then(|probe| probe.model(model))
                .cloned()
                .unwrap_or_else(|| ProviderModel::new(model.clone(), model.clone()));
            let favorite_index = self.state.favorite_models.iter().position(|favorite| {
                self.favorite_model_combo(favorite)
                    == (*provider, model.clone(), effort.clone(), *fast)
            });
            let selected = !auto_route
                && current.as_ref().is_some_and(
                    |(current_provider, current_model, current_effort, current_fast)| {
                        current_provider == provider
                            && current_model == model
                            && current_effort == effort
                            && current_fast == fast
                    },
                );
            keyboard_options::KeyboardOptionItem::Model {
                row: model_picker::PickerRow::Combo(model_picker::ModelPickerRow {
                    provider: *provider,
                    model: catalog_model,
                    effort: effort.clone(),
                    fast: *fast,
                    favorite_index: favorite_index.map(|i| self.state.favorite_display_index(i)),
                    favorite_rank: None,
                    recent_rank: None,
                }),
                selected,
                enabled: true,
            }
        }));
        if auto_available {
            let position = self.state.auto_favorite_position.unwrap_or(0);
            let index = items
                .iter()
                .position(|item| match item {
                    keyboard_options::KeyboardOptionItem::Model {
                        row: model_picker::PickerRow::Combo(row),
                        ..
                    } => row.favorite_index.is_none_or(|i| i > position),
                    _ => false,
                })
                .unwrap_or(items.len());
            items.insert(
                index,
                keyboard_options::KeyboardOptionItem::Model {
                    row: model_picker::PickerRow::Policy(model_picker::PolicyRowId::AutoFavorite(
                        position,
                    )),
                    selected: auto_route,
                    enabled: true,
                },
            );
        }
        let highlighted = items
            .iter()
            .position(keyboard_options::KeyboardOptionItem::selected);
        self.open_keyboard_options(
            tr!("keyboard_options.favorite_models").to_string(),
            items,
            highlighted,
            keyboard_options::KeyboardOptionFocus::Modal,
            Some(keyboard_options::KeyboardOptionsChord::Favorites),
            window,
            cx,
        );
        // The picker has no search to land in, so a bare press-release
        // should still change something — open one choice past the current
        // one in the chord's direction.
        self.step_armed_keyboard_options(direction, cx);
    }

    /// ⌘E and ⌘⇧E show the current model's complete reasoning-effort ladder.
    /// Providers that can return to a base default include the unset step.
    pub(super) fn cycle_reasoning_effort_action(
        &mut self,
        action: &CycleReasoningEffort,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let direction = match action.direction {
            crate::EffortCycleDirection::Forward => 1,
            crate::EffortCycleDirection::Backward => -1,
        };
        if self.cycle_keyboard_options_chord_direction(
            keyboard_options::KeyboardOptionsChord::ReasoningEffort,
            direction,
            window,
            cx,
        ) {
            return;
        }
        if self.settings_page.is_some() {
            return;
        }
        self.model_picker_target = self.last_focused_composer_target();
        let Some((steps, current)) = self.model_picker_session().and_then(|session| {
            let model = self.model_metadata_for_session(session)?;
            if model.reasoning_efforts.is_empty() {
                return None;
            }
            let current = self
                .session_model_combo(session)
                .and_then(|(_, effort, _)| effort);
            let mut steps: Vec<Option<String>> = Vec::new();
            if super::model_picker::supports_reasoning_default_reset(session.provider) {
                steps.push(None);
            }
            steps.extend(
                model
                    .reasoning_efforts
                    .iter()
                    .map(|option| Some(option.id.clone())),
            );
            Some((steps, current))
        }) else {
            return;
        };
        let Some(session) = self.model_picker_session() else {
            return;
        };
        let Some(model) = self.model_metadata_for_session(session) else {
            return;
        };
        let items = steps
            .iter()
            .map(|effort| {
                let (label, description) = match effort {
                    Some(effort) => (
                        model
                            .reasoning_efforts
                            .iter()
                            .find(|option| option.id == *effort)
                            .map(|option| option.label.clone())
                            .unwrap_or_else(|| effort.clone()),
                        None,
                    ),
                    None => (
                        tr!("keyboard_options.default_effort").to_string(),
                        Some(tr!("keyboard_options.default_effort_description").to_string()),
                    ),
                };
                keyboard_options::KeyboardOptionItem::Choice(
                    keyboard_options::KeyboardOptionChoice::new(
                        label,
                        description,
                        None,
                        effort == &current,
                        !session.is_busy(),
                        keyboard_options::KeyboardOptionAction::ReasoningEffort(effort.clone()),
                    ),
                )
            })
            .collect::<Vec<_>>();
        let highlighted = items.iter().position(|item| {
            matches!(
                item,
                keyboard_options::KeyboardOptionItem::Choice(choice)
                    if choice.selected
            )
        });
        self.open_keyboard_options(
            tr!("keyboard_options.choose_reasoning_effort").to_string(),
            items,
            highlighted,
            keyboard_options::KeyboardOptionFocus::Modal,
            Some(keyboard_options::KeyboardOptionsChord::ReasoningEffort),
            window,
            cx,
        );
        self.step_armed_keyboard_options(direction, cx);
    }

    pub(super) fn toggle_favorite_model(
        &mut self,
        provider: ProviderKind,
        model: String,
        effort: Option<String>,
        fast: bool,
        cx: &mut Context<Self>,
    ) {
        let default_effort =
            self.model_default_effort(self.model_picker_daemon_key(), provider, &model);
        let matches = |favorite: &FavoriteModel| {
            super::model_picker::favorite_matches_row(
                favorite,
                provider,
                &model,
                effort.as_deref(),
                fast,
                default_effort.as_deref(),
            )
        };
        if let Some(index) = self
            .state
            .favorite_models
            .iter()
            .position(|favorite| matches(favorite))
        {
            // Unstarring parks the row where it sits until the picker hides:
            // the entry leaves `favorite_models` — the star empties and the
            // ⌘⌥ chords compact — but pins its block slot so a re-star can
            // restore it whole instead of digging it back up.
            let before_auto = self.state.auto_favorite_position.is_some_and(|p| index < p);
            if let Some(position) = self.state.auto_favorite_position.as_mut() {
                if index < *position {
                    *position -= 1;
                }
            }
            let favorite = self.state.favorite_models.remove(index);
            let mut position = index;
            for pinned in &self.pinned_unfavorites {
                if pinned.position <= position {
                    position += 1;
                }
            }
            self.pinned_unfavorites
                .push(model_picker::PinnedUnfavorite {
                    favorite,
                    position,
                    before_auto,
                });
            self.pinned_unfavorites
                .sort_by_key(|pinned| pinned.position);
        } else if let Some(parked) = self
            .pinned_unfavorites
            .iter()
            .position(|pinned| matches(&pinned.favorite))
        {
            // Re-starring a parked row undoes the removal at its old slot —
            // original position, original chord.
            let pinned = self.pinned_unfavorites.remove(parked);
            let index = pinned.position
                - self
                    .pinned_unfavorites
                    .iter()
                    .filter(|other| other.position < pinned.position)
                    .count();
            if let Some(position) = self.state.auto_favorite_position.as_mut() {
                if pinned.before_auto {
                    *position += 1;
                }
            }
            self.state
                .favorite_models
                .insert(index.min(self.state.favorite_models.len()), pinned.favorite);
        } else {
            self.state.favorite_models.push(FavoriteModel {
                provider,
                model,
                effort,
                fast,
            });
        }
        self.save();
        cx.notify();
    }

    pub(super) fn toggle_auto_favorite(&mut self, cx: &mut Context<Self>) {
        self.state.auto_favorite_position = if self.state.auto_favorite_position.is_some() {
            None
        } else {
            Some(self.state.favorite_models.len())
        };
        self.save();
        self.refilter_model_keyboard_options(None, cx);
        cx.notify();
    }

    /// Drag-reorder inside the picker's favorites section: the dropped entry
    /// takes the target row's slot.
    pub(super) fn move_favorite_model(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        self.state.move_model_favorite(from, to);
        self.save();
        cx.notify();
    }

    pub(super) fn set_runtime_mode(
        &mut self,
        mode: RuntimeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A mode change restarts the driver — providers refuse to retune a
        // running session's permission posture — so while a turn is live the
        // pick waits for it to settle rather than cancelling it.
        let Some((session_id, session_changed)) = self
            .composer_session()
            .filter(|session| !session.is_busy())
            .map(|session| (session.id, session.runtime_mode != mode))
        else {
            return;
        };
        // The first Full access pick goes through the one-time confirmation;
        // its confirm calls back into this method once acknowledged.
        if full_access_pick_needs_confirmation(
            mode,
            self.state.full_access_acknowledged,
            session_changed,
        ) {
            let focus = self.open_full_access_dialog(cx);
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| window.focus(&focus, cx));
            });
            return;
        }
        if session_changed {
            let session = self
                .composer_session_mut()
                .expect("composer session still exists");
            session.runtime_mode = mode;
            session.updated_at = session.updated_at.max(unix_time());
            self.record_selection(session_id, vec![waku_protocol::task_metadata::ConfigurationChange::Mode(mode)]);
            // Retire the attachment before Resume can submit. An asynchronous
            // ApplyOptions response could otherwise close a newly begun turn
            // or let it run with the previous permission mode. The next send
            // starts a fresh runtime with this selection.
            self.reset_session_runtime(session_id);
            self.save();
            cx.notify();
        }
    }

    /// The environment is fixed when the session boots; once a task has
    /// started it can only report where it runs, not move. The experiment
    /// gate is absolute — no client path may mark a task sandboxed or
    /// cloud-run while the surface that would explain the claim is hidden.
    pub(super) fn set_environment(
        &mut self,
        environment: SessionEnvironment,
        cx: &mut Context<Self>,
    ) {
        if !self.state.sandbox_experiment_enabled {
            return;
        }
        let Some((current, provider)) = self
            .composer_session()
            .filter(|session| !session.has_started())
            .map(|session| (session.environment(), session.provider))
        else {
            return;
        };
        // A Cloud pick only exists where the provider can host it — callers
        // that cycle the list never send it, but guard anyway.
        let environment = if environment.is_cloud() && !provider.supports_cloud() {
            SessionEnvironment::Local
        } else {
            environment
        };
        let session_changed = current != environment;
        let remembered_changed = self.state.last_environment() != environment;
        if session_changed {
            self.composer_session_mut()
                .expect("composer session still exists")
                .environment = environment;
        }
        if session_changed || remembered_changed {
            self.state.last_environment = environment;
            self.state.last_sandboxed = false;
            self.save();
            cx.notify();
        }
    }

    pub(super) fn set_reasoning_effort(&mut self, effort: String, cx: &mut Context<Self>) {
        if let Some(session) = self.model_picker_session_mut()
            && session.reasoning_effort.as_deref() != Some(effort.as_str())
        {
            let session_id = session.id;
            session.reasoning_effort = Some(effort.clone());
            if updates_new_task_defaults(session) {
                self.state.last_reasoning_effort = Some(effort);
            }
            self.remember_selected_model_traits();
            if let Some(session) = self.model_picker_session() {
                self.record_selection(
                    session_id,
                    vec![waku_protocol::task_metadata::ConfigurationChange::Effort(
                        session.reasoning_effort.clone(),
                    )],
                );
            }
            self.apply_session_options(session_id, cx);
            self.save();
            cx.notify();
        }
    }

    /// Clears an explicitly chosen OpenCode variant back to the base model's
    /// `default` selection.
    pub(super) fn clear_reasoning_effort(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.model_picker_session_mut()
            && super::model_picker::supports_reasoning_default_reset(session.provider)
            && session.reasoning_effort.is_some()
        {
            let session_id = session.id;
            session.reasoning_effort = None;
            if updates_new_task_defaults(session) {
                self.state.last_reasoning_effort = None;
            }
            self.remember_selected_model_traits();
            if let Some(session) = self.model_picker_session() {
                self.record_selection(
                    session_id,
                    vec![waku_protocol::task_metadata::ConfigurationChange::Effort(
                        session.reasoning_effort.clone(),
                    )],
                );
            }
            self.apply_session_options(session_id, cx);
            self.save();
            cx.notify();
        }
    }

    pub(super) fn set_service_tier(&mut self, tier: String, cx: &mut Context<Self>) {
        if let Some(session) = self.model_picker_session_mut()
            && session.service_tier.as_deref() != Some(tier.as_str())
        {
            let session_id = session.id;
            session.service_tier = Some(tier.clone());
            if updates_new_task_defaults(session) {
                self.state.last_service_tier = Some(tier);
            }
            self.remember_selected_model_traits();
            if let Some(session) = self.model_picker_session() {
                self.record_selection(
                    session_id,
                    vec![waku_protocol::task_metadata::ConfigurationChange::Tier(
                        session.service_tier.clone(),
                    )],
                );
            }
            self.apply_session_options(session_id, cx);
            self.save();
            cx.notify();
        }
    }

    pub(super) fn set_context_window(&mut self, window: String, cx: &mut Context<Self>) {
        if let Some(session) = self.model_picker_session_mut()
            && session.context_window.as_deref() != Some(window.as_str())
        {
            let session_id = session.id;
            session.context_window = Some(window.clone());
            if updates_new_task_defaults(session) {
                self.state.last_context_window = Some(window);
            }
            self.remember_selected_model_traits();
            if let Some(session) = self.model_picker_session() {
                self.record_selection(
                    session_id,
                    vec![waku_protocol::task_metadata::ConfigurationChange::Context(
                        session.context_window.clone(),
                    )],
                );
            }
            self.apply_session_options(session_id, cx);
            self.save();
            cx.notify();
        }
    }

    pub(super) fn set_agent_preset(&mut self, agent_preset: String, cx: &mut Context<Self>) {
        let selectable = self
            .provider_probe_on(self.model_picker_daemon_key(), ProviderKind::DeepSeek)
            .is_some_and(|probe| {
                probe
                    .agent_presets
                    .iter()
                    .any(|preset| preset.id == agent_preset)
            });
        if !selectable {
            return;
        }
        if let Some(session) = self.model_picker_session_mut()
            && session.provider == ProviderKind::DeepSeek
            && !session.has_started()
            && !session.is_busy()
            && session.agent_preset.as_deref() != Some(agent_preset.as_str())
        {
            let session_id = session.id;
            session.agent_preset = Some(agent_preset);
            // A provider cursor makes a session started, so this is normally a
            // no-op. It also closes the narrow race where a blank runtime was
            // prepared but had not reported its native session yet.
            self.reset_session_runtime(session_id);
            self.save();
            cx.notify();
        }
    }

    pub(super) fn cancel_turn(&mut self, cx: &mut Context<Self>) {
        self.escape_stop_confirmation.clear();
        let Some(session_id) = self.composer_session_id() else {
            return;
        };
        self.cancel_session_turn(session_id, cx);
    }

    /// Whether the session's retained driver is still settling the cancelled
    /// turn on the wire — the worker is parked inside the in-flight prompt
    /// until the provider finishes killing its foreground work. Past
    /// `CANCEL_DRAIN_TIMEOUT` the entry is dead: a provider that never
    /// resolves the cancelled prompt must not park the queue forever.
    pub(super) fn session_is_draining_cancel(&self, session_id: Uuid) -> bool {
        self.cancel_drains
            .get(&session_id)
            .is_some_and(|since| since.elapsed() < CANCEL_DRAIN_TIMEOUT)
    }

    /// A submission whose preparation the user stopped never reached a
    /// provider. Its background work still runs to completion on the daemon —
    /// `finish_submission_preparation` discards the result and closes a
    /// provider that already spawned — but the eagerly-begun turn unwinds
    /// now and the prompt returns to the composer for a resend with
    /// different settings.
    fn abandon_submission_preparation(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        // Goal operations accepted during preparation would otherwise start
        // pursuing the moment a runtime installs; the user stopped the task.
        self.pending_runtime_operations.remove(&session_id);
        self.submission_stages.remove(&session_id);
        let selected = self.state.selected_session == Some(session_id);
        if selected {
            self.sync_transcript_rows();
        }
        let previous_kinds = if selected {
            self.transcript_row_kinds.borrow().clone()
        } else {
            Vec::new()
        };
        // The original submission is parked inside the discarded background
        // task, so the unstarted turn's own message rebuilds the draft.
        let durable = self.desktop_queue_preparations.remove(&session_id);
        let resend = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(composer::undelivered_turn_resend);
        self.track_active_turn_outcome(session_id, crate::analytics::TurnOutcome::Cancelled);
        if let Some(session) = self.state.session_mut(session_id)
            && session.status == SessionStatus::Connecting
        {
            if let Some(turn_id) = session.active_turn_id() {
                session.unwind_unstarted_turn(turn_id);
            }
            session.status = SessionStatus::Idle;
            session.updated_at = unix_time();
        }
        if selected {
            if self
                .transcript_anchor
                .get()
                .is_some_and(|anchor| anchor.session_id == session_id)
            {
                self.transcript_anchor.set(None);
                self.transcript_anchor_following.set(false);
            }
            self.splice_transcript_rows_after_visibility_change(&previous_kinds);
        }
        if durable.is_none()
            && (selected || self.duo.session_id() == Some(session_id))
            && let Some((_, message_id, mut submission)) = resend
        {
            if self.duo.session_id() == Some(session_id) {
                submission.queued_id = Some(message_id);
            }
            self.restore_composer_submission(session_id, submission, cx);
        }
        if let Some(submission) = durable {
            self.park_unconfirmed_follow_up(session_id, submission);
        }
        self.drain_pending_workspace_cleanups(cx);
        self.state.mark_session_dirty(session_id);
        self.save();
        cx.notify();
    }

    /// Apply a user Stop from this client or another attached client without
    /// sending another cancellation command back to the daemon.
    pub(super) fn settle_cancelled_turn(
        &mut self,
        session_id: Uuid,
        runtime: Option<&mut SessionRuntime>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.pending_runtime_operations.remove(&session_id);
        self.deferred_steers.remove(&session_id);
        let has_active_turn = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .and_then(AgentSession::active_turn_id)
            .is_some();
        if has_active_turn {
            self.pending_queue_drains.retain(|id| *id != session_id);
            self.stopped_queue_sends.remove(&session_id);
        }
        let previous_kinds = has_active_turn
            .then(|| self.snapshot_selected_transcript_rows(session_id))
            .flatten();
        self.finish_streaming_assistant(session_id);
        self.complete_turn_blocks(session_id);
        self.settle_foreground_work(session_id, BackgroundWorkStatus::Stopped);
        if let Some(runtime) = runtime {
            runtime.stream_phase = None;
            runtime.pending_permission = None;
            runtime.pending_user_input = None;
            runtime.pending_computer_approval = None;
            // A steer still awaiting its provider echo must not acknowledge
            // into the settled session; the user asked to stop, not to
            // continue.
            runtime.pending_steers.clear();
            runtime.computer_use_previews.clear();
        }
        if has_active_turn {
            let needs_fallback = !self.turn_has_assistant_message(session_id);
            // Stop can land after the prompt was dispatched but before the
            // provider confirmed the turn — it may never have seen the
            // message, which a bare "Stopped" doesn't say.
            let provider_never_confirmed = self
                .state
                .sessions
                .iter()
                .find(|session| session.id == session_id)
                .and_then(|session| session.turns.last())
                .is_some_and(|turn| {
                    turn.status == TurnStatus::Running && !turn.provider_turn_started
                });
            if let Some(session) = self.state.session_mut(session_id) {
                session.status = SessionStatus::Idle;
                // Held steer previews return to the queue card, where the
                // user can send them explicitly after Stop.
                let queued_ids: HashSet<_> = session
                    .queued_messages
                    .iter()
                    .filter(|message| !message.is_agent_owned())
                    .map(|message| message.id)
                    .collect();
                session
                    .messages
                    .retain(|message| !queued_ids.contains(&message.id));
                if needs_fallback {
                    session.push_notice_message(
                        MessageRole::Assistant,
                        if provider_never_confirmed {
                            tr!("session.stopped_before_start")
                        } else {
                            tr!("session.stopped")
                        },
                        TranscriptNotice::Status {
                            kind: TranscriptNoticeStatus::Stopped,
                        },
                    );
                }
            }
            let finished = self.finish_active_turn_with_analytics(
                session_id,
                TurnStatus::Interrupted,
                crate::analytics::TurnOutcome::Cancelled,
            );
            // This stop was the user's — attribute it so the fold reads
            // "You stopped" rather than a daemon or provider interrupt.
            if let Some(turn) = self
                .state
                .session_mut(session_id)
                .and_then(|session| session.turns.last_mut())
                .filter(|turn| turn.status == TurnStatus::Interrupted)
            {
                turn.interruption = Some(waku_protocol::model::TurnInterruption::You);
            }
            let turn_id = finished.map(|(id, _)| id);
            self.note_turn_finished_for_status_markers(session_id, turn_id, None, cx);
            self.note_turn_finished_for_action_predictions(session_id, turn_id, None, cx);
        }
        if has_active_turn {
            self.capture_latest_turn_checkpoint_for(session_id);
            self.start_pending_checkpoint_captures(cx);
        }
        if let Some(previous_kinds) = previous_kinds.as_deref() {
            self.splice_active_transcript_rows_after_visibility_change(previous_kinds);
        }
        has_active_turn
    }

    pub(super) fn cancel_session_turn_inner(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        self.cancel_rush_resume(session_id);
        if self.duo.session_id() == Some(session_id) {
            self.cancel_duo_opening();
            // A replacement prompt also cancels the previous response here.
            // Only the explicit Stop speaking control mutes that new prompt.
            self.interrupt_duo_speaking();
        }
        self.escape_stop_confirmation.clear();
        self.deferred_steers.remove(&session_id);
        self.pending_queue_drains.retain(|id| *id != session_id);
        self.stopped_queue_sends.remove(&session_id);
        if self.pending_session_cancels.contains(&session_id)
            && self.session_hydrations.contains(session_id)
            && !self.runtimes.contains_key(&session_id)
        {
            return;
        }
        if !self.runtimes.contains_key(&session_id)
            && self.state.sessions.iter().any(|session| {
                session.id == session_id
                    && session.status.is_busy()
                    && (!session.detail_loaded || self.runtime_attach_pending.contains(&session_id))
            })
        {
            self.pending_session_cancels.insert(session_id);
            self.start_runtime_attachment(session_id, cx);
            cx.notify();
            return;
        }
        // Preparation's worktree, checkpoint, routing, and spawn work has no
        // mid-flight interrupt, so Stop abandons the wait: the background
        // result is discarded when it lands and the unstarted turn unwinds
        // with its prompt back in the composer.
        if self.submission_preparations.remove(&session_id) {
            self.abandon_submission_preparation(session_id, cx);
            return;
        }
        let retain_runtime = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| retain_runtime_after_cancel(session.provider))
            || self.session_has_live_detached_work(session_id);
        // Goal operations queued behind a starting runtime would set the
        // objective after this stop and begin pursuing it; the user asked to
        // stop, so they leave with the turn.
        self.pending_runtime_operations.remove(&session_id);
        // The registry marks this turn's work Stopped below, but a retained
        // runtime keeps provider-side work running unless it is told. Stop
        // each stoppable foreground item while the driver is still attached;
        // detached work survives Stop by design.
        if self.runtimes.contains_key(&session_id) {
            let keys = self
                .background_work
                .get(&session_id)
                .map(|registry| registry.live_stoppable_foreground_keys())
                .unwrap_or_default();
            for key in keys {
                self.stop_background_work(session_id, key, cx);
            }
        }
        let mut runtime = self.runtimes.remove(&session_id);
        if let Some(runtime) = runtime.as_ref() {
            runtime.driver.cancel();
            if retain_runtime {
                // A retained runtime's Computer Use descendants still belong
                // to the cancelled turn; the kernel's own cancel marker
                // catches an in-flight `js` call.
                runtime.driver.cancel_computer_use();
            }
        }
        // Do not leave already-received text in the smoothing queue: once the
        // message is marked complete, a later delta would otherwise create a
        // second assistant bubble. Show the received portion immediately.
        // Buffered turn-completion events also must not start queued
        // follow-ups: the user asked to stop, not to continue.
        let mut keep_runtime = true;
        if let Some(runtime) = runtime.as_mut() {
            Self::collect_runtime_events(runtime, usize::MAX);
            while let Some(event) = runtime.pending_events.pop_front() {
                keep_runtime &= self.handle_driver_event(session_id, runtime, event, false, cx);
                if !keep_runtime {
                    break;
                }
            }
        }
        let has_active_turn = self.settle_cancelled_turn(session_id, runtime.as_mut(), cx);
        // A retained runtime keeps the provider process — and its native
        // session — warm for the next prompt. Amp is the exception: with no
        // stream interrupt, Stop must end the process and resume the thread
        // later. A detached process or subagent also forces retention so
        // Goddard can keep observing and stopping it.
        if retain_runtime && keep_runtime {
            if let Some(runtime) = runtime.take() {
                self.runtimes.insert(session_id, runtime);
                // The driver is still parked inside the cancelled turn's
                // in-flight prompt: until the provider resolves it — killing
                // its foreground terminal on the way — commands sent to the
                // driver queue invisibly. Submissions take the visible
                // follow-up queue until the settle lands.
                if has_active_turn {
                    self.cancel_drains.insert(session_id, Instant::now());
                }
            }
        } else if let Some(runtime) = runtime {
            self.cancel_drains.remove(&session_id);
            runtime.driver.close();
        }
        self.remeasure_transcript_tail();
        self.save();
        cx.notify();
    }

    /// Answer a pending permission on the session the card belongs to.
    /// Approval cards are rendered wherever a supervisor surfaces them —
    /// including a Boss transcript listing its employees — so the session
    /// travels with the action rather than being read from the selection,
    /// and a card whose request was already settled or superseded answers
    /// nothing: the runtime's pending request must still be this one.
    pub(super) fn respond_permission(
        &mut self,
        session_id: Uuid,
        request_id: String,
        option_id: String,
        cx: &mut Context<Self>,
    ) {
        let computer_approval =
            waku_protocol::computer_use::ComputerApprovalId::decode(&request_id);
        let provider = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.provider.id());
        let decision = if let Some(runtime) = self.runtimes.get_mut(&session_id)
            && runtime
                .pending_permission
                .as_ref()
                .is_some_and(|pending| pending.request_id == request_id)
        {
            let decision = runtime
                .pending_permission
                .as_ref()
                .and_then(|permission| {
                    permission
                        .options
                        .iter()
                        .find(|option| option.id == option_id)
                })
                .map_or(
                    "other",
                    |option| if option.allow { "allow" } else { "deny" },
                );
            runtime.driver.respond(request_id, option_id.clone());
            runtime.pending_permission = None;
            Some(decision)
        } else {
            None
        };
        let Some(decision) = decision else {
            return;
        };
        if let Some(provider) = provider {
            self.analytics
                .track(crate::analytics::Event::PermissionResponded {
                    provider,
                    kind: if computer_approval.is_some() {
                        "computer_use"
                    } else {
                        "provider"
                    },
                    decision,
                });
        }
        if option_id == "always"
            && let Some(grant) = computer_approval.and_then(|approval| approval.app_grant())
        {
            if let Some(saved) = self
                .state
                .computer_use_allowed_apps
                .iter_mut()
                .find(|saved| saved.key() == grant.key())
            {
                *saved = grant;
            } else {
                self.state.computer_use_allowed_apps.push(grant);
            }
            self.save();
        }
        if let Some(session) = self.state.session_mut(session_id) {
            self.weekly.answered(session_id);
            session.status = SessionStatus::Working;
        }
        cx.notify();
    }

    /// Answer a daemon-owned `agentRenameSelf`/`agentProposeArchive`
    /// request. The response rides the ordinary `Respond` command — the
    /// daemon resolves its parked waiter instead of forwarding to the
    /// driver — and the card drops locally; other clients clear on the
    /// daemon's `RequestSettled`.
    pub(super) fn respond_daemon_request(
        &mut self,
        session_id: Uuid,
        request_id: String,
        option_id: String,
        cx: &mut Context<Self>,
    ) {
        let provider = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.provider.id());
        let Some(runtime) = self.runtimes.get_mut(&session_id) else {
            return;
        };
        // A card for a superseded request answers nothing — the parked
        // daemon waiter it names must still be the pending one.
        if runtime
            .pending_daemon_request
            .as_ref()
            .is_none_or(|pending| pending.request_id != request_id)
        {
            return;
        }
        let decision = runtime
            .pending_daemon_request
            .as_ref()
            .filter(|pending| pending.request_id == request_id)
            .and_then(|pending| pending.options.iter().find(|option| option.id == option_id))
            .map_or(
                "other",
                |option| {
                    if option.allow { "allow" } else { "deny" }
                },
            );
        let kind = if request_id.starts_with(waku_protocol::PLAN_FINALIZE_REQUEST_PREFIX) {
            "plan_finalize"
        } else if request_id.starts_with(waku_protocol::AGENT_ARCHIVE_REQUEST_PREFIX) {
            "agent_archive"
        } else {
            "agent_rename"
        };
        runtime.driver.respond(request_id, option_id);
        runtime.pending_daemon_request = None;
        if let Some(provider) = provider {
            self.analytics
                .track(crate::analytics::Event::PermissionResponded {
                    provider,
                    kind,
                    decision,
                });
        }
        cx.notify();
    }

    /// The free-text answer field a session's question card edits — the
    /// shared composer-adjacent input for the selected session, the card's
    /// own entity for a supervisor-surfaced employee request.
    fn user_input_answer_for(&self, session_id: Uuid) -> Option<Entity<TextInput>> {
        if self.attention_session_id() == Some(session_id) {
            Some(self.user_input_answer.clone())
        } else {
            self.employee_input_answers.get(&session_id).cloned()
        }
    }

    pub(super) fn clear_user_input_answer(&self, session_id: Uuid, cx: &mut Context<Self>) {
        if let Some(input) = self.user_input_answer_for(session_id) {
            input.update(cx, |input, cx| input.clear(cx));
        }
    }

    pub(super) fn sync_user_input_answer(&mut self, session_id: Uuid, cx: &mut Context<Self>) {
        let answer = self
            .runtimes
            .get(&session_id)
            .and_then(|runtime| runtime.pending_user_input.as_ref())
            .and_then(|pending| {
                pending
                    .current_question()
                    .map(|question| (pending, question))
            })
            .and_then(|(pending, question)| pending.custom_answers.get(&question.id))
            .cloned()
            .unwrap_or_default();
        if let Some(input) = self.user_input_answer_for(session_id) {
            input.update(cx, |input, cx| input.set_content(answer, cx));
        }
    }

    /// The session's pending questions — `None` when absent or when the
    /// card that raised the action belongs to an already-settled request.
    fn pending_user_input_mut(
        &mut self,
        session_id: Uuid,
        request_id: Option<&str>,
    ) -> Option<&mut PendingUserInput> {
        self.runtimes
            .get_mut(&session_id)
            .and_then(|runtime| runtime.pending_user_input.as_mut())
            .filter(|pending| request_id.is_none_or(|request_id| pending.request_id == request_id))
    }

    pub(super) fn update_user_input_custom_answer(
        &mut self,
        session_id: Uuid,
        answer: impl AsRef<str>,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_user_input_mut(session_id, None) else {
            return;
        };
        let Some(question_id) = pending
            .current_question()
            .map(|question| question.id.clone())
        else {
            return;
        };
        let answer = answer.as_ref().to_owned();
        if answer.trim().is_empty() {
            pending.custom_answers.remove(&question_id);
        } else {
            pending.custom_answers.insert(question_id.clone(), answer);
            pending.selections.remove(&question_id);
        }
        cx.notify();
    }

    pub(super) fn submit_user_input_custom_answer(
        &mut self,
        session_id: Uuid,
        answer: String,
        cx: &mut Context<Self>,
    ) {
        if answer.trim().is_empty() {
            return;
        }
        self.update_user_input_custom_answer(session_id, answer, cx);
        let request_id = self
            .runtimes
            .get(&session_id)
            .and_then(|runtime| runtime.pending_user_input.as_ref())
            .map(|pending| pending.request_id.clone());
        if let Some(request_id) = request_id {
            self.advance_user_input(session_id, request_id, cx);
        }
    }

    pub(super) fn select_user_input_option(
        &mut self,
        session_id: Uuid,
        request_id: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_user_input_mut(session_id, Some(&request_id)) else {
            return;
        };
        let Some((question_id, multi_select)) = pending
            .current_question()
            .map(|question| (question.id.clone(), question.multi_select))
        else {
            return;
        };
        let selected = pending.selections.entry(question_id.clone()).or_default();
        if multi_select {
            if let Some(index) = selected.iter().position(|answer| answer == &label) {
                selected.remove(index);
            } else {
                selected.push(label);
            }
        } else {
            selected.clear();
            selected.push(label);
        }
        if selected.is_empty() {
            pending.selections.remove(&question_id);
        }
        pending.custom_answers.remove(&question_id);
        self.clear_user_input_answer(session_id, cx);
        cx.notify();
    }

    pub(super) fn previous_user_input(
        &mut self,
        session_id: Uuid,
        request_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_user_input_mut(session_id, Some(&request_id)) else {
            return;
        };
        if pending.question_index == 0 {
            return;
        }
        pending.question_index -= 1;
        self.sync_user_input_answer(session_id, cx);
        cx.notify();
    }

    pub(super) fn advance_user_input(
        &mut self,
        session_id: Uuid,
        request_id: String,
        cx: &mut Context<Self>,
    ) {
        let should_submit = {
            let Some(pending) = self.pending_user_input_mut(session_id, Some(&request_id)) else {
                return;
            };
            let Some(question) = pending.current_question() else {
                return;
            };
            let answered = pending
                .custom_answers
                .get(&question.id)
                .is_some_and(|answer| !answer.trim().is_empty())
                || pending
                    .selections
                    .get(&question.id)
                    .is_some_and(|answers| !answers.is_empty());
            if !answered {
                return;
            }
            if pending.question_index + 1 < pending.questions.len() {
                pending.question_index += 1;
                false
            } else {
                true
            }
        };

        if should_submit {
            let Some(runtime) = self.runtimes.get_mut(&session_id) else {
                return;
            };
            let Some(pending) = runtime.pending_user_input.take() else {
                return;
            };
            let answers = pending.answers();
            runtime
                .driver
                .respond_user_input(pending.request_id, answers);
            if let Some(session) = self.state.session_mut(session_id) {
                self.weekly.answered(session_id);
                session.status = SessionStatus::Working;
            }
            self.clear_user_input_answer(session_id, cx);
        } else {
            self.sync_user_input_answer(session_id, cx);
        }
        cx.notify();
    }

    /// Settle the pending questions with the typed clarification — the
    /// provider reads it as "let me explain" and re-decides rather than
    /// recording an answer. Only offered where the transport supports
    /// user-input actions; the button itself gates on non-empty text.
    pub(super) fn clarify_user_input(
        &mut self,
        session_id: Uuid,
        request_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.runtimes.get_mut(&session_id) else {
            return;
        };
        let Some(content) = runtime
            .pending_user_input
            .as_ref()
            .filter(|pending| pending.request_id == request_id)
            .and_then(|pending| {
                pending
                    .current_question()
                    .and_then(|question| pending.custom_answers.get(&question.id))
            })
            .cloned()
            .filter(|content| !content.trim().is_empty())
        else {
            return;
        };
        let Some(pending) = runtime.pending_user_input.take() else {
            return;
        };
        runtime
            .driver
            .clarify_user_input(pending.request_id, content);
        if let Some(session) = self.state.session_mut(session_id) {
            self.weekly.answered(session_id);
            session.status = SessionStatus::Working;
        }
        self.clear_user_input_answer(session_id, cx);
        cx.notify();
    }

    /// Dismiss the pending questions without answering. The provider stops
    /// waiting on them; the card is gone either way, so a transport that
    /// ignores the command leaves no dead UI.
    pub(super) fn dismiss_user_input(
        &mut self,
        session_id: Uuid,
        request_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.runtimes.get_mut(&session_id) else {
            return;
        };
        let pending = runtime
            .pending_user_input
            .take_if(|pending| pending.request_id == request_id);
        let Some(pending) = pending else {
            return;
        };
        runtime.driver.cancel_user_input(pending.request_id);
        if let Some(session) = self.state.session_mut(session_id) {
            self.weekly.answered(session_id);
            session.status = SessionStatus::Working;
        }
        self.clear_user_input_answer(session_id, cx);
        cx.notify();
    }

    pub(super) fn respond_computer_permission(
        &mut self,
        session_id: Uuid,
        decision: &'static str,
        cx: &mut Context<Self>,
    ) {
        let provider = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map_or("unknown", |session| session.provider.id());
        let Some(mut runtime) = self.runtimes.remove(&session_id) else {
            return;
        };
        let Some(pending) = runtime.pending_computer_approval.take() else {
            self.runtimes.insert(session_id, runtime);
            return;
        };

        if decision == "deny" {
            runtime.driver.reject_computer_tool(
                pending.request,
                "The user denied control of this app.".into(),
            );
        } else {
            let key = pending.target.grant_key();
            runtime.computer_session_grants.insert(key);
            if decision == "always" && pending.target.persistable() {
                let grant = crate::computer_use::ComputerAppGrant {
                    bundle_id: pending.target.bundle_id.clone(),
                    app_name: pending.target.app_name.clone(),
                    verified: true,
                };
                if let Some(existing) = self
                    .state
                    .computer_use_allowed_apps
                    .iter_mut()
                    .find(|existing| existing.key() == grant.key())
                {
                    *existing = grant;
                    self.save();
                } else {
                    self.state.computer_use_allowed_apps.push(grant);
                    self.save();
                }
            }
            runtime.driver.run_computer_tool(pending.request);
        }
        if let Some(session) = self.state.session_mut(session_id) {
            self.weekly.answered(session_id);
            session.status = SessionStatus::Working;
        }
        self.analytics
            .track(crate::analytics::Event::PermissionResponded {
                provider,
                kind: "computer_use",
                decision: match decision {
                    "deny" => "deny",
                    "always" => "allow_always",
                    "task" => "allow_task",
                    _ => "other",
                },
            });
        self.runtimes.insert(session_id, runtime);
        cx.notify();
    }

    pub(super) fn bring_computer_use_to_front(&mut self, window_id: u64, cx: &mut Context<Self>) {
        if let Some(runtime) = self
            .state
            .selected_session
            .and_then(|session_id| self.runtimes.get_mut(&session_id))
            && let Some(index) = runtime.computer_use_previews.iter().position(|preview| {
                preview
                    .target
                    .as_ref()
                    .is_some_and(|target| target.window_id == window_id)
            })
        {
            let preview = runtime.computer_use_previews.remove(index);
            runtime.computer_use_previews.push(preview);
        }
        cx.notify();
    }

    pub(super) fn dismiss_computer_use(&mut self, window_id: u64, cx: &mut Context<Self>) {
        if let Some(runtime) = self
            .state
            .selected_session
            .and_then(|session_id| self.runtimes.get_mut(&session_id))
        {
            if let Some(preview) = runtime.computer_use_previews.iter_mut().find(|preview| {
                preview
                    .target
                    .as_ref()
                    .is_some_and(|target| target.window_id == window_id)
            }) {
                // Keep the hidden entry until the turn ends so the next
                // screenshot cannot reopen a preview the user just closed.
                preview.visible = false;
                preview.decode_task = None;
                preview.frames = Default::default();
            }
        }
        cx.notify();
    }

    pub(super) fn add_project(&mut self, cx: &mut Context<Self>) {
        if self.daemon.is_remote() {
            self.show_toast(tr!("errors.remote_project_picker"));
            cx.notify();
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr!("project.add_project").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    if let Some(existing) = this.state.projects.iter().find(|p| p.path == path) {
                        this.select_project(existing.id, cx);
                        return;
                    }
                    let mut project = Project::from_path(path);
                    project.bookmark = crate::bookmarks::create(&project.path);
                    let project_id = project.id;
                    this.state.projects.push(project);
                    Project::resolve_display_names(&mut this.state.projects);
                    this.analytics.track(crate::analytics::Event::ProjectAdded);
                    this.create_session_for(project_id, this.state.last_provider, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn create_projectless_session(&mut self, cx: &mut Context<Self>) {
        self.create_projectless_session_inner(None, None, false, cx);
    }

    /// `create_projectless_session` for an incognito task — the shared draft
    /// reuse is skipped for the same reason as `create_incognito_session_for`.
    pub(super) fn create_incognito_projectless_session(&mut self, cx: &mut Context<Self>) {
        self.create_projectless_session_inner(None, None, true, cx);
    }

    /// The draft `create_projectless_session` reuses — a composer's "No
    /// project" pick asks the same question to tell whether it lands on an
    /// existing row or provisions a new workspace.
    pub(super) fn reusable_projectless_draft(&self) -> Option<Uuid> {
        self.state
            .sessions
            .iter()
            .find(|session| {
                !session.has_started()
                    && !session.is_side_chat()
                    // A temporary chat's draft cannot stand in for a plain
                    // pick — reusing it would land the pick off the record.
                    && !session.incognito
                    && !self.session_is_boss_managed(session)
                    && projectless_draft_owns_workspace(&self.state.sessions, session)
                    && self.state.projects.iter().any(|project| {
                        project.id == session.project_id
                            && project.is_projectless()
                            && !crate::projectless::is_legacy_root_path(&project.path)
                            && !self.is_remote_project(project.id)
                    })
            })
            .map(|session| session.id)
    }

    /// `create_projectless_session` carrying the draft a "No project" pick
    /// was made from: when provisioning lands, the draft moves onto the new
    /// project rather than leaving a stale row under the old one.
    /// `draft_source` is the composer slot the pick's text was filed under;
    /// it follows the draft once the destination's key is known.
    pub(super) fn create_projectless_session_inner(
        &mut self,
        retarget_draft: Option<Uuid>,
        draft_source: Option<crate::persistence::ComposerDraftKey>,
        incognito: bool,
        cx: &mut Context<Self>,
    ) {
        if !incognito && let Some(draft_id) = self.reusable_projectless_draft() {
            self.select_session(draft_id, cx);
            self.move_composer_draft_after_project_change(draft_source, cx);
            return;
        }

        // A "No project" pick made on a temporary chat needs no new
        // workspace — the draft already owns a projectless one. The pick
        // retires its incognito and keeps the draft where it is.
        if !incognito
            && let Some(draft_id) = retarget_draft
            && self.is_temporary_chat_draft(draft_id)
            && self
                .state
                .sessions
                .iter()
                .find(|session| session.id == draft_id)
                .is_some_and(|session| {
                    projectless_draft_owns_workspace(&self.state.sessions, session)
                })
        {
            self.state
                .session_mut(draft_id)
                .map(|session| session.incognito = false);
            self.select_session(draft_id, cx);
            self.move_composer_draft_after_project_change(draft_source, cx);
            self.schedule_composer_draft_save(cx);
            return;
        }

        // Projectless workspaces stay local: the projectless root is a path
        // under `~/.waku` on the creating host, and "no project" should not
        // pick a host at random.
        let workspace = waku_client::WorkspaceClient::new(self.daemon.client());
        cx.spawn(async move |waku, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match workspace.request(
                        waku_client::WorkspaceOperation::CreateProjectlessWorkspace {
                            prompt: None,
                        },
                    )? {
                        waku_client::WorkspaceResult::ProjectlessWorkspace { cwd } => Ok(cwd),
                        _ => anyhow::bail!("the daemon returned an invalid projectless response"),
                    }
                })
                .await;
            let _ = waku.update(cx, |waku, cx| match result {
                Ok(cwd) => {
                    let mut project = Project::from_path(cwd);
                    project.name = Project::PROJECTLESS_NAME.to_owned();
                    let project_id = project.id;
                    waku.state.projects.push(project);
                    Project::resolve_display_names(&mut waku.state.projects);
                    // The draft the pick was typed into moves onto the new
                    // project — unless it started or materialized a
                    // worktree while provisioning was in flight, in which
                    // case the fresh-draft path takes over.
                    if let Some(draft_id) = retarget_draft {
                        // Same retirement `retarget_draft_session` applies —
                        // reachable when a sibling task owns the temporary
                        // chat's workspace and the pick had to provision.
                        let retires_temporary_chat = waku.is_temporary_chat_draft(draft_id);
                        if let Some(session) = waku.state.session_mut(draft_id)
                            && !session.has_started()
                            && !matches!(session.workspace, SessionWorkspace::Worktree { .. })
                        {
                            if retires_temporary_chat {
                                session.incognito = false;
                            }
                            session.project_id = project_id;
                            session.workspace = SessionWorkspace::Local;
                            waku.daemons
                                .claim_session(draft_id, waku.daemons.project_owner(project_id));
                            if retires_temporary_chat {
                                waku.schedule_composer_draft_save(cx);
                            }
                        }
                    }
                    // The provisioned project is itself projectless, so it
                    // must take the direct creation path — `create_session_for`
                    // would route it back through here.
                    if incognito {
                        waku.create_incognito_session_for(project_id, waku.state.last_provider, cx);
                    } else {
                        waku.create_session_under_project(
                            project_id,
                            waku.state.last_provider,
                            true,
                            false,
                            cx,
                        );
                    }
                    waku.move_composer_draft_after_project_change(draft_source, cx);
                    // A "no project" pick from the overlay's composer
                    // retargets its new-task destination to the provisioned
                    // workspace, carrying the typed draft across.
                    if waku.big_picture.is_open()
                        && waku.big_picture.target().is_none()
                        && waku.big_picture.new_task_project != Some(project_id)
                    {
                        let source = waku.big_picture.draft_key;
                        waku.big_picture.new_task_project = Some(project_id);
                        waku.sync_big_picture_draft(cx);
                        waku.move_composer_draft_after_project_change(source, cx);
                    }
                    // A Big Picture new-task submit stashes its prompt while
                    // the workspace is provisioned; the fresh draft is now
                    // selected, so it can land.
                    waku.drain_big_picture_pending_submission(cx);
                }
                Err(error) => {
                    waku.show_toast(tr!("errors.create_projectless_task", error = error));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// A projectless draft can stand in for the next "No project" pick only
/// while it still owns its workspace — the draft is its project's only
/// session. A sibling task that already ran owns the directory, and
/// reusing the draft would put the new task in that task's place.
fn projectless_draft_owns_workspace(sessions: &[AgentSession], draft: &AgentSession) -> bool {
    sessions
        .iter()
        .all(|other| other.id == draft.id || other.project_id != draft.project_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projectless_draft_owns_workspace_only_while_alone_on_its_project() {
        let project = Uuid::new_v4();
        let draft = AgentSession::new(project, ProviderKind::OpenCode);
        assert!(projectless_draft_owns_workspace(&[draft.clone()], &draft));

        // A sibling task already ran in the project — the directory is
        // that task's, and the draft can't stand in for a fresh pick.
        let mut ran = AgentSession::new(project, ProviderKind::OpenCode);
        ran.detail_loaded = false;
        assert!(!projectless_draft_owns_workspace(
            &[draft.clone(), ran],
            &draft
        ));

        // Sessions on other projects don't count against it.
        let elsewhere = AgentSession::new(Uuid::new_v4(), ProviderKind::OpenCode);
        assert!(projectless_draft_owns_workspace(
            &[draft.clone(), elsewhere],
            &draft
        ));
    }

    #[test]
    fn full_access_pick_confirms_only_once_and_only_when_it_changes() {
        // Unacknowledged Full access picks that would change state gate.
        assert!(full_access_pick_needs_confirmation(
            RuntimeMode::FullAccess,
            false,
            true
        ));
        // Other modes never do.
        assert!(!full_access_pick_needs_confirmation(
            RuntimeMode::Ask,
            false,
            true
        ));
        // Acknowledged once, never again.
        assert!(!full_access_pick_needs_confirmation(
            RuntimeMode::FullAccess,
            true,
            true
        ));
        // A no-op re-pick of the current mode doesn't prompt.
        assert!(!full_access_pick_needs_confirmation(
            RuntimeMode::FullAccess,
            false,
            false
        ));
    }

    #[test]
    fn new_task_carries_the_current_tasks_environment() {
        let mut current = AgentSession::new(Uuid::new_v4(), ProviderKind::OpenCode);
        current.environment = SessionEnvironment::Sandbox;

        let environment = |current, remembered, enabled, default| {
            new_task_environment(current, remembered, enabled, default, ProviderKind::Codex)
        };
        assert_eq!(
            environment(Some(&current), SessionEnvironment::Local, true, false),
            SessionEnvironment::Sandbox
        );
        assert_eq!(
            environment(None, SessionEnvironment::Local, true, false),
            SessionEnvironment::Local
        );
        assert_eq!(
            environment(None, SessionEnvironment::Sandbox, true, false),
            SessionEnvironment::Sandbox
        );
        // The experiment gate keeps remembered or inherited intent from
        // reaching a draft while the surface is hidden.
        assert_eq!(
            environment(Some(&current), SessionEnvironment::Sandbox, false, false),
            SessionEnvironment::Local
        );
        // The daemon's sandbox-by-default pref overrides the remembered
        // choice for fresh tasks; the experiment gate still wins over it.
        assert_eq!(
            environment(None, SessionEnvironment::Local, true, true),
            SessionEnvironment::Sandbox
        );
        assert_eq!(
            environment(None, SessionEnvironment::Local, false, true),
            SessionEnvironment::Local
        );
        // A Cloud pick only carries to providers that can host it.
        assert_eq!(
            new_task_environment(
                None,
                SessionEnvironment::Cloud,
                true,
                false,
                ProviderKind::Codex
            ),
            SessionEnvironment::Cloud
        );
        assert_eq!(
            new_task_environment(
                None,
                SessionEnvironment::Cloud,
                true,
                false,
                ProviderKind::Pi
            ),
            SessionEnvironment::Local
        );
    }

    #[test]
    fn new_task_navigation_reuses_a_draft_from_the_current_project() {
        let project_id = Uuid::new_v4();
        let draft = AgentSession::new(project_id, ProviderKind::Codex);
        let mut started = AgentSession::new(project_id, ProviderKind::Claude);
        started.begin_turn("Existing task");
        let mut navigation = SessionNavigation::default();

        navigation.remember_new_task(draft.id);
        navigation.visit(
            Some(NavigationLocation::Task(draft.id)),
            NavigationLocation::Task(started.id),
        );

        assert_eq!(
            navigation.remembered_new_task(&[draft.clone(), started], project_id, |_| false),
            Some(draft.id)
        );
    }

    #[test]
    fn new_task_navigation_never_reopens_a_queued_employee() {
        // A queued employee has no turns, so `has_started` alone cannot tell
        // it from a draft — the boss-managed check is what keeps ⌘N from
        // landing on the employee instead of the New task page.
        let project_id = Uuid::new_v4();
        let employee = AgentSession::new(project_id, ProviderKind::Codex);
        let mut navigation = SessionNavigation::default();
        navigation.remember_new_task(employee.id);

        assert_eq!(
            navigation.remembered_new_task(&[employee], project_id, |_| true),
            None
        );
    }

    #[test]
    fn new_task_navigation_does_not_reopen_a_draft_from_another_project() {
        let draft = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        let current_project_id = Uuid::new_v4();
        let mut navigation = SessionNavigation::default();

        navigation.remember_new_task(draft.id);

        assert_eq!(
            navigation.remembered_new_task(&[draft], current_project_id, |_| false),
            None
        );
    }

    #[test]
    fn new_task_navigation_does_not_reopen_a_started_or_removed_draft() {
        let project_id = Uuid::new_v4();
        let mut draft = AgentSession::new(project_id, ProviderKind::Codex);
        let mut navigation = SessionNavigation::default();
        navigation.remember_new_task(draft.id);

        draft.begin_turn("Start it");
        assert_eq!(
            navigation.remembered_new_task(&[draft.clone()], project_id, |_| false),
            None
        );

        navigation.remove(draft.id);
        assert_eq!(navigation.new_task, None);
    }

    #[test]
    fn stopping_releases_only_the_runtime_without_a_stream_interrupt() {
        // Amp has no stream interrupt; every other provider keeps its runtime.
        assert!(!retain_runtime_after_cancel(ProviderKind::Amp));
        for provider in ProviderKind::ALL {
            if provider != ProviderKind::Amp {
                assert!(retain_runtime_after_cancel(provider));
            }
        }
    }
}
