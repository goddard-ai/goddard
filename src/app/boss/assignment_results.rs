//! Completion reports have one desktop receipt per event, independent of the
//! transcript read position. A reconnect may replay a still-unread report.
use super::*;

/// The first sync after a restart can include work finished while offline.
/// Older pages can arrive alongside fresh events, so remember their IDs too,
/// but only announce arrivals inside the previously loaded window.
pub(super) fn new_assignment_results<'a>(
    desktop: &mut PersistedState,
    previous: Option<&BossState>,
    next: &'a BossState,
) -> Vec<&'a waku_protocol::boss_chat::Event> {
    let mut pending: HashMap<_, _> = next
        .chat_events
        .iter()
        .filter(|event| {
            event.is_assignment_result()
                && !next.chat_timeline.live.contains(&event.id)
                && !desktop.boss_chat_seen_events.contains(&event.id)
                && !desktop.boss_chat_received_results.contains(&event.id)
        })
        .map(|event| (event.id, event))
        .collect();
    if pending.is_empty() {
        return Vec::new();
    }
    let history = previous
        .filter(|old| {
            old.identity.id == next.identity.id
                && old.chat_timeline.generation == next.chat_timeline.generation
                && old.chat_timeline.has_older
        })
        .and_then(|old| old.chat_appearances.first())
        .and_then(|first| {
            next.chat_appearances
                .iter()
                .position(|row| row.id == first.id)
        })
        .unwrap_or_default();
    for reply in next
        .chat_prompts
        .iter()
        .filter_map(|prompt| prompt.reply_to)
    {
        pending.remove(&reply);
    }
    let mut arrivals = Vec::new();
    for (index, row) in next.chat_appearances.iter().enumerate() {
        if !row.repeated_context
            && let Some(event) = pending.remove(&row.event_id)
        {
            desktop.boss_chat_received_results.insert(event.id);
            if index >= history {
                arrivals.push(event);
            }
        }
    }
    arrivals
}

impl Waku {
    /// The driver may settle before the roster refresh. An unknown employee
    /// must not race a second, generic banner against the durable result.
    pub(in crate::app) fn boss_owns_completion_alert(&self, session: &AgentSession) -> bool {
        if self.session_is_employee(session) {
            let Some((state, employee)) = self.boss_ui.states.values().find_map(|state| {
                let employee = state
                    .employees
                    .iter()
                    .chain(state.retired_employees.iter())
                    .find(|employee| employee.session_id == session.id)?;
                Some((state, employee))
            }) else {
                return true;
            };
            return employee.work_goal == waku_protocol::boss::EmployeeGoal::Actor
                && (state.chat_requests.iter().any(|request| {
                    request.employees.contains(&session.id)
                        && request.coordinator_session == Some(employee.supervisor_id)
                }) || state
                    .chains
                    .iter()
                    .flat_map(|chain| &chain.steps)
                    .flat_map(|step| &step.attempts)
                    .any(|attempt| attempt.employee_id == Some(session.id)));
        }
        if !self.boss_ui.request_sessions.contains(&session.id) {
            return false;
        }
        // Both the banner (before settlement) and the unread stamp (after
        // settlement) must identify the same turn.
        let turn = session.turns.last().map(|turn| turn.id);
        session
            .messages
            .iter()
            .rev()
            .find(|message| message.role == MessageRole::User && message.turn_id == turn)
            .is_some_and(|prompt| {
                self.boss_ui
                    .states
                    .values()
                    .flat_map(|state| &state.chat_requests)
                    .any(|request| {
                        request.coordinator_session == Some(session.id)
                            && (request.handoff_turns.contains(&prompt.id)
                                || request.delegated_prompts.contains(&prompt.id))
                    })
            })
    }

    pub(super) fn receive_assignment_results(
        &mut self,
        key: DaemonKey,
        next: &BossState,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = next.session_id else {
            return;
        };
        let before = self.state.boss_chat_received_results.len();
        let results = new_assignment_results(&mut self.state, self.boss_ui.states.get(&key), next);
        if self.state.boss_chat_received_results.len() == before {
            return;
        }
        // The catalog session never runs a turn of its own. Its dot and the
        // next-unread command use the same stamp as ordinary tasks.
        let reading = cx.active_window().is_some()
            && self
                .task_read_visits
                .iter()
                .flatten()
                .any(|(id, _, _, _)| *id == chat);
        if !results.is_empty() && !reading {
            self.unread_sweep_visited.remove(&chat);
            self.state.unseen_completions.insert(chat, unix_time());
        }
        let focused = self.focused_project_id();
        let banners: HashSet<_> = results
            .into_iter()
            .filter(|event| focused.is_none_or(|id| event.project_id == Some(id)))
            .map(|event| event.id)
            .collect();
        if banners.is_empty()
            || self.store.is_auxiliary()
            || !self.state.notify_turn_finished
            || cx.active_window().is_some()
        {
            if let Err(error) = self.store.defer_app_state(&self.state) {
                eprintln!("could not save Boss Chat result receipts: {error}");
            }
            return;
        }

        // Submit the snapshot now to order it with subsequent app saves. Only
        // post to the OS once the receipt is durable, without blocking a frame.
        let checkpoint = match self.store.queue_app_state_checkpoint(&self.state) {
            Ok(checkpoint) => checkpoint,
            Err(error) => {
                eprintln!("could not queue Boss Chat result receipts: {error}");
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { checkpoint.recv() })
                .await;
            if !matches!(saved, Ok(Ok(()))) {
                eprintln!("could not save Boss Chat result receipts: {saved:?}");
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if !this.state.notify_turn_finished || cx.active_window().is_some() {
                    return;
                }
                let Some(state) = this
                    .boss_ui
                    .states
                    .get(&key)
                    .filter(|s| s.session_id == Some(chat))
                else {
                    return;
                };
                for event in state
                    .chat_events
                    .iter()
                    .filter(|event| banners.contains(&event.id))
                {
                    // Clear, a read or a focus change can win the race with disk.
                    let id = event.id;
                    if this.state.boss_chat_seen_events.contains(&id)
                        || this
                            .focused_project_id()
                            .is_some_and(|p| event.project_id != Some(p))
                    {
                        continue;
                    }
                    let employee = event
                        .task_id
                        .and_then(|id| this.boss_ui.identities.get(&id));
                    let title = match employee {
                        Some(employee) => format!("{} · {}", state.identity.name, employee.name),
                        None => state.identity.name.clone(),
                    };
                    let body = match event.content {
                        waku_protocol::boss_chat::EventContent::Outcome {
                            completion: Some(waku_protocol::boss_chat::CompletionScope::Outcome),
                            ..
                        } => tr!("boss.chat_completed"),
                        _ => tr!("boss.chat_assignment_finished"),
                    };
                    crate::platform::show_task_notification(
                        &assignment_result_notification_tag(chat, id),
                        &title,
                        &body,
                        cx,
                    );
                }
            });
        })
        .detach();
    }
}
