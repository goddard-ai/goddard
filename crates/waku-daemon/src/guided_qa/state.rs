use super::*;
use manifest::{ChangedPaths, same_batch};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const UNDO_MS: i64 = 3_000;

#[derive(Deserialize, Serialize)]
pub(super) struct Record {
    pub identity: ReviewIdentity,
    pub candidate: Candidate,
    pub generation: u64,
    pub last_request: Option<ReviewRequest>,
    checks: Vec<Entry>,
    attempt: Option<Attempt>,
    retired_attempts: Vec<Attempt>,
    provisional: Option<Provisional>,
    delivery: Option<ReportDelivery>,
    failed_deliveries: Vec<Uuid>,
    reports: Vec<Repair>,
    verdict_history: Vec<ArchivedPass>,
    previous_revisions: Vec<ReviewedRevision>,
    pub(super) verified_epoch: Option<Uuid>,
    pub(super) promotion: Option<PromotionClaim>,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    definition: CheckDefinition,
    decision: Decision,
}

#[derive(Clone, Deserialize, Serialize)]
enum Decision {
    Ready,
    Retest(RetestReason),
    Deferred(Option<String>),
    SetupBlocked { attempt: AttemptKey, reason: String },
    Repair(Repair),
    Passed(Pass),
}

#[derive(Deserialize, Serialize)]
struct Provisional {
    attempt: Attempt,
    pass: Pass,
    expires_at_ms: i64,
}

impl Record {
    pub fn new(identity: ReviewIdentity, prepared: PreparedReview, epoch: Uuid) -> Self {
        Self {
            identity,
            candidate: prepared.candidate,
            generation: 0,
            last_request: None,
            checks: entries(prepared.checks),
            attempt: None,
            retired_attempts: Vec::new(),
            provisional: None,
            delivery: None,
            failed_deliveries: Vec::new(),
            reports: Vec::new(),
            verdict_history: Vec::new(),
            previous_revisions: Vec::new(),
            verified_epoch: Some(epoch),
            promotion: None,
        }
    }

    pub fn reconcile(&mut self, now: i64, epoch: Uuid) -> anyhow::Result<bool> {
        let mut changed = false;
        if self
            .verified_epoch
            .is_some_and(|verified| verified != epoch)
        {
            self.invalidate_context();
            changed = true;
        }
        if self
            .provisional
            .as_ref()
            .is_some_and(|pass| now >= pass.expires_at_ms || now < pass.pass.decided_at_ms)
            && let Some(provisional) = self.provisional.take()
        {
            self.entry_mut(&provisional.attempt.key.check)?.decision =
                Decision::Passed(provisional.pass);
            self.retired_attempts.push(provisional.attempt);
            changed = true;
        }
        if let Some(attempt) = self.attempt.as_mut() {
            if attempt
                .ready
                .as_ref()
                .is_some_and(|receipt| now >= receipt.expires_at_ms)
            {
                attempt.ready = None;
                attempt.guidance = None;
                attempt.phase = AttemptPhase::Paused;
                changed = true;
            } else if attempt
                .guidance
                .as_ref()
                .is_some_and(|lease| now >= lease.expires_at_ms)
            {
                attempt.guidance = None;
                changed = true;
            }
        }
        Ok(changed)
    }

    pub fn snapshot(&self, epoch: Uuid) -> ReviewSnapshot {
        let checks = self.check_snapshots();
        let mut promotion_blockers = Vec::new();
        if self.verified_epoch != Some(epoch) {
            promotion_blockers.push(ReviewBlocker::VerifyCheckout);
        }
        if self.attempt.is_some() {
            promotion_blockers.push(ReviewBlocker::ActiveAttempt);
        }
        if self.provisional.is_some() {
            promotion_blockers.push(ReviewBlocker::UndoPending);
        }
        if self.delivery.is_some() {
            promotion_blockers.push(ReviewBlocker::ReportDeliveryPending);
        }
        if let Some(promotion) = &self.promotion {
            promotion_blockers.push(if promotion.delivered {
                ReviewBlocker::AlreadyDelivered
            } else {
                ReviewBlocker::PromotionPending
            });
        }
        let ids: Vec<_> = checks
            .iter()
            .filter_map(|check| {
                (!matches!(check.status, CheckStatus::Passed { .. }))
                    .then(|| check.definition.key.id.clone())
            })
            .collect();
        if !ids.is_empty() {
            promotion_blockers.push(ReviewBlocker::RequiredChecks { ids });
        }
        ReviewSnapshot {
            identity: self.identity.clone(),
            candidate: self.candidate.clone(),
            generation: self.generation,
            checks,
            attempt: self.attempt.clone(),
            report_delivery: self.delivery.clone(),
            reports: self.reports.clone(),
            verdict_history: self.verdict_history.clone(),
            previous_revisions: self.previous_revisions.clone(),
            promotion: self.promotion.clone(),
            promotion_blockers,
        }
    }

