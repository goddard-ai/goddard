//! Human-message provenance and asynchronous instruction candidate detection.

use super::*;
use waku_protocol::instruction_pins::{
    InstructionPinOperation, InstructionPinSource, InstructionPinState,
};

const FEATURE: &str = "boss-instruction-pins";

impl WakuBackend {
    pub(super) fn instruction_pin_source(
        &self,
        session_id: Uuid,
        message_id: Uuid,
    ) -> anyhow::Result<InstructionPinSource> {
        anyhow::ensure!(self.boss.is_boss(session_id), "source must be a Boss chat");
        anyhow::ensure!(
            self.boss.chat_stream_contains(message_id),
            "source must still be visible in Boss Chat"
        );
        let message = self.boss.accepted_chat_submission(message_id)
            .ok_or_else(|| anyhow!("source must be an accepted human message"))?.message;
        Ok(InstructionPinSource {
            session_id,
            message_id,
            quote: crate::model::truncate_chars(&message.content, 8_000),
            quote_truncated: message.content.chars().count() > 8_000,
        })
    }

    pub(super) fn handle_instruction_pin(
        &self,
        caller: Option<Uuid>,
        action: InstructionPinOperation,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        anyhow::ensure!(
            caller.is_none_or(|id| self.boss.can_manage_instruction_pins(id)),
            "only the Boss chat or a human can manage instruction pins"
        );
        let project_id = match &action {
            InstructionPinOperation::Pin { project_id, .. }
            | InstructionPinOperation::Edit { project_id, .. }
            | InstructionPinOperation::Activate { project_id, .. } => *project_id,
            _ => None,
        };
        if let Some(project_id) = project_id {
            anyhow::ensure!(
                self.task_state
                    .lock()
                    .projects
                    .iter()
                    .any(|project| project.id == project_id),
                "instruction scope must name a registered project"
            );
        }
        self.boss.with_operation_lock(|| {
            let source = match &action {
                InstructionPinOperation::Pin {
                    source_session_id,
                    source_message_id,
                    ..
                } => match (source_session_id, source_message_id) {
                    (Some(session), Some(message)) => {
                        if let (Some(_), Some(source_project)) =
                            (caller, self.boss.instruction_source_project(*message))
                        {
                            anyhow::ensure!(
                                project_id == Some(source_project),
                                "ask the human to confirm a scope change for this project instruction"
                            );
                        }
                        Some(self.instruction_pin_source(*session, *message)?)
                    }
                    (None, None) if caller.is_none() => None,
                    _ => anyhow::bail!("provide both source-session and source-message"),
                },
                _ => None,
            };
            let pins = self
                .boss
                .instruction_pin_operation(caller, action, source)?;
            Ok(waku_protocol::boss::BossResult::InstructionPins { pins })
        })
    }

    /// `handle` holds the Boss operation guard for the whole chat command,
    /// so the mutation rides that serialization — re-locking the
    /// non-reentrant mutex on the same thread would wedge the session's
    /// runtime mailbox and every operation queued behind it.
    pub(super) fn capture_boss_instruction(
        &self,
        _operation: &parking_lot::MutexGuard<'_, ()>,
        session_id: Uuid,
        message_id: Uuid,
        prompt: &str,
    ) {
        let Ok(admission) = self.idle_shutdown.enter() else { return; };
        if self
            .boss
            .document()
            .instruction_pins
            .iter()
            .filter(|pin| pin.state == InstructionPinState::Candidate)
            .count()
            >= 32
        {
            return;
        }
        // This fallback cannot impose an obligation: a candidate requires
        // review and a retirement condition before it can become active.
        if waku_boss::instruction_pins::candidate_hint(prompt) {
            let result = self
                .instruction_pin_source(session_id, message_id)
                .and_then(|source| self.boss.capture_instruction_candidate(source));
            if let Err(error) = result {
                eprintln!("could not capture an instruction candidate: {error:#}");
            }
            return;
        }
        if self.resolved_eval().is_none() {
            return;
        }
        let settings = self.settings.clone();
        let secrets = self.inference_secrets.clone();
        let boss = self.boss.clone();
        let Ok(source) = self.instruction_pin_source(session_id, message_id) else { return };
        let prompt = crate::model::truncate_chars(prompt, 4_000);
        let _ = std::thread::Builder::new().name("boss-instruction-capture".into()).spawn(move || {
            let _admission = admission;
            let questions = std::collections::BTreeMap::from([("pin".into(), waku_protocol::eval::EvalQuestion::Noul {
                instructions: "Does the human message directly impose an ongoing user obligation or restriction that must remain visible over multiple future turns? Consider temporary holds and instructions with release conditions. Ordinary one-off tasks, questions, quoted material, pasted code, and annotations quoting someone else's proposal are not obligations. Only propose a review candidate; never infer that its condition is already satisfied.".into(), criteria: None,
            })]);
            let Ok(evaluation) = evaluate_with_feature(&settings, &secrets, serde_json::json!({"humanMessage": prompt}), questions, FEATURE, None) else { return; };
            if !matches!(evaluation.answers.get("pin"), Some(waku_protocol::eval::EvalAnswer::Noul { noul }) if noul.is_finite() && *noul >= 0.85) { return; }
            let result = boss.with_operation_lock(|| {
                // Clear keeps the receipt for retries, but closes candidate intake.
                if !boss.chat_stream_contains(message_id) { return Ok(()); }
                boss.capture_instruction_candidate(source)
            });
            if let Err(error) = result { eprintln!("could not capture an instruction candidate: {error:#}"); }
        });
    }
}
