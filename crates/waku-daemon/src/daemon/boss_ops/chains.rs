//! Chain preflight and the locked authorization recheck before mutation.

use super::*;
use waku_protocol::boss::BossResult;

impl WakuBackend {
    pub(super) fn handle_boss_chain(
        &self,
        caller: Option<Uuid>,
        action: waku_protocol::chains::ChainOperation,
    ) -> anyhow::Result<BossResult> {
        use waku_protocol::chains::{ChainControl, ChainOperation};
        if let ChainOperation::Control {
            chain_id,
            expected_revision,
            ..
        } = &action
        {
            let document = self.boss.document();
            let chain = document
                .chains
                .iter()
                .find(|chain| chain.id == *chain_id)
                .ok_or_else(|| anyhow!("unknown chain"))?;
            anyhow::ensure!(chain.revision == *expected_revision, "stale chain revision");
        }
        let resume = if let ChainOperation::Control {
            chain_id,
            control: ChainControl::Resume,
            ..
        } = &action
        {
            self.chain_resume_verification(*chain_id)?
        } else {
            None
        };
        // A symbolic retry source resolves against live Git state
        // now — outside the operation lock like the other Git
        // checks — so the durable attempt base stays a commit id.
        let mut action = action;
        if let ChainOperation::Control {
            chain_id,
            control: ChainControl::Retry,
            source_revision: Some(source),
            ..
        } = &mut action
        {
            *source = waku_protocol::chains::ChainBaseSource::Bare(
                self.chain_retry_base(*chain_id, source)?,
            );
        }
        let result = self.boss.with_operation_lock(|| {
            anyhow::ensure!(
                matches!(action, ChainOperation::RecordResult { .. })
                    || caller.is_none_or(|id| self.boss.has_boss_authority(id)),
                "only the boss or a human can inspect or control chains"
            );
            let existing_request = match &action {
                ChainOperation::Create { request_id, .. } => self
                    .boss
                    .document()
                    .chains
                    .iter()
                    .any(|chain| chain.request_id == *request_id),
                _ => false,
            };
            let projects = self.task_state.lock().projects.clone();
            // Keep the submitted definition untouched for replay comparison.
            // Only the preflight copy and durable execution steps are canonicalized.
            let mut project_bindings = Vec::new();
            if !existing_request {
                let document = self.boss.document();
                let steps = match &action {
                    ChainOperation::Create { definition, .. } => {
                        let mut steps = definition.steps.clone();
                        for (index, step) in steps.iter_mut().enumerate() {
                            step.resolve_project(&projects, index)?;
                        }
                        steps
                    }
                    ChainOperation::Revise { chain_id, step, definition,
                        expected_revision, expected_definition_version } => {
                        let chain = document.chains.iter().find(|chain| chain.id == *chain_id)
                            .ok_or_else(|| anyhow!("unknown chain"))?;
                        anyhow::ensure!(chain.revision == *expected_revision && chain.definition_version == *expected_definition_version,
                            "stale chain revision or definition");
                        let mut steps: Vec<_> = chain.steps.iter().map(|stored| stored.definition.clone()).collect();
                        let target = steps.get_mut(*step).ok_or_else(|| anyhow!("unknown chain step"))?;
                        let mut replacement = definition.clone();
                        replacement.resolve_project(&projects, *step)?;
                        *target = replacement;
                        steps
                    }
                    _ => vec![],
                };
                for (index, step) in steps.iter().enumerate() {
                    let project = projects.iter().find(|project| project.id == step.project_id)
                        .ok_or_else(|| anyhow!("project_unavailable: Step {}: accepted project {} is no longer registered; restore its registration or explicitly revise the chain", index + 1, step.project_id))?;
                    anyhow::ensure!(project.path.is_dir(), "project_unavailable: Step {}: project '{}' (ID {}) root '{}' is unavailable; restore its directory before retrying", index + 1, project.name, project.id, project.path.display());
                    if !step.resources.is_empty() {
                        self.resource_broker()?.validate_set(&step.resources)?;
                    }
                    anyhow::ensure!(
                        !step.model.trim().is_empty()
                            && step.model == step.model.trim()
                            && !matches!(step.model.as_str(), "auto" | "default"),
                        "chain model must be a concrete, normalized selection"
                    );
                    let selection = AgentCreateSelection {
                        provider: Some(step.provider),
                        model: Some(step.model.clone()),
                        reasoning_effort: step.reasoning_effort.clone(),
                        title: None,
                        service_tier: None,
                        context_window: None,
                    };
                    self.resolve_agent_task_selection(
                        None,
                        &selection,
                        &project.path,
                        &step.prompt,
                        true,
                    )?;
                    // A full commit id is verified at intake.
                    // Refs and chain-resolved bases resolve at the
                    // step's admission instead — a ref may not even
                    // exist until an earlier step lands it.
                    if let Some(waku_protocol::chains::ChainBaseSource::Bare(revision)) =
                        &step.base_revision
                        && (revision.len() == 40 || revision.len() == 64)
                        && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
                    {
                        let output = std::process::Command::new("git")
                            .arg("-C")
                            .arg(&project.path)
                            .args(["rev-parse", "--verify", "--end-of-options"])
                            .arg(format!("{revision}^{{commit}}"))
                            .output()
                            .context("check chain source revision")?;
                        anyhow::ensure!(
                            output.status.success(),
                            "chain source revision is unavailable"
                        );
                    }
                }
                self.validate_chain_projects(&steps.iter().collect::<Vec<_>>())?;
                project_bindings = steps.iter().map(|step| step.project_id).collect();
            }
            let is_result = matches!(action, ChainOperation::RecordResult { .. });
            let retry = if let ChainOperation::Control {
                chain_id, expected_revision, control: ChainControl::Retry,
                source_revision: Some(waku_protocol::chains::ChainBaseSource::Bare(revision)),
            } = &action {
                let document = self.boss.document();
                let chain = document.chains.iter().find(|chain| chain.id == *chain_id)
                    .ok_or_else(|| anyhow!("unknown chain"))?;
                anyhow::ensure!(chain.revision == *expected_revision, "stale chain revision");
                self.chain_retry_verification(*chain_id, revision)?
            } else { None };
            self.boss.chain_operation_with_retry_preflight(caller, action, Some(&project_bindings), resume, retry)?;
            if is_result {
                Ok(BossResult::Saved)
            } else {
                Ok(BossResult::State {
                    state: self.boss.document(),
                })
            }
        })?;
        // Accepted transitions carry host effects: admission for
        // waiting steps, employee stops for pause/cancel, and the
        // quiet routing owed. Outside the operation lock so a
        // git check or summon never serializes boss writes.
        self.drive_chains();
        match result {
            // The caller reads actual lifecycle state — admission
            // the drive just produced is part of it.
            BossResult::State { .. } => Ok(BossResult::State {
                state: self.boss.document(),
            }),
            other => Ok(other),
        }
    }
}