    fn check_snapshots(&self) -> Vec<CheckSnapshot> {
        self.checks
            .iter()
            .map(|entry| CheckSnapshot {
                definition: entry.definition.clone(),
                status: self.status(entry),
            })
            .collect()
    }

    fn status(&self, entry: &Entry) -> CheckStatus {
        let key = &entry.definition.key;
        if let Some(pass) = &self.provisional
            && &pass.attempt.key.check == key
        {
            return CheckStatus::ProvisionalPass {
                attempt: pass.attempt.key.clone(),
                expires_at_ms: pass.expires_at_ms,
            };
        }
        match &entry.decision {
            Decision::Deferred(reason) => {
                return CheckStatus::Deferred {
                    reason: reason.clone(),
                };
            }
            Decision::Repair(repair) => {
                return CheckStatus::NeedsRepair {
                    repair: repair.clone(),
                };
            }
            Decision::SetupBlocked { attempt, reason } => {
                return CheckStatus::SetupBlocked {
                    attempt: attempt.clone(),
                    reason: reason.clone(),
                };
            }
            _ => {}
        }
        let prerequisites: Vec<_> = entry.definition.prerequisites.iter()
            .filter(|id| !self.checks.iter().any(|other| {
                &other.definition.key.id == *id
                    && matches!(&other.decision, Decision::Passed(pass) if pass.qualifying_sha == self.candidate.revision.candidate_sha)
            }))
            .cloned().collect();
        if !prerequisites.is_empty() {
            return CheckStatus::Blocked { prerequisites };
        }
        match &entry.decision {
            Decision::Passed(pass)
                if pass.qualifying_sha == self.candidate.revision.candidate_sha =>
            {
                CheckStatus::Passed { pass: pass.clone() }
            }
            Decision::Passed(_) => CheckStatus::RetestRequired {
                reason: RetestReason::ImpactUnknownOrRelevant,
            },
            Decision::Retest(reason) => CheckStatus::RetestRequired {
                reason: reason.clone(),
            },
            _ => CheckStatus::Ready,
        }
    }

