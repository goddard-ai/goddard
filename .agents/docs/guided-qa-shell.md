# Guided QA desktop shell integration

The shell runs inside the existing QA window at its existing dimensions. The
`QaWindow.guided` mount is intentionally empty in the desktop unit. Install it
only after the authoritative controller can prepare and revalidate attempts,
handle durable verdicts and reports, and authorize and verify promotion.

## Controller boundary

- Construct `GuidedShell::new(snapshot, cx)` and retain the GPUI entity in
  `QaWindow.guided` before `initialize_qa_window`. Subscribe to `Request`
  from that entity with access to the QA window. Each request carries a request
  ID, session, candidate SHA and loaded manifest identity. Check actions carry
  check ID and note version
  or an attempt ID bound to that check. Recheck the scope and native operation
  invariants in the controller and daemon. The snapshot alone grants no
  authority to mutate Git, send a report, or record a pass.
- Provide an ordered list of required checks with stable keys, short titles,
  full instructions, and status and reasons from the controller. The desktop
  groups rows by the first occurrence of each group and follows that order for
  automatic advance.
  Publish `Phase::Loading` until the candidate is known and `Phase::Recovery`
  with a reason for missing notes, dirty checkouts, startup failure, or other
  unsafe preconditions. Use `Phase::Decide` only with a currently verified
  ready receipt. An old scenario acknowledgment is insufficient. Only offer
  `VerifyManualSetup` where the controller can verify the manually prepared
  target. That action does not record a verdict.
- Drive screen changes with `update_review`. Pass `visible = false` while
  terminal, settings, or another overlay covers the shell. A normal poll uses
  `Update::Snapshot`. A handled or refused action that leaves the phase
  unchanged uses `Update::Settled` to release the local action lock.
  An ordinary restore uses `Update::Restored` after reconciliation, with
  `Phase::Checklist` for a safe saved session. It resets selection. Publish
  recovery or a pending operation phase if reconciliation is incomplete.
- For Done, publish `Phase::Undo` and `ProvisionalPass` as soon as the daemon
  durably accepts the decision. The authority owns the three-second expiration
  and the rules for restoring a verified attempt or requiring a restart.
  At foreground expiration, publish `Phase::Checklist` and `Passed` with
  `Update::DoneFinalized(attempt.id)`. A persisted or offscreen expiry updates
  progress without launching. After a successful link, publish
  `Phase::Checklist` and `NeedsRepair` with `Update::ReportLinked(attempt.id)`.
  That update is emitted only after the report receipt and check state have
  been durably linked. These two foreground transitions emit one Start
  request for the next runnable check, or open results if there is none.
  Later publishes `Update::Deferred`, preselects the next runnable row when
  present, and never emits Start.
- For the report editor, install an attempt-bound `AnyView` via
  `set_report` and publish `Phase::Report` for that attempt. The editor owns
  text focus, draft persistence, media review, and delivery. Keep the report
  phase while delivery is uncertain and publish a reconciled snapshot before
  advancing. Controllers must provide an editor-safe Back action that
  preserves drafts. A report view mounted for another attempt is ignored.
- Route header Open through `Action::OpenTarget` with the active verified
  attempt. Use the prepared target instead of invoking the legacy free-form
  launch path. Header Refresh, End session and QA settings saves also emit
  controller requests. The existing settings form can collect the values.
  The controller must validate any changed configuration, update the existing
  session record used by the header, and invalidate stale authority. It owns
  checkout and process cleanup, including window close reconciliation.
- Populate `Snapshot.promotion` only after review eligibility has been verified,
  including a replay-verified empty manifest, a current ready tip and a valid
  destination. Results renders that authorized destination, the candidate
  SHA, expected ready tip, unresolved checks and reasons. Use a display-safe
  destination that excludes credentials. Route its single Promote request through
  the new daemon operation with that exact revision, destination and expected
  ready tip. Keep the old promotion method out of the Guided QA route. Publish
  `Phase::Promoting` while reconciling and `Phase::Verified` only after the
  required refs are verified. A retryable partial delivery uses
  `Phase::PromotionRecovery` with the existing operation ID. Verify the safe
  unfinished steps before allowing that retry. Return to ordinary results for
  a fresh Promote action when the authorized revision, destination or tip
  changes. After verified delivery, the controller owns
  opening the next candidate or returning to Boss with the receipt. Cleanup
  retry must preserve the promotion receipt.
- Publish `qa_progress` and update the parent's `qa_results_available` only
  from authoritative controller snapshots. Counts alone never set the
  results affordance. The contextual entry opens results in a live guided
  window when available. If providing this entry for a closed, saved review,
  retain the explicit entry intent through the open/reconcile path and open
  results only after eligibility is verified again. Ordinary Resume stays
  in the checklist. Closing a QA window clears its live entry cache.

## Focused verification after wiring

1. At 480 × 560, confirm the project label, Dev server status and Open remain
   visible, and reach Refresh, Details, QA settings and Stay on top from QA tools.
2. Tab to the checklist and use arrows, Home and End. Check that selection
   scrolls into view and activates only with Return or Start check. Press Return
   in the report editor and confirm it stays in the editor.
3. Use Done, Undo and Retest. Let a pass finalize in the foreground and check
   that the next runnable item prepares once. Repeat with a linked report,
   Later, and ordinary restore. Check that Later and restore never launch.
4. Open results with blocked items, an unverified empty list, and a verified
   empty manifest. Only the verified eligible candidate should offer Promote.
   Verify one Promote request carries the displayed revision and destination.
