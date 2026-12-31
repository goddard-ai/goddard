use super::*;
use crate::guided_qa::{PreparedReview, PromotionSettlement, ReviewObservation, prepared};
use anyhow::ensure;
use sha2::{Digest as _, Sha256};
use std::time::{Duration, Instant};
use waku_protocol::guided_qa::*;
use waku_vcs::{qa, qa_checks, qa_promotion as delivery};

pub(super) type Targets = parking_lot::Mutex<HashMap<Uuid, Arc<parking_lot::Mutex<TargetState>>>>;

#[derive(Default)]
pub(super) struct TargetState {
    live: Option<LiveTarget>,
    pending: Option<(Uuid, Instant, Option<usize>)>,
    proof: Option<(Uuid, u64, Instant, Option<String>, Option<String>)>,
}

struct LiveTarget {
    execution: prepared::Execution,
    receipt: Option<prepared::ReadyReceipt>,
    report_capture: bool,
    url: Option<String>,
    deadline: Instant,
    last_contact: Instant,
}

impl TargetState {
    fn retire(&mut self) -> anyhow::Result<()> {
        if let Some(mut live) = self.live.take() {
            live.execution.retire()?;
        }
        Ok(())
    }
}

impl WakuBackend {
    pub(super) fn handle_guided_review(
        &self,
        mut record: ReviewCheckout,
        action: GuidedQaAction,
        events: &EventSink,
    ) -> anyhow::Result<GuidedQaView> {
        let project = self
            .task_state
            .lock()
            .projects
            .iter()
            .find(|project| project.id == record.project_id && !project.temporary)
            .map(|project| project.path.clone())
            .context("The Guided QA project is unavailable")?;
        // The daemon owner credential is the reviewer principal for this local project.
        let reviewer_id = record.project_id;
        let identity = ReviewIdentity {
            project_id: record.project_id,
            session_id: record.session_id,
            reviewer_id,
        };
        let slot = self
            .guided_qa_targets
            .lock()
            .entry(record.project_id)
            .or_default()
            .clone();
        let mut target = slot.lock();
        if let Some(live) = target.live.as_mut() {
            live.last_contact = Instant::now();
        }
        let storage = self.data_dir.join("guided-qa").join("targets");
        let journal = self.data_dir.join("guided-qa").join("delivery");
        ensure!(
            record.checkout.session_id == Some(identity.session_id)
                && record.checkout.original_head.is_none()
                && record.checkout.original_branch.is_none(),
            "Recover the old QA session before opening Guided QA"
        );
        let previous = self.guided_qa.snapshot(identity.project_id, reviewer_id)?;
        let mut review = match previous {
            Some(mut review) if review.identity == identity => {
                restore_checkout_record(&mut record, &review)?;
                if review.report_delivery.is_some() {
                    use waku_protocol::qa_reports::QaReportAction;
                    self.handle_qa_report(
                        None,
                        record.project_id,
                        reviewer_id,
                        QaReportAction::List,
                        events,
                    )?;
                    review = self
                        .guided_qa
                        .snapshot(record.project_id, reviewer_id)?
                        .context("QA review is missing")?;
                }
                review
            }
            _ if matches!(action, GuidedQaAction::Open) => {
                let prepared = prepare_review(&project, &record, &record.checkout, None)?;
                qa::verify_review_owner(&project, &record.checkout)?;
                prepared::reconcile(&record, &storage)?;
                self.guided_qa.create(identity.clone(), prepared)?
            }
            _ => bail!("Reopen the current Guided QA session"),
        };
        let mut ended = false;
        let mut problem = None;
        let mut receipt = None;
        let selected_operation = review.promotion.as_ref().map(|claim| claim.operation_id);

        if let Some(operation) = selected_operation {
            receipt = delivery::receipt(&project, &journal, operation)?;
            if receipt.as_ref().is_some_and(|receipt| receipt.verified) {
                review = self.guided_qa.settle_promotion(
                    &identity,
                    review.candidate.id,
                    operation,
                    PromotionSettlement::VerifiedDelivered,
                )?;
            } else if receipt.is_none() {
                // The ref transaction journals before it attempts any update.
                review = self.guided_qa.settle_promotion(
                    &identity,
                    review.candidate.id,
                    operation,
                    PromotionSettlement::DefinitelyNotDelivered,
                )?;
            }
        }

        let mut open_url = None;
        match action.clone() {
            GuidedQaAction::Open if review.promotion.is_none() => {
                let opened = (|| {
                    target.retire()?;
                    if !record.checkout.worktree.path.try_exists()? {
                        record.checkout = qa::recreate_review(&project, &record.checkout)?;
                    }
                    qa::verify_review_owner(&project, &record.checkout)?;
                    prepared::reconcile(&record, &storage)?;
                    let replay = prepare_review(&project, &record, &record.checkout, None)?;
                    if let Some(attempt) = &review.attempt
                        && attempt.phase != AttemptPhase::Paused
                        && review.report_delivery.is_none()
                    {
                        review = self.observe(
                            &review,
                            ReviewObservation::TargetLost {
                                attempt: attempt.key.clone(),
                                target_id: attempt.target_id,
                            },
                        )?;
                    }
                    self.guided_qa
                        .revalidate(&identity, review.candidate.id, replay)
                })();
                match opened {
                    Ok(snapshot) => review = snapshot,
                    Err(error) => {
                        review = self.observe(&review, ReviewObservation::CheckoutLost)?;
                        problem = Some(format!("{error:#}"));
                    }
                }
            }
            GuidedQaAction::Apply(request) => {
                ensure!(
                    request.generation == review.generation
                        && request.candidate_id == review.candidate.id
                        && request.session_id == review.identity.session_id,
                    "QA state changed. Reload the current review."
                );
                match &request.action {
                    ReviewAction::Decide { attempt }
                    | ReviewAction::Done { attempt }
                    | ReviewAction::Resume { attempt } => {
                        let active = review
                            .attempt
                            .as_ref()
                            .filter(|active| &active.key == attempt)
                            .context("This QA decision belongs to a different attempt")?;
                        let ready_to_act = match request.action {
                            ReviewAction::Done { .. } => active.phase == AttemptPhase::Decide,
                            ReviewAction::Resume { .. } => active.phase == AttemptPhase::Paused,
                            _ => {
                                matches!(active.phase, AttemptPhase::Guided | AttemptPhase::Decide)
                            }
                        };
                        ensure!(ready_to_act, "The QA target is not ready for this action");
                        if let Err(error) = verify_live(&mut target, attempt) {
                            review = self.lose_target(&review, &mut target)?;
                            problem = Some(error.to_string());
                        }
                    }
                    ReviewAction::Undo { attempt } => {
                        if verify_live(&mut target, attempt).is_err()
                            && let Some(live) = &target.live
                        {
                            review = self.observe(
                                &review,
                                ReviewObservation::TargetLost {
                                    attempt: attempt.clone(),
                                    target_id: live.execution.binding.target,
                                },
                            )?;
                        }
                    }
                    _ => {}
                }
                if problem.is_none() {
                    let launch = matches!(
                        request.action,
                        ReviewAction::Start { .. } | ReviewAction::Restart { .. }
                    );
                    let pause = matches!(request.action, ReviewAction::Pause { .. });
                    let resume = matches!(request.action, ReviewAction::Resume { .. });
                    let mut request = request;
                    if launch {
                        ensure!(
                            !review.promotion_blockers.iter().any(|blocker| matches!(
                                blocker,
                                ReviewBlocker::UndoPending
                                    | ReviewBlocker::ReportDeliveryPending
                                    | ReviewBlocker::PromotionPending
                                    | ReviewBlocker::AlreadyDelivered
                            )),
                            "Finish the pending QA operation before starting another check"
                        );
                        match &request.action {
                            ReviewAction::Start { .. } => {
                                ensure!(
                                    review.attempt.as_ref().is_none_or(|active| {
                                        active.phase == AttemptPhase::Paused
                                    }),
                                    "A QA check is already active"
                                )
                            }
                            ReviewAction::Restart { attempt, .. } => ensure!(
                                review
                                    .attempt
                                    .as_ref()
                                    .is_some_and(|active| active.phase == AttemptPhase::Paused
                                        && &active.key == attempt),
                                "The paused QA attempt changed"
                            ),
                            _ => {}
                        }
                        qa::verify_review_owner(&project, &record.checkout)?;
                        let prepared = prepare_review(&project, &record, &record.checkout, None)?;
                        ensure!(
                            prepared.candidate().manifest_fingerprint
                                == review.candidate.manifest_fingerprint,
                            "QA notes or target settings changed. Refresh the review."
                        );
                        target.retire()?;
                        prepared::reconcile(&record, &storage)?;
                        if matches!(request.action, ReviewAction::Start { .. })
                            && let Some(active) = &review.attempt
                        {
                            review = self.observe(
                                &review,
                                ReviewObservation::AbandonAttempt {
                                    attempt: active.key.clone(),
                                },
                            )?;
                        }
                    }
                    request.generation = review.generation;
                    review = self
                        .guided_qa
                        .apply(record.project_id, reviewer_id, request)?;
                    if launch {
                        let attempt = review.attempt.as_ref().context("QA attempt is missing")?;
                        let check = review
                            .checks
                            .iter()
                            .find(|check| check.definition.key == attempt.key.check)
                            .context("QA check is missing")?;
                        let check = launch_check(&check.definition);
                        let result = prepared::Execution::start(
                            &record,
                            &check,
                            attempt.key.attempt_id,
                            attempt.target_id,
                            &storage,
                        );
                        match result {
                            Ok(execution) => {
                                target.live = Some(LiveTarget {
                                    execution,
                                    receipt: None,
                                    report_capture: false,
                                    url: None,
                                    deadline: Instant::now() + prepared::Execution::ready_timeout(),
                                    last_contact: Instant::now(),
                                });
                                watch_target(&slot, attempt.key.attempt_id);
                            }
                            Err(error) => {
                                review = self.fail_preparation(&review, format!("{error:#}"))?;
                            }
                        }
                    }
                    if let Some(live) = &target.live {
                        if pause
                            || review.checks.iter().any(|check| {
                                matches!(check.status, CheckStatus::ProvisionalPass { .. })
                            })
                        {
                            live.execution.hide_guidance();
                        } else if live.receipt.is_some()
                            && (resume
                                || review
                                    .attempt
                                    .as_ref()
                                    .is_some_and(|active| active.phase == AttemptPhase::Decide))
                        {
                            live.execution.show_guidance();
                        }
                    }
                }
            }
            GuidedQaAction::VerifyManual {
                attempt: key,
                revision,
            } => {
                let attempt = review
                    .attempt
                    .as_ref()
                    .filter(|attempt| attempt.key == key)
                    .context("The QA check changed during manual setup")?;
                let live = target.live.as_mut().context("Restart the QA target")?;
                ensure!(
                    live.execution.binding.attempt == attempt.key.attempt_id,
                    "QA target changed"
                );
                ensure!(
                    live.execution.manual_setup_available(live.url.is_some()),
                    "The managed target is still preparing"
                );
                let ready = live.execution.verify_manual(&revision, true)?;
                review = self.accept_ready(&review, live, ready)?;
            }
            GuidedQaAction::ShowGuidance { attempt } => {
                let active = review
                    .attempt
                    .as_ref()
                    .filter(|active| active.key == attempt)
                    .context("The QA attempt changed")?;
                let live = verify_live(&mut target, &attempt)?;
                let expires_at_ms = active
                    .ready
                    .as_ref()
                    .context("The QA target lost readiness")?
                    .expires_at_ms;
                review = self.observe(
                    &review,
                    ReviewObservation::IssueGuidance {
                        attempt,
                        expires_at_ms,
                    },
                )?;
                live.execution.show_guidance();
            }
            GuidedQaAction::Report { attempt } => {
                if let Some(active) = &review.attempt {
                    ensure!(active.key == attempt, "The QA attempt changed");
                    if active.phase == AttemptPhase::Guided {
                        review = self.guided_qa.apply(
                            identity.project_id,
                            reviewer_id,
                            ReviewRequest {
                                session_id: identity.session_id,
                                candidate_id: review.candidate.id,
                                generation: review.generation,
                                operation_id: Uuid::new_v4(),
                                action: ReviewAction::Decide {
                                    attempt: attempt.clone(),
                                },
                            },
                        )?;
                    }
                    ensure!(
                        review
                            .attempt
                            .as_ref()
                            .is_some_and(|active| active.phase == AttemptPhase::Decide),
                        "Wait for preparation to finish or report a recorded setup failure"
                    );
                } else {
                    ensure!(
                        review.checks.iter().any(|check| matches!(&check.status,
                        CheckStatus::SetupBlocked { attempt: failed, .. } if failed == &attempt)),
                        "The failed setup changed"
                    );
                }
                // Guidance ends at report handoff. The verified target stays
                // open while the report pane keeps contact with this attempt.
                if let Ok(live) = verify_live(&mut target, &attempt) {
                    live.execution.hide_guidance();
                    live.report_capture = true;
                } else if let Err(error) = target.retire() {
                    problem = Some(format!("QA target cleanup needs attention. {error:#}"));
                }
                if let Some(lease) = review
                    .attempt
                    .as_ref()
                    .and_then(|active| active.guidance.as_ref())
                {
                    review = self.observe(
                        &review,
                        ReviewObservation::RevokeGuidance {
                            attempt,
                            lease_id: lease.id,
                        },
                    )?;
                }
            }
            GuidedQaAction::Close => {
                if review.report_delivery.is_none() && review.promotion.is_none() {
                    if review.attempt.is_some() {
                        review = self.lose_target(&review, &mut target)?;
                    } else {
                        if let Some(live) = &target.live
                            && let Some(attempt) =
                                review.checks.iter().find_map(|check| match &check.status {
                                    CheckStatus::ProvisionalPass { attempt, .. } => Some(attempt),
                                    _ => None,
                                })
                        {
                            review = self.observe(
                                &review,
                                ReviewObservation::TargetLost {
                                    attempt: attempt.clone(),
                                    target_id: live.execution.binding.target,
                                },
                            )?;
                        }
                        target.retire()?;
                    }
                } else {
                    target.retire()?;
                }
            }
            GuidedQaAction::End => {
                target.retire()?;
                qa::verify_review_owner(&project, &record.checkout)?;
                prepared::reconcile(&record, &storage)?;
                self.guided_qa
                    .archive(&identity, review.candidate.id, review.generation)?;
                if let Err(error) = qa::finish(&record.checkout.worktree.path, &record.checkout) {
                    problem = Some(format!(
                        "Checkout kept at {}. {error:#}",
                        record.checkout.worktree.path.display()
                    ));
                }
                ended = true;
            }
            GuidedQaAction::Refresh | GuidedQaAction::ReviewPromotionAgain { .. } => {
                if let GuidedQaAction::ReviewPromotionAgain { operation } = action {
                    ensure!(
                        review.promotion.as_ref().is_some_and(|claim| {
                            claim.operation_id == operation && !claim.delivered
                        }),
                        "QA promotion claim changed"
                    );
                    delivery::supersede_rejected(&project, &journal, operation)?;
                    review = self.guided_qa.settle_promotion(
                        &identity,
                        review.candidate.id,
                        operation,
                        PromotionSettlement::DefinitelyNotDelivered,
                    )?;
                    receipt = None;
                }
                ensure!(
                    review.promotion.is_none()
                        && review.report_delivery.is_none()
                        && !review
                            .promotion_blockers
                            .contains(&ReviewBlocker::UndoPending),
                    "Finish the pending QA operation before refreshing"
                );
                if review.attempt.is_some() {
                    review = self.lose_target(&review, &mut target)?;
                } else {
                    target.retire()?;
                }
                qa::verify_review_owner(&project, &record.checkout)?;
                prepared::reconcile(&record, &storage)?;
                let old = record.checkout.clone();
                let next = qa::start_review(&project, &record.config.branch, record.session_id)?;
                let installed = prepare_review(&project, &record, &next, Some(&review.candidate))
                    .and_then(|prepared| {
                        self.guided_qa.refresh(
                            &identity,
                            review.candidate.id,
                            review.generation,
                            prepared,
                        )
                    });
                match installed {
                    Ok(snapshot) => {
                        review = snapshot;
                        record.checkout = next;
                        if let Err(error) = self.sync_guided_repairs(&project, &review, events) {
                            problem = Some(format!(
                                "The review was refreshed. Repair links need attention. {error:#}"
                            ));
                        }
                        if let Err(error) = qa::finish(&old.worktree.path, &old) {
                            problem = Some(format!(
                                "Previous QA checkout preserved at {}. {error:#}",
                                old.worktree.path.display()
                            ));
                        }
                    }
                    Err(error) => {
                        qa::finish(&next.worktree.path, &next).with_context(|| {
                            format!(
                                "Refresh failed ({error:#}). New checkout kept at {}",
                                next.worktree.path.display()
                            )
                        })?;
                        return Err(error);
                    }
                }
            }
            GuidedQaAction::Promote { operation, proof } => {
                ensure!(
                    review.promotion.is_none(),
                    "Reconcile the previous QA promotion"
                );
                target.retire()?;
                prepared::reconcile(&record, &storage)?;
                let candidate = verified_candidate(&project, &record, &review)?;
                ensure!(
                    proof == promotion_proof(&review, &candidate)?,
                    "QA results changed. Review the current revision and destination."
                );
                review = self.guided_qa.claim_promotion(
                    &identity,
                    review.candidate.id,
                    review.generation,
                    operation,
                )?;
                receipt = Some(delivery::deliver(
                    &project,
                    &journal,
                    operation,
                    &candidate,
                    |_, _| Ok(approval(&review, &candidate)?),
                )?);
            }
            GuidedQaAction::RetryPromotion { operation } => {
                let old = receipt
                    .as_ref()
                    .filter(|receipt| receipt.operation_id == operation)
                    .context("QA promotion receipt changed")?;
                ensure!(!old.verified, "QA promotion is already verified");
                prepared::reconcile(&record, &storage)?;
                let candidate = &old.candidate;
                receipt = Some(delivery::deliver(
                    &project,
                    &journal,
                    operation,
                    candidate,
                    |_, _| {
                        let approval = approval(&review, candidate)?;
                        ensure!(
                            approval == old.approval,
                            "QA promotion authorization changed"
                        );
                        // Recheck replayed checks and notes in the delivery adapter before
                        // either ref write. A partial update may have advanced ready.
                        Ok(approval)
                    },
                )?);
            }
            GuidedQaAction::RetryCleanup { operation } => {
                ensure!(
                    receipt.as_ref().is_some_and(
                        |receipt| receipt.verified && receipt.operation_id == operation
                    ),
                    "QA delivery has not been verified"
                );
            }
            GuidedQaAction::Open | GuidedQaAction::Poll => {}
        }

        if !matches!(
            action,
            GuidedQaAction::Report { .. } | GuidedQaAction::Close
        ) {
            let update = self.update_target(&review, &mut target, &mut open_url);
            match update {
                Ok(snapshot) => review = snapshot,
                Err(error) => {
                    // Target invalidation may have been saved before cleanup failed.
                    if review.attempt.as_ref().is_some_and(|attempt| {
                        attempt.phase == AttemptPhase::Paused && attempt.ready.is_some()
                    }) {
                        review = self
                            .guided_qa
                            .snapshot(identity.project_id, reviewer_id)?
                            .context("QA review is missing")?;
                    }
                    problem = Some(format!("{error:#}"));
                }
            }
        }
        if let Some(current) = &receipt
            && current.verified
        {
            review = self.guided_qa.settle_promotion(
                &identity,
                review.candidate.id,
                current.operation_id,
                PromotionSettlement::VerifiedDelivered,
            )?;
            if matches!(
                action,
                GuidedQaAction::Promote { .. }
                    | GuidedQaAction::RetryPromotion { .. }
                    | GuidedQaAction::RetryCleanup { .. }
            ) || matches!(current.cleanup, delivery::Cleanup::Pending)
            {
                receipt = Some(delivery::retry_cleanup(
                    &project,
                    &journal,
                    current.operation_id,
                    |_| {
                        if record.checkout.worktree.path.try_exists()? {
                            prepared::reconcile(&record, &storage)?;
                        }
                        Ok(())
                    },
                )?);
            }
        }
        if let Some(current) = &receipt
            && !current.verified
            && delivery::supersede_unstarted(&project, &journal, current.operation_id)?
        {
            problem = current.problem.clone();
            review = self.guided_qa.settle_promotion(
                &identity,
                review.candidate.id,
                current.operation_id,
                PromotionSettlement::DefinitelyNotDelivered,
            )?;
            receipt = None;
        }
        let poll = matches!(action, GuidedQaAction::Poll);
        let proof = if !ended && problem.is_none() && review.promotion_blockers.is_empty() {
            let (proof, failure) =
                promotion_preview(&project, &record, &review, &mut target, poll)?;
            problem = failure;
            proof
        } else {
            target.proof = None;
            None
        };
        let cached = target.pending.filter(|(candidate, age, _)| {
            poll && *candidate == review.candidate.id && age.elapsed() < Duration::from_secs(3)
        });
        let newer_commit_count = cached.map_or_else(
            || {
                let count = pending_after(&project, &review);
                target.pending = Some((review.candidate.id, Instant::now(), count));
                count
            },
            |(_, _, count)| count,
        );
        let live = target.live.as_ref();
        Ok(GuidedQaView {
            snapshot: review,
            checkout: record.checkout,
            target_url: open_url.or_else(|| live.and_then(|target| target.url.clone())),
            instruction: live.map(|target| target.execution.guide.instruction.clone()),
            question: live.map(|target| target.execution.guide.question.clone()),
            log_path: live.map(|target| target.execution.log_path.clone()),
            manual_ready: live.is_some_and(|target| {
                target
                    .execution
                    .manual_setup_available(target.url.is_some())
            }),
            promotion_proof: proof,
            delivery: receipt.map(|receipt| GuidedQaDelivery {
                operation: receipt.operation_id,
                verified: receipt.verified,
                cleanup_pending: receipt.cleanup != delivery::Cleanup::Complete,
                problem: match receipt.cleanup {
                    delivery::Cleanup::NeedsAttention(error) => Some(error),
                    _ => receipt.problem,
                },
                local_ready: receipt.local_ready,
                origin_ready: receipt.origin_ready,
                can_review_again: receipt.can_review_again,
            }),
            problem,
            newer_commits: newer_commit_count.is_some_and(|count| count > 0),
            newer_commit_count,
            ended,
        })
    }