    pub fn apply(&mut self, action: &ReviewAction, now: i64, epoch: Uuid) -> anyhow::Result<()> {
        if let ReviewAction::Undo { attempt } = action {
            return self.undo(attempt, now, epoch);
        }
        self.require_unlocked()?;
        match action {
            ReviewAction::Start { check, target_id } => {
                ensure!(self.attempt.is_none(), "A QA check is already active");
                self.start(check, *target_id, now, epoch)?;
            }
            ReviewAction::Restart { attempt, target_id } => {
                let active = self.active(attempt)?;
                ensure!(
                    matches!(active.phase, AttemptPhase::Paused),
                    "Pause the attempt before restarting"
                );
                self.retire_active();
                self.start(&attempt.check, *target_id, now, epoch)?;
            }
            ReviewAction::Decide { attempt } => {
                self.require_verified(epoch)?;
                let active = self.active_mut(attempt)?;
                ensure!(
                    matches!(active.phase, AttemptPhase::Guided | AttemptPhase::Decide),
                    "Prepare the QA target before deciding"
                );
                active.phase = AttemptPhase::Decide;
            }
            ReviewAction::Done { attempt } => {
                self.require_verified(epoch)?;
                let active = self.active(attempt)?;
                ensure!(
                    active.phase == AttemptPhase::Decide
                        && active
                            .ready
                            .as_ref()
                            .is_some_and(|receipt| receipt.expires_at_ms > now),
                    "A verified target and an open decision are required"
                );
                let mut active = self.attempt.take().context("Missing QA attempt")?;
                active.guidance = None;
                let pass = Pass {
                    attempt: active.key.clone(),
                    observed_sha: self.candidate.revision.candidate_sha.clone(),
                    qualifying_sha: self.candidate.revision.candidate_sha.clone(),
                    reviewer_id: self.identity.reviewer_id,
                    decided_at_ms: now,
                    carried_from_sha: None,
                };
                self.provisional = Some(Provisional {
                    attempt: active,
                    pass,
                    expires_at_ms: now + UNDO_MS,
                });
            }
            ReviewAction::Pause { attempt } => {
                let active = self.active_mut(attempt)?;
                active.phase = AttemptPhase::Paused;
                active.guidance = None;
            }
            ReviewAction::LeaveCheck { attempt } => self.abandon_attempt(attempt)?,
            ReviewAction::Resume { attempt } => {
                self.require_verified(epoch)?;
                let active = self.active_mut(attempt)?;
                ensure!(
                    active.phase == AttemptPhase::Paused,
                    "QA attempt is already active"
                );
                let expiry = active
                    .ready
                    .as_ref()
                    .filter(|receipt| receipt.expires_at_ms > now)
                    .context("Restart this check to prepare the target again")?
                    .expires_at_ms;
                active.phase = AttemptPhase::Guided;
                self.issue_guidance(attempt, expiry, now, epoch)?;
            }
            ReviewAction::Later { check, reason } => {
                self.require_idle_or_check(check)?;
                let entry = self.entry_mut(check)?;
                ensure!(
                    matches!(
                        entry.decision,
                        Decision::Ready
                            | Decision::Retest(_)
                            | Decision::SetupBlocked { .. }
                            | Decision::Deferred(_)
                    ),
                    "This check cannot be deferred"
                );
                entry.decision = Decision::Deferred(reason.clone());
                self.retire_active();
            }
            ReviewAction::MakeReady { check } => {
                self.require_idle_or_check(check)?;
                let entry = self.entry_mut(check)?;
                ensure!(
                    matches!(
                        entry.decision,
                        Decision::Deferred(_) | Decision::SetupBlocked { .. }
                    ),
                    "This check is not deferred or blocked on setup"
                );
                entry.decision = Decision::Ready;
            }
            ReviewAction::Retest { check } => {
                ensure!(
                    self.attempt.is_none(),
                    "Pause and leave the active check before retesting"
                );
                self.invalidate_pass(check, RetestReason::ReviewerRequested)?;
            }
            ReviewAction::Undo { .. } => unreachable!("handled above"),
        }
        Ok(())
    }

    fn require_idle_or_check(&self, check: &CheckKey) -> anyhow::Result<()> {
        ensure!(
            self.attempt
                .as_ref()
                .is_none_or(|active| &active.key.check == check),
            "Another QA check is active"
        );
        Ok(())
    }

    pub fn require_unlocked(&self) -> anyhow::Result<()> {
        ensure!(self.provisional.is_none(), "QA Undo is still available");
        ensure!(
            self.delivery.is_none(),
            "Reconcile the pending QA report first"
        );
        ensure!(self.promotion.is_none(), "A QA promotion owns this review");
        Ok(())
    }

    fn require_verified(&self, epoch: Uuid) -> anyhow::Result<()> {
        ensure!(
            self.verified_epoch == Some(epoch),
            "Verify the saved QA checkout before continuing"
        );
        Ok(())
    }

    pub fn invalidate_context(&mut self) {
        self.verified_epoch = None;
        if let Some(active) = &mut self.attempt {
            active.phase = AttemptPhase::Paused;
            active.ready = None;
            active.guidance = None;
        }
        if let Some(provisional) = &mut self.provisional {
            provisional.attempt.ready = None;
        }
    }

    fn entry(&self, key: &CheckKey) -> anyhow::Result<&Entry> {
        self.checks
            .iter()
            .find(|entry| &entry.definition.key == key)
            .context("QA check or version changed")
    }

