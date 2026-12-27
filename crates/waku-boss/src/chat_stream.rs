//! The Boss commit owns both the immutable facts and the reading-order index.
use anyhow::{Context, ensure};
use rusqlite::{Transaction, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
use waku_protocol::{
    boss::BossState,
    boss_chat::{AnswerIntent, Appearance, Event, EventContent, Prompt, RequestNotice, Timeline},
    model::Message,
};

pub(super) const SCHEMA: &str = include_str!("../../../db/migrations/0045_boss_chat_stream.sql");

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
enum Fact {
    Submitted(Box<(Prompt, Message)>),
    Published(Event),
    Card(Box<Message>),
    Labeled(Uuid, AnswerIntent),
    Notice(Uuid, Uuid, RequestNotice),
    Placed(usize, Appearance),
    Cleared(Box<Message>),
}

#[derive(Default, PartialEq)]
pub(super) struct Keys {
    generation: u64,
    facts: BTreeSet<(&'static str, Uuid)>,
    positions: BTreeMap<Uuid, usize>,
}

#[derive(Default)]
pub(super) struct Delta {
    facts: Vec<(&'static str, Uuid, String)>,
    positions: Vec<(Uuid, usize, String)>,
    clear: bool,
}

impl Keys {
    // Compute the diff outside the SQLite write lock. A new position for an
    // existing row updates only the index, never its original placement.
    pub(super) fn prepare(
        state: &BossState,
        previous: Option<&Self>,
    ) -> anyhow::Result<(Self, Delta)> {
        let initial = Keys::default();
        let old = previous.unwrap_or(&initial);
        let timeline = &state.chat_timeline;
        let mut keys = Self {
            generation: timeline.generation,
            ..Self::default()
        };
        let mut delta = Delta {
            clear: timeline.generation != old.generation,
            ..Delta::default()
        };
        let mut add = |kind, id, fact: &dyn Fn() -> Fact| -> anyhow::Result<()> {
            ensure!(keys.facts.insert((kind, id)), "duplicate Boss Chat fact");
            if previous.is_some() && !old.facts.contains(&(kind, id)) {
                delta
                    .facts
                    .push((kind, id, serde_json::to_string(&fact())?));
            }
            Ok(())
        };
        if let Some(message) = &timeline.cleared {
            add("cleared", message.id, &|| {
                Fact::Cleared(Box::new(message.clone()))
            })?;
        }
        for prompt in &state.chat_prompts {
            let Some(message) = timeline.messages.get(&prompt.id) else {
                continue;
            };
            add("submitted", prompt.id, &|| {
                Fact::Submitted(Box::new((prompt.clone(), message.clone())))
            })?;
            if let Some(&notice) = timeline.notices.get(&prompt.id) {
                let request = prompt
                    .routing
                    .request_id()
                    .context("unbound Boss Chat notice")?;
                let kind = match notice {
                    RequestNotice::Started => "requestStarted",
                    RequestNotice::Resumed => "requestResumed",
                    RequestNotice::Updated => "requestUpdated",
                };
                add(kind, prompt.id, &|| {
                    Fact::Notice(prompt.id, request, notice)
                })?;
            }
        }
        for message in timeline
            .messages
            .values()
            .filter(|message| message.notice.is_some())
        {
            add("card", message.id, &|| {
                Fact::Card(Box::new(message.clone()))
            })?;
        }
        for event in &state.chat_events {
            if !timeline.events.contains(&event.id) {
                continue;
            }
            add("published", event.id, &|| Fact::Published(event.clone()))?;
            if let EventContent::Answer {
                intent: Some(intent),
                ..
            } = event.content
            {
                add("labeled", event.id, &|| Fact::Labeled(event.id, intent))?;
            }
        }
        for (position, row) in state.chat_appearances.iter().enumerate() {
            add("placed", row.id, &|| Fact::Placed(position, row.clone()))?;
            keys.positions.insert(row.id, position);
            if previous.is_some() && old.positions.get(&row.id) != Some(&position) {
                delta
                    .positions
                    .push((row.id, position, serde_json::to_string(row)?));
            }
        }
        Ok((keys, delta))
    }
}

impl Delta {
    pub(super) fn write(&self, tx: &Transaction<'_>, state: &BossState) -> anyhow::Result<()> {
        let boss = format!("conversation:{}", state.identity.id);
        if self.clear {
            tx.execute(
                "DELETE FROM boss_chat_appearances WHERE boss_id=?1",
                [&boss],
            )?;
        }
        for (kind, id, data) in &self.facts {
            tx.execute("INSERT INTO boss_chat_events(boss_id,generation,kind,subject_id,data) VALUES(?1,?2,?3,?4,?5)",
                params![boss, state.chat_timeline.generation, kind, id.to_string(), data])?;
        }
        for (id, position, data) in &self.positions {
            tx.execute("INSERT INTO boss_chat_appearances(boss_id,id,position,data) VALUES(?1,?2,?3,?4)
                ON CONFLICT(boss_id,id) DO UPDATE SET position=excluded.position,data=excluded.data",
                params![boss, id.to_string(), position, data])?;
        }
        Ok(())
    }
}

pub(super) fn load(tx: &Transaction<'_>, state: &mut BossState) -> anyhow::Result<Keys> {
    let boss = format!("conversation:{}", state.identity.id);
    let generation = tx.query_row(
        "SELECT coalesce(max(generation),0) FROM boss_chat_events WHERE boss_id=?1",
        [&boss],
        |row| row.get::<_, u64>(0),
    )?;
    let mut timeline = Timeline {
        generation,
        ..Default::default()
    };
    if generation > 0 {
        let mut cards = tx.prepare(
            "SELECT subject_id FROM boss_chat_events
             WHERE boss_id=?1 AND kind='card' AND generation<?2",
        )?;
        let ids = std::sync::Arc::make_mut(&mut timeline.cleared_card_ids);
        for id in cards.query_map(params![boss, generation], |row| row.get::<_, String>(0))? {
            ids.insert(Uuid::parse_str(&id?)?);
        }
    }
    let mut prompts: BTreeMap<_, _> = state.chat_prompts.iter_mut().map(|p| (p.id, p)).collect();
    let mut events: BTreeMap<_, _> = state.chat_events.iter_mut().map(|e| (e.id, e)).collect();
    let mut placements = Vec::new();
    let mut query = tx.prepare(
        "SELECT data FROM boss_chat_events WHERE boss_id=?1 AND generation=?2 ORDER BY seq",
    )?;
    for row in query.query_map(params![boss, generation], |r| r.get::<_, String>(0))? {
        match serde_json::from_str::<Fact>(&row?)? {
            Fact::Submitted(pair) => {
                let (mut prompt, message) = *pair;
                ensure!(prompt.id == message.id, "invalid Boss Chat submission");
                let current = prompts
                    .get_mut(&prompt.id)
                    .context("missing Boss routing record")?;
                prompt.routing = current.routing.clone();
                timeline.messages.insert(prompt.id, message);
                **current = prompt;
            }
            Fact::Card(message) => {
                timeline.messages.insert(message.id, *message);
            }
            Fact::Published(event) => {
                timeline.events.insert(event.id);
                let current = events
                    .get_mut(&event.id)
                    .context("missing Boss event receipt")?;
                **current = event;
            }
            Fact::Labeled(id, label) => {
                if let Some(event) = events.get_mut(&id)
                    && let EventContent::Answer { intent, .. } = &mut event.content
                {
                    *intent = Some(label);
                }
            }
            Fact::Notice(id, _, notice) => {
                timeline.notices.insert(id, notice);
            }
            Fact::Cleared(message) => timeline.cleared = Some(*message),
            Fact::Placed(position, row) => placements.push((position, row)),
        }
    }
    state.chat_timeline = timeline;
    let ids: BTreeSet<_> = placements.iter().map(|(_, row)| row.id).collect();
    state.chat_appearances.clear();
    if ids.is_empty() {
        state.chat_read_position = None;
    }
    let mut stmt = tx.prepare(
        "SELECT position,data FROM boss_chat_appearances WHERE boss_id=?1 ORDER BY position",
    )?;
    let mut indexed = Vec::new();
    for entry in stmt.query_map([&boss], |r| {
        Ok((r.get::<_, usize>(0)?, r.get::<_, String>(1)?))
    })? {
        let (position, data) = entry?;
        indexed.push((position, serde_json::from_str::<Appearance>(&data)?));
    }
    let valid = indexed.len() == ids.len()
        && indexed.iter().enumerate().all(|(i, (pos, row))| {
            *pos <= state.chat_appearances.len() + i
                && ids.contains(&row.id)
                && (i == 0 || indexed[i - 1].0 < *pos)
        });
    if valid {
        for (position, row) in indexed {
            state.chat_appearances.insert(position, row);
        }
    } else {
        // Rebuild only from committed placement decisions. No viewport,
        // coordinator dispatch, or notification is involved.
        for (position, row) in placements {
            ensure!(
                position <= state.chat_appearances.len(),
                "invalid Boss Chat placement"
            );
            state.chat_appearances.insert(position, row);
        }
        tx.execute(
            "DELETE FROM boss_chat_appearances WHERE boss_id=?1",
            [&boss],
        )?;
        for (position, row) in state
            .chat_appearances
            .iter()
            .enumerate()
            .filter(|(_, r)| ids.contains(&r.id))
        {
            tx.execute(
                "INSERT INTO boss_chat_appearances(boss_id,id,position,data) VALUES(?1,?2,?3,?4)",
                params![
                    boss,
                    row.id.to_string(),
                    position,
                    serde_json::to_string(row)?
                ],
            )?;
        }
    }
    Ok(Keys::prepare(state, None)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BossService;
    use rusqlite::Connection;
    use waku_protocol::{
        boss_chat::{Intent, Routing},
        model::MessageRole,
    };

    #[test]
    fn boss_chat_stream_commits_once_and_survives_index_loss_and_clear() {
        let id = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-stream-{id}"));
        let path = root.join("boss.sqlite");
        let open = || BossService::open_database(root.clone(), path.clone()).unwrap();
        let service = open();
        let source = Uuid::new_v4();
        service.set_session_id(source).unwrap();
        let prompt = Prompt {
            id,
            text: "Review this".into(),
            submitted_at: 10,
            reply_to: None,
            reply_appearance: None,
            reply_excerpt: None,
            full_access_source: None,
            project_id: None,
            routing: Routing::Pending,
        };
        let mut message = Message::new(MessageRole::User, &prompt.text);
        message.id = id;
        message.display_content = Some("Review **this**".into());
        let db = Connection::open(&path).unwrap();
        let count = || {
            db.query_row("SELECT count(*) FROM boss_chat_events", [], |r| {
                r.get::<_, usize>(0)
            })
            .unwrap()
        };
        // A failure after inserting the prompt must roll back both storage paths.
        db.execute_batch(
            "CREATE TRIGGER reject_placement BEFORE INSERT ON boss_chat_appearances
            BEGIN SELECT RAISE(ABORT, 'test'); END;",
        )
        .unwrap();
        assert!(
            service
                .accept_chat_submission(prompt.clone(), source, message.clone())
                .is_err()
        );
        assert_eq!(count(), 0);
        assert!(service.document().chat_prompts.is_empty());
        db.execute_batch("DROP TRIGGER reject_placement").unwrap();
        for _ in 0..2 {
            service
                .accept_chat_submission(prompt.clone(), source, message.clone())
                .unwrap();
        }
        service
            .route_chat_prompt(
                id,
                Routing::Classified {
                    request_id: id,
                    intent: Intent::Request,
                },
            )
            .unwrap();
        service
            .bind_chat_coordinator_with_turn(id, Uuid::new_v4(), Some(id), None)
            .unwrap();
        assert_eq!(count(), 3);
        drop(service);
        db.execute("DELETE FROM boss_chat_appearances", []).unwrap();
        let service = open();
        let state = service.document();
        assert!(state.chat_submissions.is_empty());
        assert_eq!(
            state.chat_timeline.messages[&id].display_content,
            message.display_content
        );
        assert_eq!(state.chat_timeline.notices[&id], RequestNotice::Started);
        assert_eq!(state.chat_appearances[0].id, id);
        assert_eq!(count(), 3);
        let mut card = Message::new(MessageRole::System, "Done");
        card.notice = Some(waku_protocol::model::TranscriptNotice::BossOutcomeCompleted {
            outcome: Uuid::new_v4(),
        });
        service.record_chat_card(source, &card).unwrap();
        assert_eq!(count(), 5);
        service.clear_chat().unwrap();
        service.record_chat_card(source, &card).unwrap();
        assert!(service.chat_event_has_no_appearance(card.id));
        drop(service);
        let service = open();
        service
            .accept_chat_submission(prompt, source, message)
            .unwrap();
        service.record_chat_card(source, &card).unwrap();
        let state = service.document();
        assert!(service.chat_event_has_no_appearance(card.id));
        assert_eq!(count(), 6);
        assert!(state.chat_appearances.is_empty());
        assert!(state.chat_timeline.messages.is_empty());
        assert!(state.chat_timeline.notices.is_empty());
        assert!(state.chat_timeline.cleared.is_some());
        assert_eq!(state.session_id, Some(source));
        drop(service);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}
