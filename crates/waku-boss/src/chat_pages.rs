//! A disposable index over committed state. Losing the index costs a fresh
//! page. No client cursor can cause a write, dispatch, or read receipt.
use super::BossService;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;
use waku_protocol::{
    boss::{BossResult, BossState},
    boss_chat::{APPROVE_PROPOSAL, ChatCursor},
};

const PAGE: usize = 100;

pub(super) struct Changes {
    epoch: Uuid,
    updated: HashMap<Uuid, u64>,
    inserted: HashMap<Uuid, u64>,
}
impl Default for Changes {
    fn default() -> Self {
        Self {
            epoch: Uuid::new_v4(),
            updated: Default::default(),
            inserted: Default::default(),
        }
    }
}

impl Changes {
    pub(super) fn committed(&mut self, old: &BossState, new: &BossState) {
        if old.chat_timeline.generation != new.chat_timeline.generation
            || old.revision >= new.revision
        {
            *self = Self::default();
            return;
        }
        // Appearances are inserted anywhere, but never moved or deleted
        // within a generation. Fall back to a reset if this ever changes.
        let mut prior = old.chat_appearances.iter().peekable();
        for row in &new.chat_appearances {
            if prior.next_if(|p| *p == row).is_none() {
                self.inserted.insert(row.id, new.revision);
            }
        }
        if prior.next().is_some() {
            *self = Self::default();
            return;
        }
        macro_rules! track {
            ($field:ident) => {{
                for (i, row) in new.$field.iter().enumerate() {
                    if old.$field.get(i) != Some(row) {
                        self.updated.insert(row.id, new.revision);
                    }
                }
            }};
        }
        track!(chat_prompts);
        track!(chat_events);
        track!(chat_requests);
        // A quiet card can enrich an existing event after publication.
        for id in new.chat_timeline.messages.keys() {
            if !old.chat_timeline.messages.contains_key(id) {
                self.updated.insert(*id, new.revision);
            }
        }
        for (id, notice) in &new.chat_timeline.notices {
            if old.chat_timeline.notices.get(id) != Some(notice) {
                self.updated.insert(*id, new.revision);
            }
        }
    }