    fn entry_mut(&mut self, key: &CheckKey) -> anyhow::Result<&mut Entry> {
        self.checks
            .iter_mut()
            .find(|entry| &entry.definition.key == key)
            .context("QA check or version changed")
    }

    fn active(&self, key: &AttemptKey) -> anyhow::Result<&Attempt> {
        self.attempt
            .as_ref()
            .filter(|active| &active.key == key)
            .context("QA attempt has changed")
    }

    fn active_mut(&mut self, key: &AttemptKey) -> anyhow::Result<&mut Attempt> {
        self.attempt
            .as_mut()
            .filter(|active| &active.key == key)
            .context("QA attempt has changed")
    }

    fn start(
        &mut self,
        check: &CheckKey,
        target_id: Uuid,
        now: i64,
        epoch: Uuid,
    ) -> anyhow::Result<()> {
        self.require_verified(epoch)?;
        ensure!(
            matches!(
                self.status(self.entry(check)?),
                CheckStatus::Ready | CheckStatus::RetestRequired { .. }
            ),
            "QA check is not runnable"
        );
        self.attempt = Some(Attempt {
            key: AttemptKey {
                session_id: self.identity.session_id,
                candidate_id: self.candidate.id,
                check: check.clone(),
                attempt_id: Uuid::new_v4(),
            },
            target_id,
            started_at_ms: now,
            phase: AttemptPhase::Preparing,
            ready: None,
            guidance: None,
        });
        Ok(())
    }

    fn retire_active(&mut self) {
        if let Some(mut active) = self.attempt.take() {
            active.guidance = None;
            self.retired_attempts.push(active);
        }
    }

    fn undo(&mut self, key: &AttemptKey, now: i64, epoch: Uuid) -> anyhow::Result<()> {
        let provisional = self
            .provisional
            .as_ref()
            .filter(|p| &p.attempt.key == key)
            .context("QA Undo has expired or belongs to another attempt")?;
        ensure!(now < provisional.expires_at_ms, "QA Undo has expired");
        let mut attempt = self.provisional.take().context("Missing QA Undo")?.attempt;
        if self.verified_epoch == Some(epoch)
            && attempt
                .ready
                .as_ref()
                .is_some_and(|receipt| receipt.expires_at_ms > now)
        {
            attempt.phase = AttemptPhase::Decide;
        } else {
            attempt.phase = AttemptPhase::Paused;
            attempt.ready = None;
        }
        self.attempt = Some(attempt);
        Ok(())
    }

    pub fn ready(&mut self, receipt: ReadyReceipt, now: i64, epoch: Uuid) -> anyhow::Result<()> {
        self.require_verified(epoch)?;
        self.require_unlocked()?;
        verify_receipt(self, &receipt, now)?;
        let active = self.active_mut(&receipt.attempt)?;
        ensure!(
            active.phase == AttemptPhase::Preparing || active.ready.as_ref() == Some(&receipt),
            "QA attempt is no longer preparing"
        );
        if active.ready.is_none() {
            active.phase = AttemptPhase::Guided;
            active.ready = Some(receipt);
        }
        Ok(())
    }

    pub fn issue_guidance(
        &mut self,
        key: &AttemptKey,
        expires_at_ms: i64,
        now: i64,
        epoch: Uuid,
    ) -> anyhow::Result<()> {
        self.require_verified(epoch)?;
        self.require_unlocked()?;
        let active = self.active_mut(key)?;
        ensure!(
            matches!(active.phase, AttemptPhase::Guided | AttemptPhase::Decide),
            "QA attempt has no verified guidance target"
        );
        ensure!(
            expires_at_ms > now
                && active
                    .ready
                    .as_ref()
                    .is_some_and(|receipt| receipt.expires_at_ms >= expires_at_ms),
            "Guidance lease exceeds verified target lifetime"
        );
        active.guidance = Some(GuidanceLease {
            id: Uuid::new_v4(),
            expires_at_ms,
        });
        Ok(())
    }

    pub fn revoke_guidance(&mut self, key: &AttemptKey, lease_id: Uuid) -> anyhow::Result<()> {
        let active = self.active_mut(key)?;
        ensure!(
            active
                .guidance
                .as_ref()
                .is_some_and(|lease| lease.id == lease_id),
            "QA guidance lease changed"
        );
        active.guidance = None;
        Ok(())
    }

