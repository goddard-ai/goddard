//! Durable mutations shared by Boss Chat routing and result producers.

use anyhow::{Context, ensure};
use uuid::Uuid;
use waku_protocol::boss_chat::{Event, Prompt, Request, RequestStatus, Routing};

use crate::BossService;

impl BossService {
    /// Record the prompt and reserve a request identity before evaluating it.
    pub fn register_chat_prompt(&self, prompt: Prompt) -> anyhow::Result<()> {
        self.update(|state| {
            if let Some(existing) = state.chat_prompts.iter().find(|row| row.id == prompt.id) {
                ensure!(
                    existing.text == prompt.text
                        && existing.project_id == prompt.project_id
                        && existing.reply_to == prompt.reply_to
                        && existing.reply_appearance == prompt.reply_appearance,
                    "Boss Chat submission ID already belongs to a different prompt"
                );
                return Ok(());
            }
            ensure!(
                prompt.routing == Routing::Pending,
                "new prompt must be pending"
            );
            ensure!(!prompt.text.trim().is_empty(), "prompt cannot be empty");
            state.chat_requests.push(Request {
                id: prompt.id,
                project_id: prompt.project_id,
                version: 0,
                status: RequestStatus::Received,
                boss_sessions: Vec::new(),
                employees: Vec::new(),
            });
            state.chat_prompts.push(prompt);
            Ok(())
        })
    }

    /// Apply a routing result once. A timeout can be replaced by a later result.
    pub fn route_chat_prompt(&self, id: Uuid, routing: Routing) -> anyhow::Result<()> {
        self.update(|state| {
            let index = state
                .chat_prompts
                .iter()
                .position(|row| row.id == id)
                .context("unknown Boss Chat prompt")?;
            let prompt = &state.chat_prompts[index];
            if prompt.routing == routing {
                return Ok(());
            }
            ensure!(
                !matches!(prompt.routing, Routing::Routed { .. }),
                "prompt already routed"
            );
            if let Routing::Routed { request_id } = routing {
                ensure!(
                    state.chat_requests.iter().any(|row| row.id == request_id),
                    "unknown routing target"
                );
                if request_id != id {
                    let provisional = state
                        .chat_requests
                        .iter()
                        .find(|row| row.id == id)
                        .context("missing provisional request")?;
                    ensure!(
                        provisional.status == RequestStatus::Received && provisional.version == 0,
                        "provisional request has already changed"
                    );
                    ensure!(
                        !state.chat_prompts.iter().any(|row| {
                            matches!(row.routing, Routing::Routed { request_id } if request_id == id)
                        }) && !state.chat_events.iter().any(|row| row.request_id == id),
                        "provisional request already has related work"
                    );
                    state.chat_requests.retain(|row| row.id != id);
                }
            }
            state.chat_prompts[index].routing = routing;
            Ok(())
        })
    }

    pub fn transition_chat_request(
        &self,
        id: Uuid,
        expected_version: u64,
        status: RequestStatus,
    ) -> anyhow::Result<()> {
        self.update(|state| {
            let request = state
                .chat_requests
                .iter_mut()
                .find(|row| row.id == id)
                .context("unknown Boss Chat request")?;
            ensure!(request.version == expected_version, "stale request version");
            use RequestStatus::*;
            ensure!(
                matches!(
                    (request.status, status),
                    (Received, Active | Blocked | Failed | Cancelled)
                        | (Active, Blocked | Completed | Failed | Cancelled)
                        | (Blocked, Active | Completed | Failed | Cancelled)
                ),
                "invalid Boss Chat request transition"
            );
            request.version = request
                .version
                .checked_add(1)
                .context("request version exhausted")?;
            request.status = status;
            Ok(())
        })
    }

    pub fn record_chat_event(&self, event: Event) -> anyhow::Result<()> {
        self.update(|state| {
            if let Some(existing) = state.chat_events.iter().find(|row| row.id == event.id) {
                ensure!(existing == &event, "Boss Chat event ID already used");
                return Ok(());
            }
            ensure!(
                state
                    .chat_requests
                    .iter()
                    .any(|row| row.id == event.request_id),
                "unknown event request"
            );
            if let Some(parent_id) = event.parent_id {
                ensure!(
                    state.chat_events.iter().any(|row| row.id == parent_id)
                        || state.chat_prompts.iter().any(|row| row.id == parent_id),
                    "unknown parent event"
                );
            }
            state.chat_events.push(event);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use waku_protocol::boss_chat::EventContent;

    #[test]
    fn boss_chat_retry_and_cancel_survive_reopen() {
        let id = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-{id}"));
        let prompt = Prompt {
            id,
            text: "Check the test results".into(),
            submitted_at: 42,
            project_id: None,
            reply_to: None,
            reply_appearance: None,
            routing: Routing::Pending,
        };
        let service = BossService::open_database(root.clone(), root.join("boss.sqlite")).unwrap();
        service.register_chat_prompt(prompt.clone()).unwrap();
        service
            .route_chat_prompt(
                id,
                Routing::Retry {
                    message: "Timed out".into(),
                },
            )
            .unwrap();
        service
            .transition_chat_request(id, 0, RequestStatus::Cancelled)
            .unwrap();
        let event = Event {
            id: Uuid::new_v4(),
            request_id: id,
            created_at: 43,
            parent_id: Some(id),
            project_id: None,
            task_id: None,
            outcome_id: None,
            content: EventContent::Outcome {
                text: "Cancelled".into(),
            },
        };
        service.record_chat_event(event.clone()).unwrap();
        drop(service);

        let service = BossService::open_database(root.clone(), root.join("boss.sqlite")).unwrap();
        service.register_chat_prompt(prompt).unwrap();
        service.record_chat_event(event.clone()).unwrap();
        assert!(
            service
                .transition_chat_request(id, 0, RequestStatus::Active)
                .is_err()
        );
        assert!(
            service
                .transition_chat_request(id, 1, RequestStatus::Active)
                .is_err()
        );
        let state = service.document();
        assert_eq!(state.chat_requests.len(), 1);
        assert_eq!(state.chat_prompts.len(), 1);
        assert!(matches!(
            state.chat_prompts[0].routing,
            Routing::Retry { .. }
        ));
        assert_eq!(state.chat_requests[0].status, RequestStatus::Cancelled);
        assert_eq!(state.chat_events, vec![event]);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }
}