    fn page(&self, state: &BossState, cursor: Option<ChatCursor>, older: bool) -> BossResult {
        let rows = &state.chat_appearances;
        let generation = state.chat_timeline.generation;
        let base = cursor
            .filter(|c| {
                c.epoch == self.epoch && c.generation == generation && c.revision <= state.revision
            })
            .and_then(|c| {
                let offset = if c.has_more {
                    let id = c.first?;
                    rows.iter().position(|r| r.id == id)?
                } else {
                    0
                };
                Some((offset, c.revision))
            });
        let (offset, revision) = base.unwrap_or((rows.len(), 0));
        let mut start = if older || base.is_none() {
            offset.saturating_sub(PAGE)
        } else {
            offset
        };
        while start > 0 && start < rows.len() && rows[start - 1].group_id == rows[start].group_id {
            start -= 1;
        }
        let cursor = ChatCursor {
            epoch: self.epoch,
            generation,
            revision: state.revision,
            first: rows.get(start).map(|r| r.id),
            has_more: start > 0,
        };
        let mut ids = HashSet::new();
        let mut visible_events = HashSet::new();
        let mut positions = Vec::new();
        let mut appearances = Vec::new();
        for (i, row) in rows.iter().enumerate().skip(start) {
            visible_events.insert(row.event_id);
            if i < offset || self.inserted.get(&row.id).is_some_and(|r| *r > revision) {
                positions.push(i - start);
                appearances.push(row.clone());
                ids.insert(row.event_id);
            } else if self
                .updated
                .get(&row.event_id)
                .is_some_and(|r| *r > revision)
            {
                ids.insert(row.event_id);
            }
        }
        // Select before cloning. An unchanged chat should copy no transcript
        // text, attachment references, or private intake receipts.
        let timeline = &state.chat_timeline;
        let proposals: HashMap<_, _> = state.chat_events.iter()
            .filter(|event| event.content.is_proposal())
            .map(|event| (event.id, event.request_id))
            .collect();
        let reply_prompts: HashMap<_, _> = state.chat_prompts.iter()
            .filter(|prompt| prompt.reply_to.is_some_and(|id| proposals.contains_key(&id)))
            .map(|prompt| (prompt.id, prompt))
            .collect();
        let mut revision_events = HashSet::new();
        let mut revision_prompts = HashSet::new();
        for event in &state.chat_events {
            if let Some(prompt) = event.parent_id.and_then(|id| reply_prompts.get(&id))
                && let Some(target) = event.revised_proposal_target(prompt)
                && proposals.get(&target) == Some(&event.request_id)
                && (ids.contains(&target) || (visible_events.contains(&target)
                    && self.updated.get(&event.id).is_some_and(|v| *v > revision)))
            {
                revision_events.insert(event.id);
                revision_prompts.insert(prompt.id);
            }
        }
        let mut prompts: Vec<_> = state
            .chat_prompts
            .iter()
            .filter(|prompt| {
                ids.contains(&prompt.id)
                    || revision_prompts.contains(&prompt.id)
                    || ((reply_prompts.contains_key(&prompt.id) || prompt.text == APPROVE_PROPOSAL)
                        && prompt.reply_to.is_some_and(|event| {
                            ids.contains(&event)
                                || (visible_events.contains(&event)
                                    && self.updated.get(&prompt.id).is_some_and(|v| *v > revision))
                        }))
            })
            .cloned()
            .collect();
        // A repeated proposal can be visible before its reply or revision.
        // Include their metadata without adding transcript appearances.
        if prompts.iter().any(|prompt| ids.contains(&prompt.id) && prompt.reply_target().is_some()) {
            let sources: HashMap<_, _> = rows.iter().map(|row| (row.id, row.event_id)).collect();
            let deliverables: HashSet<_> = state.deliverables.iter().map(|item| item.id).collect();
            let removed: HashSet<_> = state.chat_events.iter().filter_map(|event| {
                match event.content {
                    waku_protocol::boss_chat::EventContent::Deliverable { deliverable_id }
                        if !deliverables.contains(&deliverable_id) => Some(event.id),
                    _ => None,
                }
            }).collect();
            for prompt in &mut prompts {
                if ids.contains(&prompt.id) && let Some(target) = prompt.reply_target() {
                    if sources.get(&target.appearance_id) != Some(&target.event_id)
                        || removed.contains(&target.event_id)
                    {
                        prompt.reply_excerpt = None;
                    } else if prompt.reply_excerpt.is_none() {
                        // Older records predate the saved excerpt.
                        prompt.reply_excerpt = crate::boss::chat_reply_excerpt(state, target.event_id);
                    }
                }
            }
        }
        let mut state = BossState {
            chat_submissions: Vec::new(),
            chat_appearances: appearances,
            chat_prompts: prompts,
            chat_events: state
                .chat_events
                .iter()
                .filter(|e| ids.contains(&e.id) || revision_events.contains(&e.id))
                .cloned()
                .collect(),
            // Coordinator identity is needed even outside the visible window.
            chat_requests: state
                .chat_requests
                .iter()
                .filter(|r| {
                    base.is_none() || self.updated.get(&r.id).is_some_and(|v| *v > revision)
                })
                .cloned()
                .collect(),
            chat_timeline: waku_protocol::boss_chat::Timeline {
                generation,
                messages: ids
                    .iter()
                    .filter_map(|id| Some((*id, timeline.messages.get(id)?.clone())))
                    .collect(),
                notices: ids
                    .iter()
                    .filter_map(|id| Some((*id, *timeline.notices.get(id)?)))
                    .collect(),
                events: ids
                    .iter()
                    .filter(|id| timeline.events.contains(*id))
                    .copied()
                    .collect(),
                cleared: if start == 0 && (base.is_none() || offset > 0) {
                    timeline.cleared.clone()
                } else {
                    None
                },
                ..Default::default()
            },
            employee_prompt_controls: Default::default(),
            chat_read_position: state.chat_read_position,
            counsel: state.counsel.clone(),
            completion_reports: state.completion_reports.clone(),
            instruction_pins: state.instruction_pins.clone(),
            chains: state.chains.clone(),
            identity: state.identity.clone(),
            persona_id: state.persona_id,
            employee_persona_id: state.employee_persona_id,
            specialist_persona_ids: state.specialist_persona_ids.clone(),
            persona_defaults: state.persona_defaults.clone(),
            persona_default_notice: state.persona_default_notice.clone(),
            session_id: state.session_id,
            personas: state.personas.clone(),
            employees: state.employees.clone(),
            retired_employees: state.retired_employees.clone(),
            deliverables: state.deliverables.clone(),
            planning: state.planning.clone(),
            outcomes: state.outcomes.clone(),
            goals_viewed_at: state.goals_viewed_at,
            resource_policy: state.resource_policy.clone(),
            next_sequence: state.next_sequence,
            next_event_id: state.next_event_id,
            name_cursor: state.name_cursor,
            outbox: state.outbox.clone(),
            waves: state.waves.clone(),
            wave_outbox: state.wave_outbox.clone(),
            revision: state.revision,
        };
        state.refresh_employee_prompt_controls();
        BossResult::ChatPage {
            state,
            cursor,
            reset: base.is_none(),
            live: Vec::new(),
            positions,
        }
    }
}