    pub(super) fn qa_report_process_groups(
        &self,
        project_id: Uuid,
        reviewer_id: Uuid,
        observation: &waku_protocol::qa_reports::QaReportObservation,
    ) -> anyhow::Result<Vec<i32>> {
        ensure!(
            cfg!(target_os = "macos"),
            "Tested-window capture requires macOS"
        );
        let slot = self
            .guided_qa_targets
            .lock()
            .get(&project_id)
            .cloned()
            .context("This report has no live tested window")?;
        let mut target = slot.lock();
        let review = self
            .guided_qa
            .snapshot(project_id, reviewer_id)?
            .context("The Guided QA review is unavailable")?;
        let active = review
            .attempt
            .as_ref()
            .filter(|active| {
                active.phase == AttemptPhase::Decide
                    && active.guidance.is_none()
                    && review.report_delivery.is_none()
                    && active.key.check.id == observation.check_id
                    && active.key.check.version == observation.check_version
                    && active.key.attempt_id == observation.attempt_id
                    && active.key.session_id == observation.session_id
                    && active.key.candidate_id == observation.candidate_id
                    && review.candidate.revision.candidate_sha == observation.observed_sha
            })
            .context("The original tested window is no longer active")?;
        let live = target
            .live
            .as_mut()
            .filter(|live| live.report_capture && live.execution.binding.target == active.target_id)
            .context("This report has no live tested window")?;
        let groups = live.execution.capture_groups()?;
        ensure!(!groups.is_empty(), "The tested target has closed");
        live.last_contact = Instant::now();
        Ok(groups)
    }

