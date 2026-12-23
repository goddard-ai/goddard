# Daemon diagnostics

How to answer "why did the daemon restart" — the signals, where they live,
and how to read them together.

## The signals

| Signal | Where | What it tells you |
| --- | --- | --- |
| `errors.jsonl` | `~/.goddard/` | One JSONL record per error toast the app showed — `{at, atLocal, app, kind, message}` where `kind` is `alert` or `failure`, plus a `context` object (`sessionId`, `session`, `provider`, `workingDir`, `daemon`) naming the task on screen when it fired; incognito tasks leave only `provider`. The Diagnostics settings page reads this plus `daemon-recovery.jsonl` and `daemon-panics.jsonl` into one feed |
| `daemon-stderr.jsonl` | `~/.goddard/` | Redacted stderr from the local managed daemon, one `{atMs, line}` record per line. Common credential assignments, bearer values, and URL userinfo are redacted; home paths become `~`. Lines over 8 KiB are omitted and the file caps at 256 KiB. Review it before sharing: redaction covers known credential formats, not every possible secret |
| `sidebar-checkout-scans.jsonl` | `~/.goddard/` | Numeric-only scan records: completion time, duration, unique checkout and daemon counts, request/result/failure/timeout counts, and total/max request latency. It records no paths or task data and caps at 256 KiB; correlate its timestamps with `daemon-stats.jsonl` queue-wait samples |
| `sidebar-peek-frames.jsonl` | `~/.goddard/` | Time from the processed edge-hover event to render start, then from render start through the overlay's first paint. Debug builds record every reveal. Release builds record reveals taking at least 50 ms. The log caps at 256 KiB and contains no paths or task data. |
| `daemon.recovery` | PostHog event | One recovery episode: `cause` (`unexpected_exit`, `disconnect`, `rebuild`), `outcome` (`recovered`, `unreachable`), `sessionsResumed`, `daemonRssMb`/`childrenRssMb` (pre-restart readings), `exitCode`/`exitSignal`/`exitSignalCode` when a real exit happened, `previousBootClean`. The same record lands in `~/.goddard/daemon-recovery.jsonl` with `atLocal` and `app` added |
| `daemon.crash` | PostHog event | One OS crash report per unseen `goddard-daemon-*.ips`, scanned at launch: `termination` namespace (`exc_resource` = jetsam/resource limits, `signal` = crash/kill), `signal`, `uptimeSecs` |
| `daemon-slowdowns.jsonl` | Daemon data directory | Local snapshots of machine pressure, subprocess contention and pooled requests around a stall. Capped at 8 MiB. See [Slowdown snapshots](#slowdown-snapshots). |
| `daemon-stats.jsonl` | `~/Library/Application Support/<App>/` | One JSONL sample per minute per boot: `boot`, `at`, `daemonRssMb`, `childrenRssMb` (whole descendant tree — provider runtimes carry memory under their own pids), `runtimes`, `terminals`, plus per-subtree `children` rows (`pid`, `name`, subtree `rssMb`, `processes`, `kind`, `sessionId`/`provider` when claimed), per-session `sessions` rows (`detailLoaded`, `running`, `residentMessages`/`residentActivities`/`residentBytes`; capped at the 16 heaviest by `residentBytes` with `sessionsOmitted` counting the rest), per-label `subprocesses` counters, and per-pool `requestPools` rows. A `"shutdown": true` line is the clean-exit marker |
| `daemon-panics.jsonl` | `~/Library/Application Support/<App>/` | One line per panic: `at`, `atLocal`, `version`, `cwd`, `thread`, `location` (file:line:col), `message` (first line, 400 chars). Request-thread panics unwind without killing the daemon — a wedged handler leaves its trace here |
| `daemon-crashes.json` | `~/.goddard/` | Internal watermark for the `.ips` scan (`lastSeenAt` mtime); not diagnostic data itself |

Analytics are release-only; the files exist in every build and are the
fallback forensics. `daemon-stats.jsonl` and `daemon-panics.jsonl` each
cap at 16 MB by keeping the newest half. The `~/.goddard/` JSONL files
cap at 256 KiB by keeping the newest half.

## Slowdown snapshots

The daemon samples every two seconds and keeps six readings in memory. Each
incident line includes the same `boot` as the minute log and up to ten seconds
of preceding activity. Compare `samples[].atMs` (Unix milliseconds) with the
minute log's `at` (seconds). Overlapping incidents can repeat samples. Bursts
produce at most one line per five ticks.

- Look for a rejection, at least one second waiting for admission or a worker,
  or at least five seconds in a pooled request including the wait. Expected
  worker time in `notification-poll` and `long-control` is exempt. Check
  `pools` for queued operation counts, active workers and newly observed
  completions from the pool's bounded slow-request history. Match operations
  by boot, pool and sequence.
- In `machine.subprocesses`, a new `slowWaits` or `slowHolds` count also
  triggers capture when a bounded subprocess waited at least one second for
  a slot or held it for at least five seconds. Compare cumulative `waitMs`
  and `holdMs` across samples. `inFlight` includes waiters.
- Compare CPU use, one-minute load, available memory and swap with queue delay.
  On macOS, check the kernel's `memoryPressureLevel` and subtract adjacent
  `disk` counters to measure bytes, operations and service time in nanoseconds
  across block devices. Skip deltas when drivers change or counters decrease.
  A null reading means that probe was unavailable. `dataDirStatUs` measures
  a metadata lookup which may hit the filesystem cache.

These snapshots stay on the daemon host. They contain timing labels and
aggregate counters without chat text, command arguments or user paths.

## How the supervisor decides

`monitor_daemon` in [crates/waku-client/src/process.rs](../../crates/waku-client/src/process.rs)
drives everything:

1. Every 5 s the app's shared connection answers a `GetSettings` probe
   (3 s budget). A miss earns a second opinion on a **fresh connection** —
   the accept loop plus one request — before the client is marked dead.
2. `try_wait` is authoritative for process death. Three observations:
   - **exited** → `unexpected_exit`, respawn immediately (with
     crash-loop backoff if it died young);
   - **alive but disconnected** → `disconnect`, reconnect in place via
     `connect_with_resume` — provider sessions survive; escalate to
     kill-and-respawn only after 3 failed reconnects;
   - **binary stamp changed** (dev only) → `rebuild`, swap in place.
3. The episode pins cause and exit detail at first detection — mid-respawn
   iterations observe the `Restarting` placeholder, not the dead process.
4. `unreachable` reports once per episode after 4 consecutive failures;
   `recovered` reports when a working connection is back.

## Reading a restart

| `cause` | `exitSignal` | `previousBootClean` | Likely story |
| --- | --- | --- | --- |
| `unexpected_exit` | `SIGKILL` | `false` | Jetsam or `kill -9` — check `childrenRssMb`/`daemonRssMb` on the event and `termination=exc_resource` in a `daemon.crash` event |
| `unexpected_exit` | `SIGSEGV`/`SIGBUS` | `false` | Crash — an `.ips` should exist; `daemon.crash` names the signal and uptime |
| `unexpected_exit` | `SIGABRT` | `false` | Abort — check `daemon-panics.jsonl` (a panic on a fatal path) and the `.ips` indicator |
| `unexpected_exit` | none, `exitCode=1` | — | Startup failure — bind error, unreadable settings/state; check daemon stderr |
| `unexpected_exit` | none, `exitCode=0` | `true` | Orderly exit the app didn't initiate — external shutdown command, or parent-death watchdog |
| `disconnect` | none | — | Socket died while the daemon lived: transport error, or a confirmed probe miss. Reconnects are silent for sessions; escalation to respawn means the daemon was genuinely unreachable |
| `rebuild` | none | — | Dev watcher relinked the daemon binary; release builds never emit this |

`daemonRssMb`/`childrenRssMb` on a `recovered` event are the previous
boot's **final** sample — memory pressure shows up before the kill.
`previousBootClean=false` on `unexpected_exit` confirms the death was
abnormal; `true` means the daemon ran its shutdown path.

## Reading memory

`children` itemizes where descendant memory sits: one row per direct child
of the daemon, `rssMb` summed over its whole subtree, `name` taken from the
heaviest member (a provider CLI such as `devin`, or the shell a terminal
runs). A row is `kind: "runtime"` when a member's working directory matches
a live session's workspace — `sessionId`/`provider` are set then — and
`kind: "terminal"` when a member is a remote terminal's PTY. Rows that
claim nothing are `kind: "other"`: mid-teardown subtrees or helpers.

`sessions` lists sessions holding resident transcripts — `detailLoaded`
means the full message/activity history is in memory and `residentBytes` is
a rough heap estimate, good for ranking, not exact billing. Skeletons
(never hydrated or already trimmed) are omitted; `sessionsTotal` counts
them anyway. Incognito sessions appear with an empty `title` — the file
must not persist what incognito keeps off disk.

## Reading request pools

`requestPools` carries one row per dispatch lane — `heavy` (subprocess
work: provider probes, session loads, workspace requests), `control`
(everything else), and `health` (`getSettings`/`getDaemonStats` probes).
Pool-level `submits`/`waited`/`waitMs`/`rejected` accumulate since boot
while `queued` is the live queue depth; `rejected` counts submits that
waited out the 5-second capacity timeout and surfaced to the client as a
"daemon is busy" error.

Each pool's `commands` map attributes that work by the command's wire
`type` tag (`workspace:*` keys add the operation tag, since `workspace`
spans cheap file reads and expensive `gh` calls). Per command:
`queued`/`running` are live gauges, `runningMs` is the longest
*currently-running* job, and `runMs`/`maxRunMs`/`completed` accumulate.

Reading a pinned queue — say `heavy.queued` at its 32-job cap across
samples:

- `commands` rows with high `queued` show what is backed up; high
  `running` rows show what the four workers are doing.
- A `runningMs` that keeps climbing across samples names a wedged job —
  the workers are stuck on it, not merely busy. (The same event also
  writes one stderr line once the job passes 60 s; local managed daemon
  stderr is retained in `~/.goddard/daemon-stderr.jsonl` in every build.
  Remote daemon stderr remains on its host.)
- `queued` high with `running` low and tiny `runningMs` means the queue
  is draining fine — the minute cadence just caught a burst.
- `waitMs`/`rejected` deltas between samples show whether submitters
  actually stalled, separating a real stall from a full-but-healthy
  queue.

## Caveats

- **The stats file can't name a SIGKILL's sender.** `stop()` first asks
  the daemon to shut down (which writes the marker), and only sends
  SIGKILL after a 1 s timeout — so a markerless death is usually jetsam
  or an external `kill -9`, but a daemon too wedged to answer the
  shutdown command in time also ends markerless. On the **event** this
  ambiguity mostly disappears: exit detail is pinned at first detection,
  so `exitSignal=SIGKILL` on `unexpected_exit` means the process was
  already dead before the supervisor touched it — genuinely external.
  The remaining gap is raw-file forensics, where the two SIGKILLs look
  identical.
- **A disconnect that escalates stays a disconnect.** If three reconnects
  fail and the supervisor kills the wedged daemon, the episode reports
  `cause=disconnect` — the trigger, not the remedy.
- **Probe misses need two independent failures now.** A shared-socket
  probe miss followed by a fresh-connection probe miss means the daemon's
  accept loop or request pipeline is genuinely stuck — one app-side stall
  can no longer restart anything.
- **Spurious `recovered`.** A down observation that clears by the
  restart-lock recheck still emits a `recovered` report for a flap that
  needed nothing — rare, and worth knowing before over-reading recovery
  counts.
- **`uptimeSecs` on `daemon.crash` is the daemon's process lifetime**, so
  a low uptime there plus frequent `unexpected_exit` means crash-looping,
  not slow leaks.
