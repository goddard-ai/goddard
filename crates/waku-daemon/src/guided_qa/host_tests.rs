use super::*;
use manifest::ChangedPaths;
use std::collections::{HashMap, HashSet};
use waku_git::git_commit::git_stdout;

struct Fixture {
    directory: PathBuf,
    identity: ReviewIdentity,
    store: ReviewStore,
}

impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!("goddard-guided-qa-{}", Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let identity = ReviewIdentity {
            project_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            reviewer_id: Uuid::new_v4(),
        };
        let store = ReviewStore::new(&directory);
        Self {
            directory,
            identity,
            store,
        }
    }

    fn review(&self, checks: Vec<CheckDefinition>) -> ReviewSnapshot {
        self.store
            .create(self.identity.clone(), prepared("one", checks, None))
            .unwrap()
    }

    fn execute(
        &self,
        snapshot: &ReviewSnapshot,
        action: ReviewAction,
        now: i64,
    ) -> anyhow::Result<ReviewSnapshot> {
        self.store.apply_at(
            self.identity.project_id,
            self.identity.reviewer_id,
            request(snapshot, action),
            Some(now),
        )
    }

    fn decide(&self, snapshot: &ReviewSnapshot, check: CheckKey, now: i64) -> ReviewSnapshot {
        let started = self
            .execute(
                snapshot,
                ReviewAction::Start {
                    check,
                    target_id: Uuid::new_v4(),
                },
                now,
            )
            .unwrap();
        let attempt = started.attempt.unwrap();
        let ready = ReadyReceipt {
            attempt: attempt.key.clone(),
            target_id: attempt.target_id,
            observed_sha: snapshot.candidate.revision.candidate_sha.clone(),
            setup: VerifiedSetup::Manual,
            expires_at_ms: now + 60_000,
        };
        let mut wrong = ready.clone();
        wrong.observed_sha = "stale".into();
        assert!(
            self.observe(snapshot, ReviewObservation::TargetReady(wrong))
                .is_err()
        );
        let guided = self
            .observe(snapshot, ReviewObservation::TargetReady(ready))
            .unwrap();
        self.execute(
            &guided,
            ReviewAction::Decide {
                attempt: attempt.key,
            },
            now,
        )
        .unwrap()
    }

    fn observe(
        &self,
        snapshot: &ReviewSnapshot,
        observation: ReviewObservation,
    ) -> anyhow::Result<ReviewSnapshot> {
        self.store
            .observe(&self.identity, snapshot.candidate.id, observation)
    }

    fn finalize(&self, snapshot: &ReviewSnapshot, id: &str) -> ReviewSnapshot {
        let now = clock_ms();
        let decision = self.decide(snapshot, key(id), now);
        let attempt = decision.attempt.as_ref().unwrap().key.clone();
        self.execute(&decision, ReviewAction::Done { attempt }, now)
            .unwrap();
        self.store
            .transact(self.identity.project_id, Some(now + 3_000), |_, _| {
                Ok(false)
            })
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn prepared(
    sha: &str,
    checks: Vec<CheckDefinition>,
    changed: Option<ChangedPaths>,
) -> PreparedReview {
    PreparedReview::new(
        Revision {
            ready_base: "base".into(),
            candidate_sha: sha.into(),
            pending_branch: "pending".into(),
            ready_branch: "ready".into(),
            destination: Destination::Local,
        },
        PathBuf::from("/isolated"),
        checks,
        changed,
    )
    .unwrap()
}

fn key(id: &str) -> CheckKey {
    CheckKey {
        id: id.into(),
        version: 1,
    }
}

fn check(id: &str, prerequisites: &[&str]) -> CheckDefinition {
    CheckDefinition {
        key: key(id),
        group: "Group".into(),
        title: id.into(),
        expected_outcome: "Expected behavior".into(),
        setup: CheckSetup::Manual,
        linked_commits: Vec::new(),
        prerequisites: prerequisites.iter().map(|id| (*id).to_owned()).collect(),
        verification_paths: Some(vec![format!("src/{id}")]),
    }
}

fn request(snapshot: &ReviewSnapshot, action: ReviewAction) -> ReviewRequest {
    ReviewRequest {
        session_id: snapshot.identity.session_id,
        candidate_id: snapshot.candidate.id,
        generation: snapshot.generation,
        operation_id: Uuid::new_v4(),
        action,
    }
}

#[test]
fn provisional_undo_blocks_actions_and_restart_finalizes_once() {
    let fixture = Fixture::new();
    let initial = fixture.review(vec![check("pin", &[]), check("unpin", &["pin"])]);
    assert_eq!(initial.next_runnable(), Some(&key("pin")));
    assert!(initial.attempt.is_none());
    let now = clock_ms();
    let decide = fixture.decide(&initial, key("pin"), now);
    let attempt = decide.attempt.as_ref().unwrap().key.clone();
    let done = request(
        &decide,
        ReviewAction::Done {
            attempt: attempt.clone(),
        },
    );
    let pending = fixture
        .store
        .apply_at(
            initial.identity.project_id,
            initial.identity.reviewer_id,
            done.clone(),
            Some(now),
        )
        .unwrap();
    let retry = fixture
        .store
        .apply_at(
            initial.identity.project_id,
            initial.identity.reviewer_id,
            done,
            Some(now + 1),
        )
        .unwrap();
    assert_eq!(retry, pending);
    assert!(pending.next_runnable().is_none());
    assert!(
        pending
            .promotion_blockers
            .contains(&ReviewBlocker::UndoPending)
    );
    assert!(
        fixture
            .store
            .claim_promotion(
                &initial.identity,
                initial.candidate.id,
                pending.generation,
                Uuid::new_v4()
            )
            .is_err()
    );
    assert!(
        fixture
            .store
            .refresh(
                &initial.identity,
                initial.candidate.id,
                pending.generation,
                prepared("two", Vec::new(), None)
            )
            .is_err()
    );
    let undone = fixture
        .execute(
            &pending,
            ReviewAction::Undo {
                attempt: attempt.clone(),
            },
            now + 2_999,
        )
        .unwrap();
    assert_eq!(undone.attempt.unwrap().phase, AttemptPhase::Decide);
    let fresh = fixture
        .store
        .snapshot(initial.identity.project_id, initial.identity.reviewer_id)
        .unwrap()
        .unwrap();
    fixture
        .execute(
            &fresh,
            ReviewAction::Done {
                attempt: attempt.clone(),
            },
            now,
        )
        .unwrap();
    let reopened = ReviewStore::new(&fixture.directory);
    let saved = reopened
        .transact(initial.identity.project_id, Some(now + 2_999), |_, _| {
            Ok(false)
        })
        .unwrap();
    let undone = reopened
        .apply_at(
            initial.identity.project_id,
            initial.identity.reviewer_id,
            request(
                &saved,
                ReviewAction::Undo {
                    attempt: attempt.clone(),
                },
            ),
            Some(now + 2_999),
        )
        .unwrap();
    assert_eq!(undone.attempt.unwrap().phase, AttemptPhase::Paused);
    assert!(
        undone
            .promotion_blockers
            .contains(&ReviewBlocker::VerifyCheckout)
    );

    // In a new review, an out-of-window Undo cannot prevent expiry persistence.
    let fixture = Fixture::new();
    let initial = fixture.review(vec![check("pin", &[])]);
    let decide = fixture.decide(&initial, key("pin"), now);
    let attempt = decide.attempt.as_ref().unwrap().key.clone();
    let pending = fixture
        .execute(
            &decide,
            ReviewAction::Done {
                attempt: attempt.clone(),
            },
            now,
        )
        .unwrap();
    assert!(
        fixture
            .execute(&pending, ReviewAction::Undo { attempt }, now + 3_000)
            .is_err()
    );
    let expired = fixture
        .store
        .snapshot(initial.identity.project_id, initial.identity.reviewer_id)
        .unwrap()
        .unwrap();
    assert!(expired.promotion_blockers.is_empty());
    assert!(matches!(
        expired.checks[0].status,
        CheckStatus::Passed { .. }
    ));
    assert_eq!(expired.generation, pending.generation + 1);
    let reset = fixture
        .execute(
            &expired,
            ReviewAction::Retest { check: key("pin") },
            now + 3_001,
        )
        .unwrap();
    assert!(matches!(
        reset.checks[0].status,
        CheckStatus::RetestRequired { .. }
    ));
    assert_eq!(reset.verdict_history.len(), 1);
}

#[test]
fn report_lock_survives_restart_and_dependents_reopen_conservatively() {
    let fixture = Fixture::new();
    let checks = vec![
        check("pin", &[]),
        check("unpin", &["pin"]),
        check("unrelated", &[]),
    ];
    let snapshot = fixture.review(checks.clone());
    let snapshot = fixture.finalize(&snapshot, "unrelated");
    let snapshot = fixture.decide(&snapshot, key("pin"), clock_ms());
    let attempt = snapshot.attempt.as_ref().unwrap().key.clone();
    let report_id = Uuid::new_v4();
    let failed_id = Uuid::new_v4();
    fixture
        .observe(
            &snapshot,
            ReviewObservation::BeginReportDelivery {
                attempt: attempt.clone(),
                report_id,
                delivery_id: failed_id,
            },
        )
        .unwrap();
    fixture
        .observe(
            &snapshot,
            ReviewObservation::ReportNotDelivered {
                report_id,
                delivery_id: failed_id,
            },
        )
        .unwrap();
    let delivery_id = Uuid::new_v4();
    let delivery = fixture
        .observe(
            &snapshot,
            ReviewObservation::BeginReportDelivery {
                attempt,
                report_id,
                delivery_id,
            },
        )
        .unwrap();
    let replayed_failure = fixture
        .observe(
            &snapshot,
            ReviewObservation::ReportNotDelivered {
                report_id,
                delivery_id: failed_id,
            },
        )
        .unwrap();
    assert_eq!(replayed_failure, delivery);
    assert!(
        delivery
            .promotion_blockers
            .contains(&ReviewBlocker::ReportDeliveryPending)
    );

    let reopened = ReviewStore::new(&fixture.directory);
    let saved = reopened
        .snapshot(fixture.identity.project_id, fixture.identity.reviewer_id)
        .unwrap()
        .unwrap();
    assert_eq!(saved.report_delivery.unwrap().report_id, report_id);
    let boss_message_id = Uuid::new_v4();
    let recorded = reopened
        .observe(
            &fixture.identity,
            snapshot.candidate.id,
            ReviewObservation::ReportRecorded {
                report_id,
                delivery_id,
                boss_message_id,
            },
        )
        .unwrap();
    assert!(matches!(
        recorded.checks[0].status,
        CheckStatus::NeedsRepair { .. }
    ));
    assert!(matches!(
        recorded.checks[1].status,
        CheckStatus::Blocked { .. }
    ));
    assert_eq!(recorded.reports[0].boss_message_id, boss_message_id);
    assert_eq!(recorded.reports[0].observed_sha, "one");
    let mut repairs = checks;
    repairs[0].key.version = 2;
    let refreshed = reopened
        .refresh(
            &fixture.identity,
            recorded.candidate.id,
            recorded.generation,
            prepared(
                "two",
                repairs,
                Some(ChangedPaths {
                    from: "one".into(),
                    paths: HashSet::from([PathBuf::from("src/pin")]),
                }),
            ),
        )
        .unwrap();
    assert!(matches!(
        refreshed.checks[0].status,
        CheckStatus::RetestRequired { .. }
    ));
    assert!(matches!(
        refreshed.checks[1].status,
        CheckStatus::Blocked { .. }
    ));
    let CheckStatus::Passed { pass } = &refreshed.checks[2].status else {
        panic!("expected unrelated carry")
    };
    assert_eq!((&*pass.observed_sha, &*pass.qualifying_sha), ("one", "two"));
    assert_eq!(refreshed.reports[0].observed_sha, "one");
    assert!(
        reopened
            .observe(
                &fixture.identity,
                recorded.candidate.id,
                ReviewObservation::CheckoutLost
            )
            .is_err()
    );
}

#[test]
fn refresh_requires_unchanged_prerequisites_and_deferred_checks_stay_parked() {
    let fixture = Fixture::new();
    let checks = vec![
        check("pin", &[]),
        check("unpin", &["pin"]),
        check("other", &[]),
    ];
    let snapshot = fixture.review(checks.clone());
    let snapshot = fixture.finalize(&snapshot, "pin");
    let snapshot = fixture.finalize(&snapshot, "unpin");
    let deferred = fixture
        .execute(
            &snapshot,
            ReviewAction::Later {
                check: key("other"),
                reason: Some("Later".into()),
            },
            clock_ms(),
        )
        .unwrap();
    assert!(deferred.next_runnable().is_none());
    let refreshed = fixture
        .store
        .refresh(
            &fixture.identity,
            deferred.candidate.id,
            deferred.generation,
            prepared(
                "two",
                checks,
                Some(ChangedPaths {
                    from: "one".into(),
                    paths: HashSet::from([PathBuf::from("src/pin")]),
                }),
            ),
        )
        .unwrap();
    assert!(matches!(
        refreshed.checks[0].status,
        CheckStatus::RetestRequired { .. }
    ));
    assert!(matches!(
        refreshed.checks[1].status,
        CheckStatus::Blocked { .. }
    ));
    assert!(matches!(
        refreshed.checks[2].status,
        CheckStatus::Deferred { .. }
    ));
    assert_eq!(refreshed.verdict_history.len(), 2);
    let cyclic = PreparedReview::new(
        refreshed.candidate.revision,
        refreshed.candidate.checkout,
        vec![check("pin", &["unpin"]), check("unpin", &["pin"])],
        None,
    );
    assert!(cyclic.is_err());
}

#[test]
fn git_replay_verifies_empty_manifests_and_intervening_paths() {
    let fixture = Fixture::new();
    let project = fixture.directory.join("repo");
    let checkout = fixture.directory.join("checkout");
    std::fs::create_dir(&project).unwrap();
    let git = |args: &[&str]| git_stdout(&project, args).unwrap();
    git(&["init", "-b", "ready"]);
    git(&["config", "user.name", "QA Test"]);
    git(&["config", "user.email", "qa@example.test"]);
    git(&["commit", "--allow-empty", "-m", "ready"]);
    let base = git(&["rev-parse", "HEAD"]);
    git(&["switch", "-c", "pending"]);
    git(&["commit", "--allow-empty", "-m", "candidate"]);
    let candidate = git(&["rev-parse", "HEAD"]);
    git(&[
        "config",
        "goddard.qaBranches",
        r#"{"pending":"pending","ready":"ready","sync":false}"#,
    ]);
    git(&[
        "worktree",
        "add",
        "--detach",
        checkout.to_str().unwrap(),
        &candidate,
    ]);
    let revision = Revision {
        ready_base: base,
        candidate_sha: candidate.clone(),
        pending_branch: "pending".into(),
        ready_branch: "ready".into(),
        destination: Destination::Local,
    };
    let replay =
        || PreparedReview::replay(&project, &checkout, revision.clone(), HashMap::new(), None);
    assert!(replay().is_err());
    git(&[
        "notes",
        "--ref=refs/notes/goddard/checks/pending",
        "add",
        "-m",
        r#"{"version":1,"changes":[]}"#,
        &candidate,
    ]);
    let verified = replay().unwrap();
    let review = fixture
        .store
        .create(fixture.identity.clone(), verified)
        .unwrap();
    assert!(review.checks.is_empty());
    assert!(review.promotion_blockers.is_empty());
    std::fs::write(checkout.join("untracked"), "preserve this").unwrap();
    assert!(replay().is_err());
    assert!(checkout.join("untracked").exists());
    std::fs::remove_file(checkout.join("untracked")).unwrap();

    std::fs::write(project.join("Changed.txt"), "changed").unwrap();
    git(&["add", "Changed.txt"]);
    git(&["commit", "-m", "change scope"]);
    git(&["rm", "Changed.txt"]);
    git(&["commit", "-m", "revert scope"]);
    let tip = git(&["rev-parse", "HEAD"]);
    for sha in git(&["rev-list", &format!("{candidate}..{tip}")]).lines() {
        git(&[
            "notes",
            "--ref=refs/notes/goddard/checks/pending",
            "add",
            "-m",
            r#"{"version":1,"changes":[]}"#,
            sha,
        ]);
    }
    git_stdout(&checkout, &["checkout", "--detach", &tip]).unwrap();
    let refreshed = PreparedReview::replay(
        &project,
        &checkout,
        Revision {
            candidate_sha: tip,
            ..revision
        },
        HashMap::new(),
        Some(&review.candidate),
    )
    .unwrap();
    let paths = refreshed.changed.unwrap().paths;
    assert_eq!(paths, HashSet::from([PathBuf::from("changed.txt")]));
}

#[test]
fn promotion_claim_freezes_the_review_until_verified_settlement() {
    let fixture = Fixture::new();
    let initial = fixture.review(vec![check("pin", &[])]);
    let review = fixture.finalize(&initial, "pin");
    let operation = Uuid::new_v4();
    let claim = fixture
        .store
        .claim_promotion(
            &fixture.identity,
            review.candidate.id,
            review.generation,
            operation,
        )
        .unwrap();
    assert!(
        claim
            .promotion_blockers
            .contains(&ReviewBlocker::PromotionPending)
    );
    assert!(
        fixture
            .execute(
                &claim,
                ReviewAction::Retest { check: key("pin") },
                clock_ms()
            )
            .is_err()
    );
    let reopened = ReviewStore::new(&fixture.directory);
    let resumed = reopened
        .claim_promotion(
            &fixture.identity,
            review.candidate.id,
            review.generation,
            operation,
        )
        .unwrap();
    assert!(
        resumed
            .promotion_blockers
            .contains(&ReviewBlocker::PromotionPending)
    );
    let settled = reopened
        .settle_promotion(
            &fixture.identity,
            review.candidate.id,
            operation,
            PromotionSettlement::VerifiedDelivered,
        )
        .unwrap();
    assert!(
        settled
            .promotion_blockers
            .contains(&ReviewBlocker::AlreadyDelivered)
    );
    assert!(
        reopened
            .settle_promotion(
                &fixture.identity,
                review.candidate.id,
                operation,
                PromotionSettlement::DefinitelyNotDelivered
            )
            .is_err()
    );
}