    fn sync_guided_repairs(
        &self,
        project: &Path,
        review: &ReviewSnapshot,
        events: &EventSink,
    ) -> anyhow::Result<()> {
        use waku_protocol::qa_reports::QaReportAction;
        let revision = &review.candidate.revision;
        let (_, links) = qa_checks::replay_with_repairs(
            project,
            &revision.pending_branch,
            &revision.ready_base,
            &revision.candidate_sha,
        )?;
        for (id, repair) in links {
            if review
                .reports
                .iter()
                .any(|report| report.report_id == id && report.attempt.check.id == repair.check_id)
            {
                self.handle_qa_report(
                    None,
                    review.identity.project_id,
                    review.identity.reviewer_id,
                    QaReportAction::LinkRepair { id, repair },
                    events,
                )?;
            }
        }
        Ok(())
    }

    fn observe(
        &self,
        review: &ReviewSnapshot,
        observation: ReviewObservation,
    ) -> anyhow::Result<ReviewSnapshot> {
        self.guided_qa
            .observe(&review.identity, review.candidate.id, observation)
    }

    fn lose_target(
        &self,
        review: &ReviewSnapshot,
        target: &mut TargetState,
    ) -> anyhow::Result<ReviewSnapshot> {
        let next = if let Some(attempt) = &review.attempt {
            self.observe(
                review,
                ReviewObservation::TargetLost {
                    attempt: attempt.key.clone(),
                    target_id: attempt.target_id,
                },
            )?
        } else {
            review.clone()
        };
        target.retire()?;
        Ok(next)
    }

