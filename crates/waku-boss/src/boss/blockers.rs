//! Employee blocker state and its linked Boss Chat event.

use super::*;
use anyhow::{anyhow, bail};
use uuid::Uuid;
use waku_protocol::boss::{BossEmployee, BossState};

/// A blocker report is one bounded attention item, not an essay — long
/// context belongs in the transcript the finish report indexes.
const MAX_BLOCKER_CHARS: usize = 1_000;

impl BossService {
    pub fn set_employee_blocker_if_empty(
        &self,
        session_id: Uuid,
        blocker: String,
    ) -> anyhow::Result<()> {
        self.update(|state| {
            if let Some(employee) = state
                .employees
                .iter_mut()
                .find(|employee| employee.session_id == session_id)
                && employee.blocker.is_none()
            {
                employee.blocker = Some(blocker);
                employee.blocker_event_id = None;
            }
            Ok(())
        })
    }

    pub fn set_employee_blocker(&self, session_id: Uuid, blocker: String) -> anyhow::Result<()> {
        self.update(|state| {
            if let Some(employee) = state
                .employees
                .iter_mut()
                .find(|employee| employee.session_id == session_id)
            {
                employee.blocker = Some(blocker);
                employee.blocker_event_id = None;
            }
            Ok(())
        })
    }

    /// Drop a flagged blocker once fresh direction reaches the employee —
    /// a steer delivered mid-turn is the supervisor's answer, and the flag
    /// would otherwise linger until expiry. The flag check keeps a routine
    /// steer from paying `update`'s clone-and-diff.
    pub fn clear_employee_blocker(&self, session_id: Uuid) -> anyhow::Result<()> {
        let flagged = self
            .state
            .lock()
            .employees
            .iter()
            .any(|employee| employee.session_id == session_id && employee.blocker.is_some());
        if !flagged {
            return Ok(());
        }
        self.update(|state| {
            if let Some(employee) = state
                .employees
                .iter_mut()
                .find(|employee| employee.session_id == session_id)
            {
                employee.blocker = None;
                employee.blocker_event_id = None;
            }
            crate::boss_chat::reconcile_chat_employee(state, session_id)
        })
    }

    /// Record an employee's attention item. Raising the flag is what makes
    /// the finish report reach the supervisor — the daemon reads `blocker`
    /// back when the employee expires — and it also interrupts a live
    /// supervisor immediately. Only a live employee may flag its own job.
    pub fn report_blocker(&self, caller: Uuid, message: String) -> anyhow::Result<BossEmployee> {
        self.report_blocker_with_chat(caller, message, false)
            .map(|(employee, _)| employee)
    }

    pub fn report_blocker_with_chat(
        &self,
        caller: Uuid,
        message: String,
        publish_in_chat: bool,
    ) -> anyhow::Result<(BossEmployee, Option<Uuid>)> {
        self.require_active(caller)?;
        let message = message.trim().to_owned();
        if message.is_empty() {
            bail!("a blocker report needs a message");
        }
        if message.chars().count() > MAX_BLOCKER_CHARS {
            bail!("a blocker report exceeds {MAX_BLOCKER_CHARS} characters");
        }
        let viewport = self.live_chat_viewport();
        let mut flagged = None;
        let mut chat_event = None;
        self.update(|state| {
            let employee_index = state
                .employees
                .iter()
                .position(|entry| entry.session_id == caller && !entry.expired())
                .ok_or_else(|| anyhow!("only a live Boss employee can report a blocker"))?;
            let employee = &mut state.employees[employee_index];
            let repeated_event = employee
                .blocker_event_id
                .filter(|_| employee.blocker.as_deref() == Some(message.as_str()));
            employee.blocker = Some(message.clone());
            if publish_in_chat {
                use waku_protocol::boss_chat::EventContent;
                if let Some(previous) = repeated_event
                    .filter(|id| state.chat_events.iter().any(|event| event.id == *id))
                {
                    chat_event = Some(previous);
                } else {
                    let id = Uuid::now_v7();
                    if crate::boss_chat::record_employee_event(
                        state,
                        caller,
                        id,
                        waku_protocol::model::unix_time_millis(),
                        EventContent::Blocker {
                            text: message,
                            urgent: true,
                        },
                        viewport,
                    )? {
                        chat_event = Some(id);
                    }
                }
            }
            let employee = &mut state.employees[employee_index];
            employee.blocker_event_id = chat_event;
            flagged = Some(employee.clone());
            crate::boss_chat::reconcile_chat_employee(state, caller)
        })?;
        Ok((flagged.unwrap(), chat_event))
    }

    /// A delivered reply can resolve only the blocker it explicitly addresses.
    pub fn clear_chat_blocker_after_reply(
        &self,
        reply_id: Uuid,
        employee_id: Uuid,
    ) -> anyhow::Result<()> {
        let target = |state: &BossState| {
            state
                .chat_prompts
                .iter()
                .find(|prompt| prompt.id == reply_id)?
                .reply_to
        };
        // Ordinary employee prompts have no reply target.
        if target(&self.state.lock()).is_none() {
            return Ok(());
        }
        self.update(|state| {
            let Some(blocker_id) = target(state) else {
                return Ok(());
            };
            if let Some(employee) = state.employees.iter_mut().find(|employee| {
                employee.session_id == employee_id
                    && !employee.expired()
                    && employee.blocker_event_id == Some(blocker_id)
            }) {
                employee.blocker = None;
                employee.blocker_event_id = None;
                crate::boss_chat::reconcile_chat_employee(state, employee_id)?;
            }
            Ok(())
        })
    }

