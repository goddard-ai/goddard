# Guided QA target adapter

`src/app/qa/prepared/mod.rs` is a background adapter for the Guided QA window. It
has no window or daemon callers until the window and durable review state are
integrated. The existing optional Run button still uses the legacy scenario
socket and its acknowledgement semantics.

## Window and review-state wiring

1. On explicit Start, reserve the attempt ID in review state. Run
   `prepared::reconcile` before reopening a saved session or starting its first
   attempt, using `prepared::default_storage()`. Resolve dirty or missing
   checkouts before invoking the adapter. Call `Execution::start` on a worker.
   Keep one execution per window and discard it if its session or attempt is
   no longer current when the worker returns.
2. For a browser target, use `wait_open_url` on a worker and open the returned
   route only if the attempt is still current. A shell target is already
   started. Display the log path and preparation failure when launch fails or
   the target cannot become ready. Poll `next_event` off the render path.
   Apply events only to the exact active binding. The request acceptance
   message on the legacy socket carries no readiness evidence.
3. Record `ReadyReceipt` in review state. Revalidate the same receipt on a
   worker before a verdict or Undo restores Decide. Use
   `verify_manual(observed_revision, isolated_state_visible)` for older
   free-text checks after an explicit full-revision and setup confirmation.
   Managed checks with a named scenario require a prepared receipt.
   External URL-only targets stay blocked because this adapter cannot verify
   their process or isolate their fixtures.
4. Show the instruction in QA for `Placement::QaWindow` or a verified manual
   check. Show guidance renews the overlay after revalidation. Treat
   `ActionObserved` as an optional route to Decide. The reviewer still
   determines the verdict. `ReadinessUnavailable` is a preparation failure.
   `TargetLost` invalidates a live receipt.
5. Hide guidance at Done and hold the execution during the Undo interval.
   Retire on expiry, Later, report handoff, pause, refresh or close. Run
   `retire` on a worker. Drop the execution to release its session lock.
   Reconcile artifacts before removing the checkout and surface cleanup
   failures separately from the review outcome. Reopening cannot restore a
   socket or reuse a historical receipt.

The managed launcher uses the saved install/dev commands and first Open
target. Browser Open targets use `http://127.0.0.1:{port}/path` with the literal
placeholder. The dev command must bind to `GODDARD_QA_PORT` and stay in the
foreground. Keep child processes in the inherited process group. This
launcher currently supports Unix. It sets an independent home, application
profile, temp and Cargo output directory and clears inherited environment
variables. Project commands still need to honor these paths and the supplied
port. They run as the current user.

## Target integration

The QA process gets the private fixture JSON path in `GODDARD_QA_FIXTURE`
and a temporary browser module path in `GODDARD_QA_GUIDE_ADAPTER`. The JSON
contains the one-use WebSocket endpoint, exact binding, port, and optional
Atlas seed. The URL capability belongs in the isolated target runtime.
Keep it out of build logs and any normal bundle.

A browser project's dev-only integration can import the temporary module
and call `connectGuidedQa(fixture, options)`. The options are:

- `buildRevision` from the running target's actual build stamp.
- `prepare(atlas, binding)` seeds the isolated store and opens the route.
  Return an object with `isReady()` which verifies seeded state and visibility,
  optional `isCurrent()` which verifies the route and fixture remain live
  after the tested action, and `overlay: false` when the target cannot show
  an in-app guide.
- `observeAction(callback)` optionally connects the application's real action
  event. Return an unsubscribe function. Atlas uses the event `pin-atlas`.
  Place `data-qa-atlas-pin` on Atlas's actual Pin button for anchoring.

The sample for `atlas-pin` seeds the Projects route with Cedar first and
Atlas second, both unpinned. The app supplies the actual route and Pin
behavior. The guide uses the same wording beside the button, in the app
corner when the anchor is unavailable, or in QA if the app declines the
overlay. For native apps that implement the socket directly, see
`prepared/transport.rs` for the scoped message types. A normal build has
no injected files or live attempt capability.

The task journal records and hashes the exact generated overlay paths.
Reconciliation accepts missing files after an interrupted deletion and
preserves edited files. Logs and arbitrary build/profile outputs remain in
the attempt's separate runtime directory for inspection. Cleanup of the
overlay does not recursively delete these outputs.