    fn fail_preparation(
        &self,
        review: &ReviewSnapshot,
        reason: String,
    ) -> anyhow::Result<ReviewSnapshot> {
        let attempt = review.attempt.as_ref().context("QA attempt is missing")?;
        self.observe(
            review,
            ReviewObservation::PreparationFailed {
                attempt: attempt.key.clone(),
                target_id: attempt.target_id,
                reason,
            },
        )
    }

    fn accept_ready(
        &self,
        review: &ReviewSnapshot,
        live: &mut LiveTarget,
        receipt: prepared::ReadyReceipt,
    ) -> anyhow::Result<ReviewSnapshot> {
        live.execution.revalidate(&receipt)?;
        let attempt = review.attempt.as_ref().context("QA attempt is missing")?;
        let binding = &receipt.binding;
        ensure!(
            binding.session == review.identity.session_id
                && binding.attempt == attempt.key.attempt_id
                && binding.target == attempt.target_id
                && binding.revision == review.candidate.revision.candidate_sha
                && binding.check == attempt.key.check.id
                && binding.check_version == attempt.key.check.version,
            "QA target readiness belongs to a different attempt"
        );
        let setup = match &binding.scenario {
            Some(name) => VerifiedSetup::Scenario {
                name: name.clone(),
                version: binding.scenario_version.to_string(),
                fixture_id: binding.fixture.to_string(),
            },
            None => VerifiedSetup::Manual,
        };
        let expires_at_ms = chrono::Utc::now().timestamp_millis() + 15 * 60 * 1000;
        let review = self.observe(
            review,
            ReviewObservation::TargetReady(ReadyReceipt {
                attempt: attempt.key.clone(),
                target_id: binding.target,
                observed_sha: binding.revision.clone(),
                setup,
                expires_at_ms,
            }),
        )?;
        live.receipt = Some(receipt);
        live.execution.show_guidance();
        self.observe(
            &review,
            ReviewObservation::IssueGuidance {
                attempt: attempt.key.clone(),
                expires_at_ms,
            },
        )
    }