    pub fn target_lost(&mut self, key: &AttemptKey, target_id: Uuid) -> anyhow::Result<()> {
        if let Some(provisional) = &mut self.provisional {
            ensure!(
                provisional.attempt.key == *key && provisional.attempt.target_id == target_id,
                "QA target identity changed"
            );
            provisional.attempt.ready = None;
        } else {
            let active = self.active_mut(key)?;
            ensure!(active.target_id == target_id, "QA target identity changed");
            active.phase = AttemptPhase::Paused;
            active.ready = None;
            active.guidance = None;
        }
        Ok(())
    }

    pub fn setup_failed(
        &mut self,
        key: &AttemptKey,
        target_id: Uuid,
        reason: String,
    ) -> anyhow::Result<()> {
        self.require_unlocked()?;
        let active = self.active(key)?;
        ensure!(
            active.phase == AttemptPhase::Preparing && active.target_id == target_id,
            "QA preparation has changed"
        );
        ensure!(!reason.trim().is_empty(), "QA setup failure needs a reason");
        self.entry_mut(&key.check)?.decision = Decision::SetupBlocked {
            attempt: key.clone(),
            reason,
        };
        self.retire_active();
        Ok(())
    }

    pub fn begin_delivery(
        &mut self,
        key: &AttemptKey,
        report_id: Uuid,
        delivery_id: Uuid,
    ) -> anyhow::Result<bool> {
        ensure!(
            !report_id.is_nil() && !delivery_id.is_nil(),
            "Missing QA report dispatch identity"
        );
        if self.delivery.as_ref().is_some_and(|delivery| {
            delivery.report_id == report_id
                && delivery.delivery_id == delivery_id
                && &delivery.attempt == key
        }) {
            return Ok(false);
        }
        ensure!(
            !self.failed_deliveries.contains(&delivery_id),
            "This QA report dispatch already failed"
        );
        self.require_unlocked()?;
        ensure!(
            self.reports
                .iter()
                .all(|repair| repair.report_id != report_id),
            "This report is already linked"
        );
        let failed = matches!(
            &self.entry(&key.check)?.decision,
            Decision::SetupBlocked { attempt, .. } if attempt == key
        );
        if !failed {
            let active = self.active(key)?;
            ensure!(
                active.phase == AttemptPhase::Decide,
                "Open the QA decision before sending a report"
            );
            self.active_mut(key)?.guidance = None;
        } else {
            ensure!(self.attempt.is_none(), "Another QA check is active");
        }
        self.delivery = Some(ReportDelivery {
            delivery_id,
            attempt: key.clone(),
            observed_sha: self.candidate.revision.candidate_sha.clone(),
            report_id,
        });
        Ok(true)
    }

    pub fn finish_delivery(
        &mut self,
        report_id: Uuid,
        delivery_id: Uuid,
        message_id: Option<Uuid>,
    ) -> anyhow::Result<bool> {
        if self.reports.iter().any(|repair| {
            repair.report_id == report_id && Some(repair.boss_message_id) == message_id
        }) || (message_id.is_none() && self.failed_deliveries.contains(&delivery_id))
        {
            return Ok(false);
        }
        let delivery = self
            .delivery
            .as_ref()
            .filter(|delivery| {
                delivery.report_id == report_id && delivery.delivery_id == delivery_id
            })
            .context("QA report delivery identity changed")?;
        if let Some(boss_message_id) = message_id {
            let repair = Repair {
                attempt: delivery.attempt.clone(),
                observed_sha: delivery.observed_sha.clone(),
                report_id,
                boss_message_id,
            };
            self.invalidate_dependents(&repair.attempt.check.id);
            self.entry_mut(&repair.attempt.check)?.decision = Decision::Repair(repair.clone());
            self.reports.push(repair);
            self.retire_active();
        } else {
            self.failed_deliveries.push(delivery_id);
        }
        self.delivery = None;
        Ok(true)
    }

    pub fn abandon_attempt(&mut self, key: &AttemptKey) -> anyhow::Result<()> {
        self.require_unlocked()?;
        self.active(key)?;
        self.retire_active();
        Ok(())
    }