    pub fn direct_chat_blocker(&self, employee: Uuid, text: &str) -> Option<Uuid> {
        let state = self.state.lock();
        let id = state
            .employees
            .iter()
            .chain(state.retired_employees.iter())
            .find(|entry| entry.session_id == employee && entry.blocker.as_deref() == Some(text))?
            .blocker_event_id?;
        state
            .chat_events
            .iter()
            .any(|event| event.id == id)
            .then_some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use waku_protocol::boss::BossIdentity;
    use waku_protocol::boss::EmployeeGoal;
    use waku_protocol::boss::EmployeeLifecycle;
    use waku_protocol::boss::PersonaPermissions;

    #[test]
    fn report_blocker_flags_the_employee_and_clears_on_resurrect() {
        let root = std::env::temp_dir().join(format!("boss-blocker-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let employee = service
            .prepare_employee(
                boss,
                Some(service.document().personas[0].id),
                "Review".into(),
                None,
                false,
                EmployeeGoal::Errand,
                None,
            )
            .unwrap();
        let session_id = employee.session_id;
        service
            .update(|state| {
                state.employees.push(employee.clone());
                Ok(())
            })
            .unwrap();
        // Only a live employee flags its own job, with a bounded message.
        let prompt_id = Uuid::new_v4();
        service
            .seed_chat_request(
                waku_protocol::boss_chat::Prompt {
                    id: prompt_id,
                    text: "Review the change".into(),
                    submitted_at: 1,
                    project_id: None,
                    reply_to: None,
                    reply_appearance: None,
                    reply_excerpt: None,
                    full_access_source: None,
                    routing: waku_protocol::boss_chat::Routing::Pending,
                },
                boss,
            )
            .unwrap();
        service
            .update(|state| {
                crate::boss_chat::attach_employee(state, Some(prompt_id), &employee);
                Ok(())
            })
            .unwrap();
        let (_, first) = service
            .report_blocker_with_chat(session_id, "Need a decision".into(), true)
            .unwrap();
        let (_, duplicate) = service
            .report_blocker_with_chat(session_id, "Need a decision".into(), true)
            .unwrap();
        assert!(first.is_some());
        assert_eq!(first, duplicate);
        assert_eq!(
            service.direct_chat_blocker(session_id, "Need a decision"),
            first
        );
        assert_eq!(service.document().chat_events.len(), 1);

        // A non-chat blocker with identical wording has no claim on the old event.
        service
            .report_blocker(session_id, "Need a decision".into())
            .unwrap();
        assert_eq!(
            service.direct_chat_blocker(session_id, "Need a decision"),
            None
        );
        let (_, republished) = service
            .report_blocker_with_chat(session_id, "Need a decision".into(), true)
            .unwrap();
        assert!(republished.is_some());
        assert_ne!(republished, first);

        assert!(service.report_blocker(boss, "self".into()).is_err());
        assert!(service.report_blocker(session_id, "   ".into()).is_err());
        assert!(
            service
                .report_blocker(session_id, "x".repeat(MAX_BLOCKER_CHARS + 1))
                .is_err()
        );
        let flagged = service
            .report_blocker(session_id, " needs an approval ".into())
            .unwrap();
        assert_eq!(flagged.blocker.as_deref(), Some("needs an approval"));
        // Reports land with a live supervisor employee and escalate to the
        // boss session once that supervisor expires.
        let supervisor_id = Uuid::new_v4();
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
                    session_id: supervisor_id,
                    supervisor_id: boss,
                    identity: BossIdentity {
                        id: supervisor_id,
                        name: "Super".into(),
                        avatar_seed: supervisor_id.to_string(),
                        avatar_style: Default::default(),
                    },
                    job_title: "Super".into(),
                    persona_id: state.personas[0].id,
                    work_goal: EmployeeGoal::Errand,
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
                state
                    .employees
                    .iter_mut()
                    .find(|entry| entry.session_id == session_id)
                    .unwrap()
                    .supervisor_id = supervisor_id;
                Ok(())
            })
            .unwrap();
        let flagged = service.employee(session_id).unwrap();
        assert_eq!(service.report_target(&flagged), Some(supervisor_id));
        service.expire(supervisor_id).unwrap();
        assert_eq!(service.report_target(&flagged), Some(boss));
        // A steer delivered mid-turn answers the flag in place — the record
        // clears without a resurrection, and clearing an unflagged or
        // unmanaged session is a no-op.
        service.clear_employee_blocker(session_id).unwrap();
        assert_eq!(service.employee(session_id).unwrap().blocker, None);
        service.clear_employee_blocker(Uuid::new_v4()).unwrap();
        service
            .report_blocker(session_id, "still waiting".into())
            .unwrap();
        // Resurrection hands the employee a fresh job — the old flag goes
        // with the job that raised it.
        service.expire(session_id).unwrap();
        assert!(
            service
                .report_blocker(session_id, "too late".into())
                .is_err()
        );
        assert!(service.resurrect(session_id).unwrap());
        assert_eq!(service.employee(session_id).unwrap().blocker, None);
        fs::remove_dir_all(root).unwrap();
    }
}