    fn update_target(
        &self,
        review: &ReviewSnapshot,
        target: &mut TargetState,
        open_url: &mut Option<String>,
    ) -> anyhow::Result<ReviewSnapshot> {
        // A paused attempt is resumable only while its original readiness
        // receipt and live target are both current.
        if let Some(attempt) = &review.attempt
            && attempt.phase == AttemptPhase::Paused
        {
            if attempt.ready.is_some() {
                if verify_live(target, &attempt.key).is_err() {
                    return self.lose_target(review, target);
                }
            } else {
                target.retire()?;
            }
            return Ok(review.clone());
        }
        let Some(live) = target.live.as_mut() else {
            if let Some(attempt) = &review.attempt
                && matches!(
                    attempt.phase,
                    AttemptPhase::Preparing | AttemptPhase::Guided
                )
                && review.report_delivery.is_none()
            {
                return self.lose_target(review, target);
            }
            return Ok(review.clone());
        };
        let Some(attempt) = &review.attempt else {
            if !review
                .promotion_blockers
                .contains(&ReviewBlocker::UndoPending)
            {
                target.retire()?;
            }
            return Ok(review.clone());
        };
        if review.report_delivery.is_some()
            || attempt.key.attempt_id != live.execution.binding.attempt
        {
            target.retire()?;
            return Ok(review.clone());
        }
        if attempt.phase == AttemptPhase::Preparing && live.url.is_none() {
            match live.execution.try_open_url() {
                Ok(url) => {
                    live.url = url.map(|url| url.to_string());
                    *open_url = live.url.clone();
                }
                Err(error) => {
                    let next = self.fail_preparation(review, format!("{error:#}"))?;
                    target.retire()?;
                    return Ok(next);
                }
            }
        }
        if let Some(event) = live.execution.next_event() {
            match event {
                prepared::Event::Ready(receipt) => return self.accept_ready(review, live, receipt),
                prepared::Event::ActionObserved if attempt.phase == AttemptPhase::Guided => {
                    verify_live(target, &attempt.key)?;
                    return self.guided_qa.apply(
                        review.identity.project_id,
                        review.identity.reviewer_id,
                        ReviewRequest {
                            session_id: review.identity.session_id,
                            candidate_id: review.candidate.id,
                            generation: review.generation,
                            operation_id: Uuid::new_v4(),
                            action: ReviewAction::Decide {
                                attempt: attempt.key.clone(),
                            },
                        },
                    );
                }
                prepared::Event::ReadinessUnavailable => {
                    let failed = self.fail_preparation(
                        review,
                        "The target did not verify its scenario and fixture.".into(),
                    )?;
                    target.retire()?;
                    return Ok(failed);
                }
                prepared::Event::TargetLost => return self.lose_target(review, target),
                _ => {}
            }
        }
        if live.receipt.is_none() && Instant::now() >= live.deadline {
            let failed = self.fail_preparation(
                review,
                format!(
                    "QA setup timed out. Target log at {}",
                    live.execution.log_path.display()
                ),
            )?;
            target.retire()?;
            return Ok(failed);
        }
        Ok(review.clone())
    }
}

// A window or client can disappear without executing its close handler.
fn watch_target(slot: &Arc<parking_lot::Mutex<TargetState>>, attempt: Uuid) {
    let slot = Arc::downgrade(slot);
    if let Err(error) = std::thread::Builder::new()
        .name("guided-qa-target-lifetime".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let Some(slot) = slot.upgrade() else { break };
                let mut target = slot.lock();
                let Some(live) = &target.live else { break };
                if live.execution.binding.attempt != attempt {
                    break;
                }
                if live.last_contact.elapsed() >= Duration::from_secs(10) {
                    if let Err(error) = target.retire() {
                        eprintln!("Guided QA target cleanup needs attention: {error:#}");
                    }
                    break;
                }
            }
        })
    {
        eprintln!("Could not monitor the Guided QA target lifetime: {error:#}");
    }
}