impl BossService {
    pub(super) fn chat_page(&self, cursor: Option<ChatCursor>, older: bool) -> BossResult {
        let state = self.state.lock();
        self.chat_changes.lock().page(&state, cursor, older)
    }

    pub fn chat_stream_contains(&self, id: Uuid) -> bool {
        let state = self.state.lock();
        state.chat_timeline.messages.contains_key(&id) || state.chat_timeline.events.contains(&id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use waku_protocol::boss::BossOperation;
    use waku_protocol::boss_chat::{Appearance, RequestNotice};

    #[test]
    fn explicit_reply_keeps_its_preview_when_the_source_is_on_an_older_page() {
        use waku_protocol::boss_chat::{Prompt, Routing};

        let source = row();
        let reply = row();
        let text = format!("Original\n  {}", "界".repeat(160));
        let excerpt = format!("Original {} […]", "界".repeat(131));
        let make_prompt = |id, text, reply_to, reply_appearance| Prompt {
            id,
            text,
            submitted_at: 0,
            project_id: None,
            reply_to,
            reply_appearance,
            reply_excerpt: None,
            full_access_source: None,
            routing: Routing::Pending,
        };
        let mut state = BossService::disabled(Default::default()).document();
        state.chat_appearances.push(source.clone());
        state.chat_appearances.extend((0..PAGE).map(|_| row()));
        state.chat_appearances.push(reply.clone());
        state.chat_prompts.push(make_prompt(source.id, text, None, None));
        state.chat_prompts.push(make_prompt(
            reply.id,
            "Follow-up".into(),
            Some(source.event_id),
            Some(source.id),
        ));
        state.chat_submissions.push(waku_protocol::boss_chat::AcceptedSubmission {
            id: reply.id,
            message: waku_protocol::model::Message::new(
                waku_protocol::model::MessageRole::User,
                "Follow-up",
            ),
            quote: Some("Private routing context".into()),
        });
        let changes = Changes::default();
        let page = |state: &BossState| {
            let BossResult::ChatPage { state, .. } = changes.page(state, None, true) else {
                panic!("expected chat page")
            };
            assert!(!state.chat_appearances.iter().any(|row| row.id == source.id));
            assert!(state.chat_submissions.is_empty());
            assert_eq!(state.chat_prompts.len(), 1);
            state.chat_prompts.into_iter().next().unwrap()
        };
        // Legacy records can still resolve their preview against the full history.
        assert_eq!(page(&state).reply_excerpt.as_deref(), Some(excerpt.as_str()));
        state.chat_prompts[1].reply_excerpt = Some(excerpt.clone());
        assert_eq!(page(&state).reply_excerpt, Some(excerpt));
        assert_eq!(page(&state).text, "Follow-up");

        state.chat_appearances.remove(0);
        assert_eq!(page(&state).reply_excerpt, None);
    }

    fn row() -> Appearance {
        let id = Uuid::new_v4();
        Appearance {
            id,
            event_id: id,
            group_id: id,
            repeated_context: false,
            priority_after: None,
            priority_before: None,
        }
    }

    #[test]
    fn proposal_approval_metadata_follows_a_repeated_proposal_on_reload() {
        use waku_protocol::boss_chat::{Intent, Prompt, Routing};

        let service = BossService::disabled(Default::default());
        let mut state = service.document();
        let original = row();
        let input = row();
        let mut quote = row();
        quote.event_id = original.event_id;
        quote.repeated_context = true;
        let approval = Prompt {
            id: input.event_id,
            text: APPROVE_PROPOSAL.into(),
            submitted_at: 1,
            project_id: None,
            reply_to: Some(original.event_id),
            reply_appearance: Some(original.id),
            reply_excerpt: None,
            full_access_source: None,
            routing: Routing::Classified { request_id: Uuid::new_v4(), intent: Intent::Decision },
        };
        state.chat_prompts.push(approval.clone());
        state.chat_appearances.extend([original, input]);
        state.chat_appearances.extend((0..PAGE).map(|_| row()));
        state.chat_appearances.push(quote);

        let mut changes = Changes::default();
        let BossResult::ChatPage { state: page, cursor, .. } = changes.page(&state, None, false)
        else {
            panic!("expected a chat page");
        };
        assert!(cursor.has_more);
        assert!(page.chat_appearances.iter().all(|row| row.event_id != approval.id));
        assert_eq!(page.chat_prompts, [approval.clone()]);

        let mut next = state.clone();
        next.revision += 1;
        next.chat_prompts[0].routing = Routing::Retry { message: "Unavailable".into() };
        changes.committed(&state, &next);
        let BossResult::ChatPage { state: delta, reset, .. } =
            changes.page(&next, Some(cursor), false)
        else {
            panic!("expected a chat delta");
        };
        assert!(!reset);
        assert!(delta.chat_appearances.is_empty());
        assert_eq!(delta.chat_prompts, next.chat_prompts);
    }

    #[test]
    fn boss_chat_pages_merge_inline_and_older_rows_and_reset_after_reload() {
        let service = BossService::disabled(Default::default());
        assert!(
            service
                .handle(
                    Some(Uuid::new_v4()),
                    BossOperation::GetChatPage { cursor: None }
                )
                .is_err()
        );
        let mut changes = Changes::default();
        let mut state = service.document();
        state.chat_appearances = (0..PAGE + 3).map(|_| row()).collect();
        state.chat_appearances[2].group_id = state.chat_appearances[3].group_id;
        let BossResult::ChatPage {
            cursor,
            state: page,
            reset,
            ..
        } = changes.page(&state, None, true)
        else {
            panic!()
        };
        assert!(reset && cursor.has_more);
        assert_eq!(page.chat_appearances, state.chat_appearances[2..]);
        let mut next = state.clone();
        next.revision += 1;
        let reply = row();
        let original = next.chat_appearances[4].id;
        next.chat_timeline
            .notices
            .insert(original, RequestNotice::Started);
        next.chat_appearances.insert(5, reply.clone());
        next.chat_appearances.insert(1, row());
        changes.committed(&state, &next);
        let BossResult::ChatPage {
            cursor,
            state: patch,
            positions,
            reset,
            ..
        } = changes.page(&next, Some(cursor), false)
        else {
            panic!()
        };
        assert!(!reset);
        assert_eq!(positions, [3]);
        assert_eq!(patch.chat_appearances, [reply]);
        assert_eq!(
            patch.chat_timeline.notices[&original],
            RequestNotice::Started
        );
        let BossResult::ChatPage {
            state: older,
            positions,
            reset,
            ..
        } = changes.page(&next, Some(cursor), true)
        else {
            panic!()
        };
        assert!(!reset);
        assert_eq!(positions, [0, 1, 2]);
        assert_eq!(older.chat_appearances, next.chat_appearances[..3]);
        assert!(matches!(
            Changes::default().page(&next, Some(cursor), false),
            BossResult::ChatPage { reset: true, .. }
        ));
        next.chat_timeline.generation += 1;
        next.chat_appearances.clear();
        assert!(matches!(
            changes.page(&next, Some(cursor), false),
            BossResult::ChatPage { reset: true, .. }
        ));
    }
}