    fn invalidate_pass(&mut self, check: &CheckKey, reason: RetestReason) -> anyhow::Result<()> {
        let entry = self.entry_mut(check)?;
        let Decision::Passed(pass) = &entry.decision else {
            bail!("Retest requires a finalized QA pass");
        };
        let pass = pass.clone();
        entry.decision = Decision::Retest(reason.clone());
        self.verdict_history.push(ArchivedPass { pass, reason });
        self.invalidate_dependents(&check.id);
        Ok(())
    }

    fn invalidate_dependents(&mut self, check_id: &str) {
        let mut visited = HashSet::new();
        let mut pending = vec![check_id.to_owned()];
        while let Some(id) = pending.pop() {
            if !visited.insert(id.clone()) {
                continue;
            }
            for entry in &mut self.checks {
                if !entry.definition.prerequisites.contains(&id) {
                    continue;
                }
                pending.push(entry.definition.key.id.clone());
                if let Decision::Passed(pass) = &entry.decision {
                    let reason = RetestReason::PrerequisiteChanged { id: id.clone() };
                    self.verdict_history.push(ArchivedPass {
                        pass: pass.clone(),
                        reason: reason.clone(),
                    });
                    entry.decision = Decision::Retest(reason);
                }
            }
        }
    }

    pub fn revalidate(&mut self, prepared: PreparedReview, epoch: Uuid) -> anyhow::Result<bool> {
        ensure!(
            self.candidate.manifest_fingerprint == prepared.candidate.manifest_fingerprint,
            "QA checkout replay changed; refresh the review"
        );
        let checkout_changed = self.candidate.checkout != prepared.candidate.checkout;
        if checkout_changed {
            ensure!(
                self.promotion
                    .as_ref()
                    .is_none_or(|promotion| promotion.delivered),
                "Reconcile the active promotion before replacing the checkout"
            );
            self.invalidate_context();
            self.candidate.checkout = prepared.candidate.checkout;
        }
        if self.verified_epoch == Some(epoch) {
            return Ok(checkout_changed);
        }
        self.verified_epoch = Some(epoch);
        Ok(true)
    }

    pub fn refresh(&mut self, prepared: PreparedReview, epoch: Uuid) -> anyhow::Result<()> {
        self.require_unlocked()?;
        ensure!(
            self.attempt
                .as_ref()
                .is_none_or(|a| a.phase == AttemptPhase::Paused),
            "Pause the QA target before refreshing"
        );
        if prepared.candidate.manifest_fingerprint == self.candidate.manifest_fingerprint {
            self.revalidate(prepared, epoch)?;
            return Ok(());
        }
        self.previous_revisions.push(ReviewedRevision {
            candidate: self.candidate.clone(),
            checks: self.check_snapshots(),
        });
        self.retire_active();
        let mut next = entries(prepared.checks);
        let same_batch = same_batch(&self.candidate.revision, &prepared.candidate.revision)
            && self.candidate.launch_fingerprint == prepared.candidate.launch_fingerprint;
        let evidence = prepared
            .changed
            .as_ref()
            .filter(|e| same_batch && e.from == self.candidate.revision.candidate_sha);
        let old: HashMap<_, _> = self
            .checks
            .iter()
            .map(|entry| (entry.definition.key.id.as_str(), entry))
            .collect();
        let carry = carryable(&next, &old, evidence, &self.candidate);
        for entry in &mut next {
            let Some(previous) = old.get(entry.definition.key.id.as_str()) else {
                continue;
            };
            let definition_matches = entry.definition == previous.definition;
            let id = entry.definition.key.id.as_str();
            entry.decision = match &previous.decision {
                Decision::Passed(pass) if carry.contains(id) => {
                    let mut pass = pass.clone();
                    pass.carried_from_sha = Some(std::mem::replace(
                        &mut pass.qualifying_sha,
                        prepared.candidate.revision.candidate_sha.clone(),
                    ));
                    Decision::Passed(pass)
                }
                Decision::Passed(_) => {
                    Decision::Retest(refresh_reason(same_batch, definition_matches))
                }
                Decision::Repair(repair) if entry.definition.key == previous.definition.key => {
                    Decision::Repair(repair.clone())
                }
                Decision::Repair(_) => Decision::Retest(RetestReason::DefinitionChanged),
                Decision::Deferred(reason) if same_batch && definition_matches => {
                    Decision::Deferred(reason.clone())
                }
                Decision::Retest(reason) if same_batch && definition_matches => {
                    Decision::Retest(reason.clone())
                }
                _ => Decision::Ready,
            };
        }
        for entry in &self.checks {
            if let Decision::Passed(pass) = &entry.decision
                && !carry.contains(entry.definition.key.id.as_str())
            {
                let same_definition = next.iter().any(|new| new.definition == entry.definition);
                self.verdict_history.push(ArchivedPass {
                    pass: pass.clone(),
                    reason: refresh_reason(same_batch, same_definition),
                });
            }
        }
        self.checks = next;
        self.candidate = prepared.candidate;
        self.verified_epoch = Some(epoch);
        Ok(())
    }
}