fn verify_live<'a>(
    target: &'a mut TargetState,
    key: &AttemptKey,
) -> anyhow::Result<&'a mut LiveTarget> {
    let live = target
        .live
        .as_mut()
        .filter(|live| live.execution.binding.attempt == key.attempt_id)
        .context("Restart this check to prepare a verified target")?;
    live.execution.revalidate(
        live.receipt
            .as_ref()
            .context("The target is still preparing")?,
    )?;
    Ok(live)
}

fn launch_check(check: &CheckDefinition) -> qa_checks::Check {
    qa_checks::Check {
        id: check.key.id.clone(),
        group: check.group.clone(),
        text: check.expected_outcome.clone(),
        scenario: match &check.setup {
            CheckSetup::Manual => None,
            CheckSetup::Scenario { name, .. } => Some(name.clone()),
        },
        title: Some(check.title.clone()),
        prerequisites: check.prerequisites.clone(),
        verification_paths: check.verification_paths.clone(),
        version: check.key.version,
        commits: check.linked_commits.clone(),
    }
}

fn promotion_preview(
    project: &Path,
    record: &ReviewCheckout,
    review: &ReviewSnapshot,
    target: &mut TargetState,
    poll: bool,
) -> anyhow::Result<(Option<String>, Option<String>)> {
    if let Some((candidate, generation, age, proof, problem)) = &target.proof
        && poll
        && *candidate == review.candidate.id
        && *generation == review.generation
        && age.elapsed() < Duration::from_secs(10)
    {
        return Ok((proof.clone(), problem.clone()));
    }
    let (proof, problem) = match verified_candidate(project, record, review) {
        Ok(candidate) => (Some(promotion_proof(review, &candidate)?), None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    target.proof = Some((
        review.candidate.id,
        review.generation,
        Instant::now(),
        proof.clone(),
        problem.clone(),
    ));
    Ok((proof, problem))
}

fn prepare_review(
    project: &Path,
    record: &ReviewCheckout,
    checkout: &waku_protocol::workspace::QaCheckout,
    previous: Option<&Candidate>,
) -> anyhow::Result<PreparedReview> {
    PreparedReview::from_checkout(project, checkout, Default::default(), previous)?
        .bind_launch(&record.config)
}

fn verified_candidate(
    project: &Path,
    record: &ReviewCheckout,
    review: &ReviewSnapshot,
) -> anyhow::Result<delivery::Candidate> {
    let replay = prepare_review(project, record, &record.checkout, None)?;
    ensure!(
        replay.candidate().manifest_fingerprint == review.candidate.manifest_fingerprint,
        "QA notes or destination changed. Refresh the review."
    );
    let (candidate, _) = delivery::review_candidate(project, &record.checkout)?;
    ensure!(
        candidate.revision == review.candidate.revision.candidate_sha
            && candidate.expected_ready == review.candidate.revision.ready_base
            && candidate.session_id == review.identity.session_id,
        "QA promotion no longer matches the reviewed checkout"
    );
    Ok(candidate)
}

fn approval(
    review: &ReviewSnapshot,
    candidate: &delivery::Candidate,
) -> anyhow::Result<delivery::Approval> {
    let proof_id = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            &review.identity,
            &review.candidate,
            &review.checks,
            candidate,
        ))?)
    );
    Ok(delivery::Approval {
        reviewer_id: review.identity.reviewer_id.to_string(),
        proof_id,
    })
}

fn promotion_proof(
    review: &ReviewSnapshot,
    candidate: &delivery::Candidate,
) -> anyhow::Result<String> {
    Ok(format!(
        "{}:{}",
        review.generation,
        approval(review, candidate)?.proof_id
    ))
}

fn restore_checkout_record(
    record: &mut ReviewCheckout,
    review: &ReviewSnapshot,
) -> anyhow::Result<()> {
    let revision = &review.candidate.revision;
    if record.checkout.worktree.path != review.candidate.checkout
        || record.checkout.commit.sha != revision.candidate_sha
    {
        record.checkout.worktree.path = review.candidate.checkout.clone();
        record.checkout.base_branch = revision.ready_branch.clone();
        record.checkout.qa_branch = revision.pending_branch.clone();
        record.checkout.base_sha = revision.ready_base.clone();
        if record.checkout.worktree.path.try_exists()? {
            record.checkout.commit = waku_git::git_panel::commit(
                &record.checkout.worktree.path,
                &revision.candidate_sha,
            )?;
        } else {
            record.checkout.commit.sha = revision.candidate_sha.clone();
        }
    }
    Ok(())
}

