# Guided QA target adapter

The daemon runs the target adapter in `crates/waku-daemon/src/guided_qa/prepared/`.
The desktop requests a start and opens the daemon's loopback URL. Only the
daemon accepts and validates target readiness. The old scenario socket's
acknowledgement cannot establish a pass.

The managed launcher uses the saved install and dev commands and first Open
target. Browser Open targets use `http://127.0.0.1:{port}/path` with the literal
placeholder. The dev command must bind to `GODDARD_QA_PORT` and stay in the
foreground. Keep children in the inherited process group. The managed launcher
currently supports Unix. It sets an independent home, application profile,
temporary directory and Cargo output directory and clears inherited environment
variables. Project commands must honor these paths and the supplied port.
They run as the current user.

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