fn entries(checks: Vec<CheckDefinition>) -> Vec<Entry> {
    checks
        .into_iter()
        .map(|definition| Entry {
            definition,
            decision: Decision::Ready,
        })
        .collect()
}

fn verify_receipt(record: &Record, receipt: &ReadyReceipt, now: i64) -> anyhow::Result<()> {
    let active = record.active(&receipt.attempt)?;
    ensure!(
        active.target_id == receipt.target_id
            && receipt.observed_sha == record.candidate.revision.candidate_sha
            && receipt.expires_at_ms > now,
        "QA readiness is expired or belongs to another target or build"
    );
    let definition = &record.entry(&receipt.attempt.check)?.definition;
    match (&definition.setup, &receipt.setup) {
        (
            CheckSetup::Manual
            | CheckSetup::Scenario {
                manual_fallback: true,
                ..
            },
            VerifiedSetup::Manual,
        ) => {}
        (
            CheckSetup::Scenario { name, version, .. },
            VerifiedSetup::Scenario {
                name: actual,
                version: actual_version,
                fixture_id,
            },
        ) if name == actual
            && version
                .as_ref()
                .is_none_or(|expected| expected == actual_version)
            && !actual_version.trim().is_empty()
            && !fixture_id.trim().is_empty() => {}
        _ => bail!("QA target did not verify the required setup"),
    }
    Ok(())
}

fn refresh_reason(same_batch: bool, definition_matches: bool) -> RetestReason {
    if !same_batch {
        RetestReason::BatchChanged
    } else if !definition_matches {
        RetestReason::DefinitionChanged
    } else {
        RetestReason::ImpactUnknownOrRelevant
    }
}

/// A check carries only when its own full scope and every prerequisite carry.
fn carryable(
    next: &[Entry],
    old: &HashMap<&str, &Entry>,
    evidence: Option<&ChangedPaths>,
    previous: &Candidate,
) -> HashSet<String> {
    let Some(evidence) = evidence else {
        return HashSet::new();
    };
    let mut eligible: Vec<_> = next.iter().filter(|entry| {
        let definition = &entry.definition;
        let Some(previous_entry) = old.get(definition.key.id.as_str()) else { return false };
        previous_entry.definition == *definition
            && !matches!(definition.setup, CheckSetup::Scenario { version: None, .. })
            && matches!(&previous_entry.decision, Decision::Passed(pass) if pass.qualifying_sha == previous.revision.candidate_sha)
            && definition.verification_paths.as_ref().is_some_and(|scopes| {
                scopes.iter().all(|scope| {
                    let normalized = scope.to_ascii_lowercase();
                    let scope_path = Path::new(&normalized);
                    scope.is_ascii() && !evidence.paths.iter().any(|path| path.starts_with(scope_path) || scope_path.starts_with(path))
                })
            })
    }).collect();
    let mut carry = HashSet::new();
    loop {
        let count = carry.len();
        eligible.retain(|entry| {
            if entry
                .definition
                .prerequisites
                .iter()
                .all(|id| carry.contains(id.as_str()))
            {
                carry.insert(entry.definition.key.id.clone());
                false
            } else {
                true
            }
        });
        if carry.len() == count {
            return carry;
        }
    }
}