fn pending_after(project: &Path, review: &ReviewSnapshot) -> Option<usize> {
    let revision = &review.candidate.revision;
    let reference = format!("refs/heads/{}", revision.pending_branch);
    waku_git::git_commit::git_success(
        project,
        &[
            "merge-base",
            "--is-ancestor",
            &revision.candidate_sha,
            &reference,
        ],
    )
    .ok()?;
    let range = format!("{}..{reference}", revision.candidate_sha);
    waku_git::git_commit::git_stdout(project, &["rev-list", "--count", &range])
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use waku_git::git_commit::git_stdout;
    use waku_server::Backend as _;

    struct TestRoot(std::path::PathBuf);
    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn guided_qa_rpc_promotes_only_the_reviewed_sha_and_recovers_delivery() -> anyhow::Result<()> {
        for sync in [false, true] {
            let root =
                TestRoot(std::env::temp_dir().join(format!("guided-qa-rpc-{}", Uuid::new_v4())));
            let (backend, agent) = super::super::tests::surface_test_backend(&root.0);
            let project = root.0.join("repo");
            let remote = root.0.join("origin.git");
            std::fs::create_dir(&remote)?;
            let git = |args: &[&str]| git_stdout(&project, args);
            git_stdout(&remote, &["init", "--bare", "-b", "main"])?;
            git(&["init", "-b", "main"])?;
            git(&["config", "user.name", "QA Fixture"])?;
            git(&["config", "user.email", "qa@example.test"])?;
            git(&["commit", "--allow-empty", "-m", "base"])?;
            let base = git(&["rev-parse", "HEAD"])?;
            git(&[
                "remote",
                "add",
                "origin",
                remote.to_str().context("Fixture path")?,
            ])?;
            git(&["push", "origin", "main"])?;
            git(&["remote", "set-head", "origin", "main"])?;
            let branches = qa_checks::Branches {
                pending: "pending".into(),
                ready: "ready".into(),
                sync,
            };
            branches.configure(&project)?;
            git(&["switch", "pending"])?;
            git(&["commit", "--allow-empty", "-m", "earlier"])?;
            let earlier = git(&["rev-parse", "HEAD"])?;
            git(&["commit", "--allow-empty", "-m", "tested"])?;
            let tested = git(&["rev-parse", "HEAD"])?;
            assert!(
                qa::start(&project, "pending").is_err(),
                "missing notes are not an empty review"
            );
            qa_checks::attach(&project, &branches, &base, &earlier)?;
            qa_checks::attach(&project, &branches, &earlier, &tested)?;
            branches.publish(&project)?;
            let checkout = qa::start(&project, "pending")?;
            let session_id = checkout.session_id.context("Fixture session")?;
            let project_id = backend.task_state.lock().projects[0].id;
            let mut record = ReviewCheckout {
                session_id,
                project_id,
                checkout,
                config: waku_protocol::workspace::QaConfig {
                    branch: "pending".into(),
                    ready_branch: "ready".into(),
                    local_only: !sync,
                    ..Default::default()
                },
            };
            let call = |record: &ReviewCheckout, action, caller| -> anyhow::Result<GuidedQaView> {
                let payload = backend.handle(
                    waku_protocol::Request {
                        request_id: Uuid::new_v4(),
                        session_id: Uuid::nil(),
                        runtime_id: Uuid::nil(),
                        command: waku_protocol::Command::GuidedQa {
                            record: record.clone(),
                            action,
                        },
                    },
                    EventSink::detached(),
                    caller,
                )?;
                match payload {
                    ResponsePayload::GuidedQa { view } => Ok(*view),
                    _ => bail!("Unexpected QA response"),
                }
            };
            assert!(call(&record, GuidedQaAction::Open, Some(agent)).is_err());
            let opened = call(&record, GuidedQaAction::Open, None)?;
            assert!(opened.snapshot.checks.is_empty());
            assert!(opened.snapshot.attempt.is_none());
            let proof = opened.promotion_proof.context("Verified empty review")?;
            let attempted = record.checkout.worktree.path.clone();
            std::fs::write(attempted.join("dirty"), "keep")?;
            let operation = Uuid::new_v4();
            assert!(
                call(
                    &record,
                    GuidedQaAction::Promote {
                        operation,
                        proof: proof.clone()
                    },
                    None
                )
                .is_err()
            );
            assert_eq!(std::fs::read_to_string(attempted.join("dirty"))?, "keep");
            assert_eq!(git(&["rev-parse", "ready"])?, base);
            std::fs::remove_file(attempted.join("dirty"))?;
            record.checkout = call(&record, GuidedQaAction::Open, None)?.checkout;
            #[cfg(unix)]
            if !sync {
                use std::os::unix::fs::PermissionsExt as _;
                let hook = project.join(".git/hooks/reference-transaction");
                std::fs::write(&hook, "#!/bin/sh\ntest \"$1\" != prepared\n")?;
                std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700))?;
                let original = call(&record, GuidedQaAction::Poll, None)?
                    .promotion_proof
                    .context("Original promotion proof")?;
                let rejected_id = Uuid::new_v4();
                let rejected = call(
                    &record,
                    GuidedQaAction::Promote {
                        operation: rejected_id,
                        proof: original.clone(),
                    },
                    None,
                )?;
                let rejected_receipt = rejected.delivery.context("Rejected delivery receipt")?;
                assert!(rejected_receipt.can_review_again, "{rejected_receipt:?}");
                assert_eq!(
                    rejected_receipt.local_ready,
                    RefObservation::At(base.clone())
                );
                assert_eq!(rejected_receipt.origin_ready, None);
                std::fs::remove_file(hook)?;
                git(&["update-ref", "refs/heads/ready", &earlier, &base])?;
                let stale = call(
                    &record,
                    GuidedQaAction::RetryPromotion {
                        operation: rejected_id,
                    },
                    None,
                )?;
                let stale_receipt = stale.delivery.context("Stale delivery receipt")?;
                assert_eq!(
                    stale_receipt.local_ready,
                    RefObservation::At(earlier.clone())
                );
                assert!(stale_receipt.can_review_again);
                let refreshed = call(
                    &record,
                    GuidedQaAction::ReviewPromotionAgain {
                        operation: rejected_id,
                    },
                    None,
                )?;
                assert!(refreshed.delivery.is_none());
                assert!(refreshed.snapshot.promotion.is_none());
                assert_eq!(refreshed.snapshot.candidate.revision.ready_base, earlier);
                assert_eq!(refreshed.snapshot.candidate.revision.candidate_sha, tested);
                assert_ne!(
                    refreshed.promotion_proof.as_deref(),
                    Some(original.as_str())
                );
                assert!(refreshed.promotion_proof.is_some());
                assert_eq!(git(&["rev-parse", "ready"])?, earlier);
                assert!(!attempted.exists());
                record.checkout = refreshed.checkout;
                assert!(
                    call(
                        &record,
                        GuidedQaAction::Promote {
                            operation: Uuid::new_v4(),
                            proof: original,
                        },
                        None,
                    )
                    .is_err()
                );
                assert!(
                    call(
                        &record,
                        GuidedQaAction::RetryPromotion {
                            operation: rejected_id
                        },
                        None,
                    )
                    .is_err()
                );
            }
            qa_checks::cli(
                &project,
                &[
                    "add".into(),
                    "--text".into(),
                    "Inspect the isolated fixture".into(),
                ],
            )?;
            git(&["commit", "--allow-empty", "-m", "queued later"])?;
            let queued = git(&["rev-parse", "HEAD"])?;
            qa_checks::attach(&project, &branches, &tested, &queued)?;
            branches.publish(&project)?;
            let proof = call(&record, GuidedQaAction::Poll, None)?
                .promotion_proof
                .context("Rechecked results")?;
            let delivered = call(&record, GuidedQaAction::Promote { operation, proof }, None)?;
            let receipt = delivered.delivery.context("Promotion receipt")?;
            assert!(receipt.verified, "{:?}", receipt.problem);
            assert_eq!(receipt.local_ready, RefObservation::At(tested.clone()));
            assert_eq!(
                receipt.origin_ready,
                sync.then(|| RefObservation::At(tested.clone()))
            );
            assert!(!receipt.cleanup_pending);
            assert!(delivered.newer_commits);
            assert!(!record.checkout.worktree.path.exists());
            assert_eq!(git(&["rev-parse", "ready"])?, tested);
            assert_eq!(git(&["rev-parse", "pending"])?, queued);
            assert_eq!(git(&["rev-parse", "main"])?, base);
            let remote_ready = git_stdout(
                &remote,
                &["for-each-ref", "--format=%(objectname)", "refs/heads/ready"],
            )?;
            assert_eq!(remote_ready, if sync { tested.as_str() } else { "" });
            let restored = call(&record, GuidedQaAction::Open, None)?;
            assert!(
                restored
                    .delivery
                    .is_some_and(|receipt| receipt.verified && receipt.operation == operation)
            );
            let next = qa::start(&project, "pending")?;
            record.session_id = next.session_id.context("Next session ID")?;
            record.checkout = next;
            record.config.open_targets = "Fixture=/bin/sleep 60".into();
            let next = call(&record, GuidedQaAction::Open, None)?;
            assert_eq!(next.snapshot.candidate.revision.ready_base, tested);
            assert_eq!(next.snapshot.candidate.revision.candidate_sha, queued);
            assert!(next.snapshot.attempt.is_none());
            assert!(next.promotion_proof.is_none());
            let key = next.snapshot.checks[0].definition.key.clone();
            let apply = |view: &GuidedQaView, action| {
                call(
                    &record,
                    GuidedQaAction::Apply(ReviewRequest {
                        session_id: view.snapshot.identity.session_id,
                        candidate_id: view.snapshot.candidate.id,
                        generation: view.snapshot.generation,
                        operation_id: Uuid::new_v4(),
                        action,
                    }),
                    None,
                )
            };
            let parked = apply(
                &next,
                ReviewAction::Later {
                    check: key.clone(),
                    reason: None,
                },
            )?;
            assert!(matches!(
                parked.snapshot.checks[0].status,
                CheckStatus::Deferred { .. }
            ));
            let restored = call(&record, GuidedQaAction::Open, None)?;
            assert!(restored.snapshot.attempt.is_none());
            assert!(matches!(
                restored.snapshot.checks[0].status,
                CheckStatus::Deferred { .. }
            ));
            let runnable = apply(&restored, ReviewAction::MakeReady { check: key.clone() })?;
            if cfg!(unix) && !sync {
                let starting = apply(
                    &runnable,
                    ReviewAction::Start {
                        check: key,
                        target_id: Uuid::new_v4(),
                    },
                )?;
                let attempt = starting
                    .snapshot
                    .attempt
                    .as_ref()
                    .context("Reserved fixture attempt")?
                    .key
                    .clone();
                assert!(
                    apply(
                        &starting,
                        ReviewAction::Done {
                            attempt: attempt.clone()
                        }
                    )
                    .is_err()
                );
                assert!(
                    call(
                        &record,
                        GuidedQaAction::VerifyManual {
                            attempt: attempt.clone(),
                            revision: tested.clone()
                        },
                        None
                    )
                    .is_err()
                );
                let guided = call(
                    &record,
                    GuidedQaAction::VerifyManual {
                        attempt: attempt.clone(),
                        revision: queued.clone(),
                    },
                    None,
                )?;
                let pause = || ReviewAction::Pause {
                    attempt: attempt.clone(),
                };
                let resume = || ReviewAction::Resume {
                    attempt: attempt.clone(),
                };
                let paused = apply(&guided, pause())?;
                let polled = call(&record, GuidedQaAction::Poll, None)?;
                assert_eq!(paused.snapshot.generation, polled.snapshot.generation);
                let paused = polled;
                let active = paused.snapshot.attempt.as_ref().context("Paused attempt")?;
                assert_eq!(active.key, attempt);
                assert_eq!(active.phase, AttemptPhase::Paused);
                assert!(active.ready.is_some());
                assert!(active.guidance.is_none());
                let resumed = apply(&paused, resume())?;
                let active = resumed
                    .snapshot
                    .attempt
                    .as_ref()
                    .context("Resumed attempt")?;
                let original = guided.snapshot.attempt.as_ref().context("Guided attempt")?;
                assert_eq!(active.key, original.key);
                assert_eq!(active.target_id, original.target_id);
                assert_eq!(active.ready, original.ready);
                assert_eq!(active.phase, AttemptPhase::Guided);
                assert!(active.guidance.is_some());
                assert_ne!(active.guidance, original.guidance);
                let decide = apply(
                    &resumed,
                    ReviewAction::Decide {
                        attempt: attempt.clone(),
                    },
                )?;
                let provisional = apply(
                    &decide,
                    ReviewAction::Done {
                        attempt: attempt.clone(),
                    },
                )?;
                assert!(
                    provisional
                        .snapshot
                        .promotion_blockers
                        .contains(&ReviewBlocker::UndoPending)
                );
                assert!(provisional.promotion_proof.is_none());
                let undone = apply(
                    &provisional,
                    ReviewAction::Undo {
                        attempt: attempt.clone(),
                    },
                )?;
                assert!(
                    undone
                        .snapshot
                        .attempt
                        .as_ref()
                        .is_some_and(|active| active.phase == AttemptPhase::Decide)
                );
                let paused = apply(&undone, pause())?;
                // Simulate the lifetime watcher cleaning up after the last
                // poll, before the reviewer activates the displayed Resume.
                backend.guided_qa_targets.lock()[&project_id]
                    .lock()
                    .retire()?;
                let lost = apply(&paused, resume())?;
                let active = lost.snapshot.attempt.as_ref().context("Lost attempt")?;
                assert_eq!(active.key, attempt);
                assert_eq!(active.phase, AttemptPhase::Paused);
                assert!(active.ready.is_none());
                assert!(active.guidance.is_none());
                assert!(lost.problem.is_some());
                let target_id = Uuid::new_v4();
                let restarted = apply(&lost, ReviewAction::Restart { attempt, target_id })?;
                let active = restarted.snapshot.attempt.as_ref().context("New attempt")?;
                assert_ne!(active.key, original.key);
                assert_eq!(active.target_id, target_id);
                assert_eq!(active.phase, AttemptPhase::Preparing);
                call(&record, GuidedQaAction::Close, None)?;
            }
            qa::finish(&record.checkout.worktree.path, &record.checkout)?;
        }
        Ok(())
    }
}
