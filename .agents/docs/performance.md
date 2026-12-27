# Performance

- Treat performance as a product requirement, not a follow-up. Goddard is a native
  app competing with web clients, and staying smooth under a long transcript on
  a high-refresh display is the point of being native. Prefer the faster design
  when it costs nothing in clarity, and measure before assuming a cost is fine.
- Never block the UI thread with heavy work. Rendering owns it, so anything a
  frame can reach must already be in memory: no subprocess spawns, no
  filesystem walks, no network, no blocking locks, no synchronous IPC.
- Row builders and measurement paths run for every visible item on every frame.
  Treat I/O reached from `render` as a defect even when it looks cheap, is
  cached after the first hit, or only triggers for some rows — one `git`
  invocation is already several frames of budget.
- Render paths must not call `.update`, `.read`, or `.read_with` on `Waku` or
  any entity already leased above them. Transcript rows render under
  `entity.update` and `WakuPane` content runs inside `waku.update`, so a nested
  lease aborts the process (`double_lease_panic`, no unwind). Helpers that need
  `Waku` state while building elements take `&Waku` or `&mut Context<Waku>`;
  a `&WeakEntity<Waku>` parameter signals deferred use only — callbacks and
  continuations run outside the lease and may update freely.
- Move the work to `cx.background_executor().spawn`, store the result on the
  entity, and `cx.notify()` when it lands. Render then reads only that store,
  and a miss means "not known yet" and must degrade gracefully.
- Resolve a whole session or collection in one background pass instead of
  probing per item, and guard it with a generation counter so a result from a
  superseded pass cannot overwrite newer state.
- One-shot user actions such as a click or menu command may work synchronously
  when freshness matters more than latency; frames may not.
- Keep per-frame work proportional to what is on screen. Long collections are
  virtualized with `list()`, and a row builder must not rebuild whole-session
  state; hoist that to a cache refreshed once per frame.
- Streaming CPU is governed by two cadences — stream commits at ≤ ~8.3 Hz and
  pulse-clock ticks at ≤ 60 Hz (spinners; other pulses stay at ≤ ~30 Hz) —
  and by what one frame can see. Read
  [streaming-performance.md](streaming-performance.md) before touching the event
  pump, the pulse clock (`crates/waku-ui/src/ui/motion.rs`), veils, overlay scrollbars, pane
  caching, or anything else a streaming frame reaches; it also records the
  counter-based measurement playbook that actually finds regressions.

## Daemon request timing

Read `requestPools` in the daemon's `daemon-stats.jsonl` to investigate slow
requests from normal use. Samples are written about once a minute. Look at
`workers`, `queued`, and `oldestWaitingMs` to identify a saturated pool. The
oldest wait includes requests still trying to enter the execution queue.
Optional pools report zero workers until their first submission starts them.
The first submission's admission time includes worker startup.

- `active` lists requests holding workers, with the current phase and elapsed
  time when a phase is instrumented.
- `recentSlow` keeps up to 16 records per pool for admission failures, panics,
  and requests taking at least 250 ms. `admissionMs` measures time to queue
  entry, `queueMs` measures time to worker pickup, and `workerMs` measures time
  holding the worker. Correlate records across samples with boot, pool, and
  sequence. Nested phase times can overlap.
- Resource operations have their own labels, such as `agentResources:status`.
  Broker timers cover authority lock wait, device observation, ledger reads,
  and durable writes. Settings and task-view timers expose their lock waits and
  persistence or hydration phases.

The timing records contain operation names, times, and outcome codes. They
carry no request payloads or error text. A `probeDeferred` sample has fresh
request counters alongside older memory and session data when a daemon lock
was busy.

## Transcript persistence

When tool detail, arguments, and output total at least 64 KiB, the daemon
stores those fields only in `transcript_payloads` for sessions with unique
activity IDs and valid anchors. `session_details.tool_text_fields` records
how many fields hydration must restore. Inline rows from older versions are
accepted and change layout on the next eligible save. The detail document,
payloads, transcript index, and stable-runtime replay cursor commit together.
Archive pruning clears the count and removes the payloads in one transaction.

The writer compares tool text bytes before reusing a fingerprint for these
rows. It can reuse an exact comparison from preparation only while the
snapshot still matches the committed writer state. Otherwise SQLite compares
the stored bytes. A daemon built before migration 0039 cannot hydrate the
new layout, so use a pre-migration database copy when testing a downgrade.

Migration 0047 separates large transcript block and turn arrays from the
session header. Each array over 64 KiB lives in ordered UTF-8 chunks in
`session_detail_chunks`. Zero in `block_bytes` or `turn_bytes` means the
corresponding array is inline. Hydration checks sequence and byte length
before decoding. Writes still serialize and compare the arrays, but SQLite
updates only changed chunks and removes obsolete tails in the same transaction.
A length-changing edit near the beginning can shift subsequent chunks.
Use a pre-0047 database copy for older daemons, which cannot read split arrays.
