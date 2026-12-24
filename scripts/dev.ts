#!/usr/bin/env bun

import { $ } from "bun";
import { requestIdleShutdown } from "./dev-idle-shutdown";
import { checkDaemonPort } from "./dev-daemon-port";
import { parseArgs, stripVTControlCharacters } from "node:util";
import { parseCargoProgress, readBuildLines } from "./dev-build-output";
import { HotReload } from "./dev-hot-reload";
import { DevTerminal } from "./dev-terminal";
import { bundleComputerUse } from "./cua-driver";
import { wakuCacheDir } from "./cache-dir";
import { startDevServe, type DevServe } from "./dev-serve";
import {
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readlinkSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  watch,
  writeFileSync,
  type FSWatcher,
} from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import readline from "node:readline";
import { WakuClient } from "../packages/waku-client/src/client";

const terminal = new DevTerminal(
  (text) => {
    process.stdout.write(text);
  },
  () => process.stdout.columns ?? 80,
);
// Coordinate watcher logs with the progress row without changing the global
// console used by other modules. The serve helper receives this logger too.
const console = {
  log: (...args: unknown[]) => terminal.log(() => globalThis.console.log(...args)),
  warn: (...args: unknown[]) => terminal.log(() => globalThis.console.warn(...args)),
  error: (...args: unknown[]) => terminal.log(() => globalThis.console.error(...args)),
};
process.stdout.on("resize", () => terminal.draw());

const root = resolve(import.meta.dir, "..");
const isMacOS = process.platform === "darwin";
const { values: devOptions } = parseArgs({
  args: Bun.argv.slice(2),
  options: {
    serve: { type: "boolean" },
    wait: { type: "boolean" },
    "hot-reload": { type: "boolean" },
    "no-build": { type: "boolean" },
    "data-dir": { type: "string" },
    "daemon-address": { type: "string" },
  },
});
const externalDaemonAddress = devOptions["daemon-address"];
const externalDaemonToken =
  externalDaemonAddress === undefined ? undefined : process.env.GODDARD_DAEMON_TOKEN;
if (devOptions["data-dir"] === "" || externalDaemonAddress === "") {
  console.error("[goddard-dev] --data-dir and --daemon-address require nonempty values.");
  process.exit(2);
}
if (externalDaemonAddress !== undefined && !externalDaemonToken?.trim()) {
  console.error("[goddard-dev] --daemon-address requires GODDARD_DAEMON_TOKEN.");
  process.exit(2);
}
// --serve: build a signed release-compatible bundle with the faster nightly
// profile and publish the Nightly appcast (see dev-serve.ts).
const serveMode = devOptions["serve"] === true;
// --wait restores the old block-on-build startup: the app only opens once the
// initial build finishes. --no-build launches the last completed build and
// never compiles — it exits when no completed build exists.
const hotMode = devOptions["hot-reload"] === true;
const waitForBuild = hotMode || devOptions["wait"] === true;
const noBuild = devOptions["no-build"] === true;
if (hotMode && (!isMacOS || process.arch !== "arm64" || serveMode || noBuild)) {
  console.error(
    "[goddard-dev] --hot-reload requires an Apple Silicon debug build and cannot be combined with --serve or --no-build.",
  );
  process.exit(2);
}
if (serveMode && !isMacOS) {
  console.error("[goddard-dev] --serve requires macOS.");
  process.exit(2);
}
const profile = serveMode ? "nightly" : "debug";
const appName = serveMode ? "Goddard" : "Goddard Debug";
const targetDir = resolve(root, process.env.CARGO_TARGET_DIR || "target");
const developmentDataDir = resolve(devOptions["data-dir"] ?? join(root, "temp"));
// Lane copies, the stable app link, and watcher state live here
// instead of target/: mbx owns target as a symlink into its shared cache, so
// `mbx clean`/`gc` would delete the last completed build and lock the app out
// until a rebuild finished. The layout mirrors target/debug.
const stableDir = join(developmentDataDir, "debug");
const executableSuffix = process.platform === "win32" ? ".exe" : "";
const appPath = isMacOS
  ? join(stableDir, `${appName}.app`)
  : join(targetDir, `debug/goddard${executableSuffix}`);
const daemonPath = join(
  targetDir,
  `debug/goddard-debug-daemon${executableSuffix}`,
);
const appExecutablePath = isMacOS
  ? join(appPath, "Contents/MacOS", appName)
  : appPath;
// The macOS app builds into complete runtime lanes so compilation never blocks
// testing: a build always targets the lane the running app is not using, and
// 'a' relaunches the newest completed build instead of waiting. appPath is a
// symlink that only ever resolves to a finished bundle and changes only
// once bundling succeeds. A lane carries a .complete marker so a watcher
// killed mid-bundle doesn't leave a half-written app looking launchable.
// App and daemon can occupy different lanes after an app-only relaunch.
// A fourth slot preserves the latest completed runtime too, even when both
// live processes occupy older lanes. Daemon-only builds clone that latest lane.
const lanes = ["a", "b", "c", "d"] as const;
type Lane = (typeof lanes)[number];
const laned = isMacOS;
const laneDirectory = serveMode ? "release-lanes" : "lanes";
const laneRoot = join(stableDir, laneDirectory);
const laneAppPath = (lane: Lane) => join(laneRoot, lane, `${appName}.app`);
const laneLinkTarget = (lane: Lane) => join(laneDirectory, lane, `${appName}.app`);
const laneMarkerPath = (lane: Lane) => join(laneRoot, lane, ".complete");
const laneDaemonPath = (lane: Lane) =>
  join(
    laneAppPath(lane),
    "Contents",
    "MacOS",
    serveMode ? "goddard-daemon" : "goddard-debug-daemon",
  );
// The app's "auto-restart" command palette toggle lands here; the app only
// offers it when the watcher hands it this path.
const devStatePath = join(stableDir, "goddard-dev.json");
// The daemon token is stable across watcher restarts so mobile and external
// clients keep working: reuse the persisted token or generate one on first run.
const daemonTokenPath = join(stableDir, "goddard-daemon-token");
// Written next to the token so scripts (and humans) can read the current
// daemon address + token after the watcher log has scrolled away.
const daemonInfoPath = join(stableDir, "goddard-daemon.json");
// The packaging step. Substitute a script that fabricates GODDARD_BUNDLE_DIR
// (or clones GODDARD_BUNDLE_SOURCE) to exercise the watcher without a signed
// toolchain, the Cua SDK, or Sparkle.
const bundleScript =
  process.env.GODDARD_BUNDLE_SCRIPT ?? join(root, "scripts/bundle.sh");
// Bind host for the spawned daemon. Default loopback; set to 0.0.0.0 (or a
// Tailscale/LAN address) to make the dev daemon reachable from a phone.
const daemonBindHost = process.env.GODDARD_DAEMON_BIND ?? "127.0.0.1";
const daemonBindIsLoopback = ["127.0.0.1", "localhost", "::1"].includes(
  daemonBindHost,
);
const interactive = process.stdin.isTTY === true;

function pathPresent(path: string): boolean {
  try {
    lstatSync(path);
    return true;
  } catch {
    return false;
  }
}

// target/ may be an mbx symlink onto another volume, where renameSync fails
// with EXDEV; fall back to a copy that preserves the relative lane links.
function movePath(from: string, to: string): void {
  if (!pathPresent(from) || pathPresent(to)) return;
  mkdirSync(dirname(to), { recursive: true });
  try {
    renameSync(from, to);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "EXDEV") throw error;
    cpSync(from, to, { recursive: true, verbatimSymlinks: true });
    rmSync(from, { recursive: true, force: true });
  }
}

// State written before stableDir existed still sits in target/debug; pull it
// forward so the upgrade itself never costs a launchable build. Runs before
// the token read below so the persisted daemon token survives the move.
function migrateLegacyTargetState(): void {
  const legacyDir = join(targetDir, "debug");
  const moves: Array<[string, string]> = [
    [join(legacyDir, basename(devStatePath)), devStatePath],
    [join(legacyDir, basename(daemonTokenPath)), daemonTokenPath],
    [join(legacyDir, basename(daemonInfoPath)), daemonInfoPath],
  ];
  if (laned && !serveMode) {
    moves.push([join(legacyDir, "lanes"), laneRoot]);
    moves.push([join(legacyDir, `${appName}.app`), appPath]);
  }
  for (const [from, to] of moves) {
    try {
      movePath(from, to);
    } catch (error) {
      console.error(`[goddard-dev] Could not migrate ${from}:`, error);
    }
  }
}
mkdirSync(stableDir, { recursive: true });
migrateLegacyTargetState();

function resolveDaemonToken(): string {
  try {
    const existing = readFileSync(daemonTokenPath, "utf8").trim();
    if (existing) return existing;
  } catch {
    // No persisted token yet; generate and persist one below.
  }
  const generated = crypto.randomUUID().replaceAll("-", "");
  try {
    mkdirSync(dirname(daemonTokenPath), { recursive: true });
    writeFileSync(daemonTokenPath, `${generated}\n`, { mode: 0o600 });
  } catch {
    // A transient filesystem problem only means the token stays per-run.
  }
  return generated;
}

const daemonToken = externalDaemonToken ?? resolveDaemonToken();
const stdoutIsTTY = process.stdout.isTTY === true;

// Bun's `$` pipes child stdio even when it echoes to a TTY parent, so cargo's
// `term.color = auto` would strip colors. Advertise the TTY explicitly.
if (stdoutIsTTY) {
  process.env.CARGO_TERM_COLOR ??= "always";
}

const paint =
  (open: string, close: string) =>
  (text: string): string =>
    stdoutIsTTY ? `${open}${text}${close}` : text;
const bold = paint("\x1b[1m", "\x1b[22m");
const dim = paint("\x1b[2m", "\x1b[22m");
const green = paint("\x1b[32m", "\x1b[39m");
const daemonPortBase = 34_123;
const daemonPortScanLimit = 20;
const daemonReadyTimeoutMs = 15_000;
const daemonShutdownTimeoutMs = 1_000;
const liveSessionStatuses = new Set([
  "connecting",
  "working",
  "waiting",
  "background",
]);
const watchedDirectories = [
  "src",
  "crates",
  "assets",
  "resources",
  "locales",
  "scripts",
];
const watchedFiles = ["Cargo.toml", "Cargo.lock", "build.rs"];
const rebuildDebounceMs = 1_000;
type BuildTarget = "app" | "daemon";
type HyprlandWorkspace = {
  id: number;
  name: string;
  selector: string;
};
type HyprlandContext = {
  workspace: HyprlandWorkspace;
  anchorSelector?: string;
};

$.cwd(root);

let app: ReturnType<typeof Bun.spawn> | undefined;
let hot: HotReload | undefined;
let preparingHot = false;
let hotEligible = false;
const hotFiles = new Set<string>();
let daemon: ReturnType<typeof Bun.spawn> | undefined;
let serve: DevServe | undefined;
let daemonPort: number | undefined;
let daemonAddress: string | undefined;
let daemonRestartPending = false;
let daemonRestarting = false;
let protocolDirty = false;
let forceDaemonRestart = false;
let relaunchAfterBuild = false;
let daemonBuildDirty = false;
let controlClient: WakuClient | undefined;
let lastDaemonSpawnAt = 0;
let commandInput: readline.Interface | undefined;
let stopping = false;
let building = false;
// Build output stays collapsed behind the progress bar. 'e' toggles live
// expansion during a build and replays the last build's output afterward;
// failures always dump everything.
let buildLogExpanded = false;
let liveBuildLog: { expand(): void } | undefined;
let lastBuildLog: { label: string; lines: string[] } | undefined;
let queuedBuild: BuildTarget | undefined;
let debouncedBuild: BuildTarget | undefined;
// Lane state is rebuilt from disk on startup; completeLanes lists only lanes
// whose .complete marker survived, latestLane is the newest of those, and
// runningLane/appBundlePath describe the live app instance (never torn).
let completeLanes: Lane[] = [];
let latestLane: Lane | undefined;
let runningLane: Lane | undefined;
let appBundlePath: string | undefined;
// Same invariants as the app lanes, for the daemon binary: runningDaemonLane
// is the copy the live daemon executes and is never a build target.
let runningDaemonLane: Lane | undefined;
let appChangeRevision = 0;
let daemonChangeRevision = 0;
let rebuildTimer: ReturnType<typeof setTimeout> | undefined;
const watchers: FSWatcher[] = [];
const hyprlandRuleKeys = [
  "goddard_dev_workspace_rule",
  "goddard_dev_background_rule",
] as const;
const hyprlandSubscriptionKey = "goddard_dev_window_open_subscription";
const hyprlandLaunchArmedKey = "goddard_dev_launch_armed";
const hyprlandOwnerKey = "goddard_dev_owner";
let hyprlandRulesInstalled = false;
let hyprlandWarningShown = false;

function luaString(value: string): string {
  const bytes = new TextEncoder().encode(value);
  const escaped = Array.from(
    bytes,
    (byte) => `\\${byte.toString().padStart(3, "0")}`,
  ).join("");
  return `"${escaped}"`;
}

async function activeHyprlandContext(): Promise<HyprlandContext | undefined> {
  if (
    process.platform !== "linux" ||
    process.env.HYPRLAND_INSTANCE_SIGNATURE === undefined
  ) {
    return undefined;
  }

  const [workspaceResult, windowResult] = await Promise.all([
    $`hyprctl -j activeworkspace`.quiet().nothrow(),
    $`hyprctl -j activewindow`.quiet().nothrow(),
  ]);
  if (workspaceResult.exitCode !== 0) return undefined;

  try {
    const workspace = JSON.parse(workspaceResult.stdout.toString()) as {
      id?: unknown;
      name?: unknown;
    };
    if (
      typeof workspace.id !== "number" ||
      !Number.isInteger(workspace.id) ||
      typeof workspace.name !== "string" ||
      workspace.name.length === 0
    ) {
      return undefined;
    }
    const context: HyprlandContext = {
      workspace: {
        id: workspace.id,
        name: workspace.name,
        selector:
          workspace.id > 0 ? workspace.id.toString() : `name:${workspace.name}`,
      },
    };

    if (windowResult.exitCode === 0) {
      try {
        const window = JSON.parse(windowResult.stdout.toString()) as {
          stableId?: unknown;
          workspace?: { id?: unknown; name?: unknown };
        };
        if (
          typeof window.stableId === "string" &&
          /^[0-9a-f]+$/i.test(window.stableId) &&
          window.workspace?.id === workspace.id &&
          window.workspace.name === workspace.name
        ) {
          context.anchorSelector = `stableid:${window.stableId.toLowerCase()}`;
        }
      } catch {
        // The workspace rule still works when there is no usable anchor.
      }
    }

    return context;
  } catch {
    return undefined;
  }
}

// Hyprland normally maps a new window onto whichever workspace is active and,
// in the scrolling layout, inserts it after the focused window. Remember the
// watcher terminal as well as its workspace so background rebuilds can retain
// both the destination and the neighboring column.
const hyprlandContext = await activeHyprlandContext();

async function prepareHyprlandLaunch(): Promise<void> {
  if (hyprlandContext === undefined) return;

  const { workspace: hyprlandWorkspace, anchorSelector } = hyprlandContext;
  const [workspaceRuleKey, backgroundRuleKey] = hyprlandRuleKeys;
  const isAnotherWorkspaceActive =
    hyprlandWorkspace.id > 0
      ? `active == nil or active.id ~= ${hyprlandWorkspace.id}`
      : `active == nil or active.name ~= ${luaString(hyprlandWorkspace.name)}`;
  const code = `
    local workspace_key = ${luaString(workspaceRuleKey)}
    local background_key = ${luaString(backgroundRuleKey)}
    local subscription_key = ${luaString(hyprlandSubscriptionKey)}
    local armed_key = ${luaString(hyprlandLaunchArmedKey)}
    local owner_key = ${luaString(hyprlandOwnerKey)}
    local owner = ${process.pid}

    if _G[owner_key] ~= owner then
      if _G[workspace_key] ~= nil then
        _G[workspace_key]:set_enabled(false)
      end
      if _G[background_key] ~= nil then
        _G[background_key]:set_enabled(false)
      end
      if _G[subscription_key] ~= nil then
        _G[subscription_key]:remove()
      end
      _G[workspace_key] = nil
      _G[background_key] = nil
      _G[subscription_key] = nil
      _G[owner_key] = owner
    end

    if _G[workspace_key] == nil then
      _G[workspace_key] = hl.window_rule({
        name = "goddard-dev-workspace",
        match = { initial_class = "org[.]goddardai[.]app[.]debug" },
        workspace = ${luaString(`${hyprlandWorkspace.selector} silent`)},
      })
    end
    if _G[background_key] == nil then
      _G[background_key] = hl.window_rule({
        name = "goddard-dev-background",
        match = { initial_class = "org[.]goddardai[.]app[.]debug" },
        no_initial_focus = true,
        suppress_event = "activate activatefocus",
      })
    end
    ${
      anchorSelector === undefined
        ? ""
        : `
    if _G[subscription_key] == nil then
      local anchor_selector = ${luaString(anchorSelector)}
      _G[subscription_key] = hl.on("window.open", function(window)
        if not _G[armed_key] or window.initial_class ~= "org.goddardai.app.debug" then
          return
        end
        _G[armed_key] = false

        local anchor = hl.get_window(anchor_selector)
        if anchor == nil or anchor.workspace == nil or window.workspace ~= anchor.workspace then
          return
        end

        local anchor_layout = anchor.layout
        local window_layout = window.layout
        if anchor_layout == nil or window_layout == nil or
            anchor_layout.name ~= "scrolling" or window_layout.name ~= "scrolling" or
            anchor_layout.column == nil or window_layout.column == nil then
          return
        end

        local desired_index = anchor_layout.column.index + 1
        local current_index = window_layout.column.index
        if current_index <= desired_index or #window_layout.column.windows ~= 1 then
          return
        end

        -- Swapping with each preceding singleton column rotates Goddard into the
        -- desired slot while preserving the order of all intervening columns.
        -- A stacked or custom-width column cannot be rotated through this API
        -- without changing its membership or sizing, so leave it untouched.
        local columns = {}
        for _, candidate in ipairs(hl.get_workspace_windows(anchor.workspace)) do
          local layout = candidate.layout
          local column = layout ~= nil and layout.name == "scrolling" and layout.column or nil
          if column ~= nil and column.index >= desired_index and column.index < current_index then
            if #column.windows ~= 1 or math.abs(column.width - window_layout.column.width) > 0.0001 then
              return
            end
            columns[column.index] = column.windows[1]
          end
        end
        for index = desired_index, current_index - 1 do
          if columns[index] == nil then
            return
          end
        end

        -- Hyprland's swap action warps the pointer to its source window. Hold
        -- mouse focus steady and restore the exact pointer position afterward.
        local cursor = hl.get_cursor_pos()
        local follow_mouse = hl.get_config("input.follow_mouse")
        if cursor == nil or type(follow_mouse) ~= "number" then
          return
        end

        hl.config({ input = { follow_mouse = 0 } })
        pcall(function()
          for index = current_index - 1, desired_index, -1 do
            hl.dispatch(hl.dsp.window.swap({ window = window, target = columns[index] }))
          end
        end)
        hl.dispatch(hl.dsp.cursor.move({ x = cursor.x, y = cursor.y }))
        hl.config({ input = { follow_mouse = follow_mouse } })
      end)
    end
    `
    }
    local active = hl.get_active_workspace()
    _G[background_key]:set_enabled(${isAnotherWorkspaceActive})
    _G[armed_key] = true
  `;
  const result = await $`hyprctl eval ${code}`.quiet().nothrow();
  if (result.exitCode !== 0) {
    if (!hyprlandWarningShown) {
      const detail =
        result.stderr.toString().trim() || result.stdout.toString().trim();
      console.warn(
        `[goddard-dev] Could not pin Goddard to its Hyprland workspace${detail ? `: ${detail}` : "."}`,
      );
      hyprlandWarningShown = true;
    }
    return;
  }

  if (!hyprlandRulesInstalled) {
    console.log(
      `[goddard-dev] Keeping Goddard beside the watcher on Hyprland workspace ${hyprlandWorkspace.name}.`,
    );
  }
  hyprlandRulesInstalled = true;
}

async function releaseHyprlandRules(): Promise<void> {
  if (!hyprlandRulesInstalled) return;
  hyprlandRulesInstalled = false;
  const code = `
    local owner_key = ${luaString(hyprlandOwnerKey)}
    if _G[owner_key] == ${process.pid} then
      for _, key in ipairs({ ${hyprlandRuleKeys.map(luaString).join(", ")} }) do
        if _G[key] ~= nil then
          _G[key]:set_enabled(false)
          _G[key] = nil
        end
      end
      local subscription_key = ${luaString(hyprlandSubscriptionKey)}
      if _G[subscription_key] ~= nil then
        _G[subscription_key]:remove()
        _G[subscription_key] = nil
      end
      _G[${luaString(hyprlandLaunchArmedKey)}] = false
      _G[owner_key] = nil
    end
  `;
  await $`hyprctl eval ${code}`.quiet().nothrow();
}

function elapsedLabel(since: number): string {
  const seconds = Math.floor((Date.now() - since) / 1000);
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

function progressLine(
  label: string,
  done: number,
  expected: number | undefined,
  crate: string,
  startedAt: number,
  warnings: number,
  errors: number,
): string {
  const progressBarWidth = (process.stdout.columns ?? 80) < 100 ? 8 : 16;
  let bar: string;
  let count: string;
  if (expected !== undefined) {
    const fraction = Math.min(done / expected, 1);
    const filled = Math.floor(fraction * progressBarWidth);
    bar =
      "█".repeat(filled) + "░".repeat(progressBarWidth - filled);
    count = ` ${done}/${expected} units`;
  } else {
    const block = 5;
    const head =
      Math.floor((Date.now() - startedAt) / 90) %
      (progressBarWidth + block);
    bar = Array.from({ length: progressBarWidth }, (_, index) =>
      index <= head && index > head - block ? "█" : "░",
    ).join("");
    count = "";
  }
  const detail = crate ? ` · ${crate}` : "";
  const issues = [
    errors > 0 ? `${errors} error${errors === 1 ? "" : "s"}` : "",
    warnings > 0 ? `${warnings} warning${warnings === 1 ? "" : "s"}` : "",
  ]
    .filter(Boolean)
    .join(", ");
  const hint = issues ? " · press e + enter to expand" : "";
  return `[goddard-dev] Compiling ${label} ${bar}${count} · ${elapsedLabel(startedAt)}${issues ? ` · ${issues}` : ""}${detail}${hint}`;
}

// Runs cargo through Mr Boxington with a live one-line progress bar on a TTY
// using Cargo's own stderr counters; JSON stdout supplies diagnostics. The
// line reports warning/error counts, and 'e' expands them live or replays
// them afterward. A failed build always dumps its full output. Off a TTY
// cargo's own output passes straight through.
async function cargoBuild(label: string, args: string[]): Promise<boolean> {
  if (!stdoutIsTTY) {
    console.log(`[goddard-dev] Building ${label}...`);
    const result = await $`mbx build ${args}`.nothrow();
    return result.exitCode === 0;
  }

  const child = Bun.spawn(
    [
      "mbx",
      "build",
      "--message-format=json-diagnostic-rendered-ansi",
      ...args,
    ],
    {
      cwd: root,
      env: {
        ...process.env,
        CARGO_TERM_COLOR: "always",
        CARGO_TERM_PROGRESS_WHEN: "always",
        CARGO_TERM_PROGRESS_WIDTH: "120",
      },
      stdout: "pipe",
      stderr: "pipe",
    },
  );
  const startedAt = Date.now();
  let done = 0;
  let expected: number | undefined;
  let rebuilt = false;
  let crate = "";
  let warnings = 0;
  let errors = 0;
  const log: string[] = [];
  let printed = 0;
  const draw = () => terminal.draw();
  const emit = (text: string) => {
    const entry = text.endsWith("\n") ? text : `${text}\n`;
    log.push(entry);
    if (buildLogExpanded) {
      terminal.log(() => process.stdout.write(entry));
      printed += 1;
    }
  };
  liveBuildLog = {
    expand() {
      while (printed < log.length) {
        terminal.log(() => process.stdout.write(log[printed]));
        printed += 1;
      }
    },
  };
  const ticker = setInterval(draw, 100);
  terminal.start(() =>
    progressLine(label, done, expected, crate, startedAt, warnings, errors),
  );
  try {
    await Promise.all([
      readBuildLines(child.stdout, (line) => {
        let parsed: {
          reason?: string;
          fresh?: boolean;
          message?: {
            rendered?: string | null;
            message?: string;
            level?: string;
          };
          text?: string;
        };
        try {
          parsed = JSON.parse(line);
        } catch {
          emit(line);
          return;
        }
        if (parsed.reason === "compiler-artifact") {
          if (parsed.fresh === false) rebuilt = true;
        } else if (parsed.reason === "compiler-message") {
          const rendered = parsed.message?.rendered ?? parsed.message?.message;
          if (parsed.message?.level === "warning") warnings += 1;
          if (
            parsed.message?.level === "error" ||
            parsed.message?.level === "error: internal compiler error"
          ) {
            errors += 1;
          }
          if (rendered) emit(rendered);
          draw();
        } else if (parsed.reason === "text" && parsed.text) {
          emit(parsed.text);
        }
      }),
      readBuildLines(child.stderr, (line) => {
        const progress = parseCargoProgress(line);
        if (progress !== undefined) {
          done = progress.done;
          expected = progress.total;
          crate = progress.detail;
          draw();
          return;
        }
        // Cargo's erase/cursor sequences must never escape into our display.
        const text = stripVTControlCharacters(line).trimEnd();
        if (text) emit(text);
      }),
    ]);
  } finally {
    clearInterval(ticker);
    terminal.stop();
    liveBuildLog = undefined;
    buildLogExpanded = false;
  }
  const exitCode = await child.exited;
  lastBuildLog = { label, lines: log };
  if (exitCode !== 0) {
    while (printed < log.length) {
      process.stdout.write(log[printed]);
      printed += 1;
    }
    return false;
  }
  const issues = [
    errors > 0 ? `${errors} error${errors === 1 ? "" : "s"}` : "",
    warnings > 0 ? `${warnings} warning${warnings === 1 ? "" : "s"}` : "",
  ]
    .filter(Boolean)
    .join(", ");
  console.log(
    `[goddard-dev] ${label === "app" ? "App" : "Daemon"} compiled in ${elapsedLabel(startedAt)}${!rebuilt ? " (all fresh)" : ""}${issues ? ` with ${issues} — press e + enter to show them` : ""}.`,
  );
  return true;
}

// appPath is the stable launch path; keep it aimed at a complete bundle or
// remove it so nothing can open a half-written app through it.
function linkAppPath(lane: Lane | undefined): void {
  try {
    rmSync(appPath, { force: true });
    if (lane !== undefined) symlinkSync(laneLinkTarget(lane), appPath);
  } catch (error) {
    console.error("[goddard-dev] Could not repoint the app bundle link:", error);
  }
}

// Rebuild lane state from disk after a watcher restart: a pre-lanes bundle is
// adopted as lane a, the surviving symlink names the newest build, and a lane
// without its marker was torn mid-bundle so it is reclaimed, not trusted.
function adoptAppLanes(): void {
  const metadata = (() => {
    try {
      return lstatSync(appPath);
    } catch {
      return undefined;
    }
  })();
  if (metadata?.isDirectory() && !metadata.isSymbolicLink()) {
    try {
      mkdirSync(join(laneRoot, "a"), { recursive: true });
      rmSync(laneAppPath("a"), { recursive: true, force: true });
      renameSync(appPath, laneAppPath("a"));
      writeFileSync(laneMarkerPath("a"), "adopted\n");
      console.log(
        "[goddard-dev] Moved the existing app bundle into lane a.",
      );
    } catch (error) {
      console.error(
        "[goddard-dev] Could not adopt the existing app bundle:",
        error,
      );
    }
  }
  for (const lane of lanes) {
    const complete =
      existsSync(join(laneAppPath(lane), "Contents", "MacOS", appName)) &&
      existsSync(laneDaemonPath(lane)) &&
      existsSync(join(laneAppPath(lane), "Contents", "Resources", "goddard-agent")) &&
      existsSync(laneMarkerPath(lane));
    if (complete) completeLanes.push(lane);
    else rmSync(join(laneRoot, lane), { recursive: true, force: true });
  }
  try {
    const linked = basename(dirname(readlinkSync(appPath)));
    if (
      lanes.includes(linked as Lane) &&
      completeLanes.includes(linked as Lane)
    ) {
      latestLane = linked as Lane;
    }
  } catch {
    // No link yet; the newest complete lane wins below.
  }
  completeLanes.sort(
    (x, y) => statSync(laneMarkerPath(x)).mtimeMs - statSync(laneMarkerPath(y)).mtimeMs,
  );
  latestLane ??= completeLanes.at(-1);
  let linkExists = false;
  try {
    lstatSync(appPath);
    linkExists = true;
  } catch {
    // Nothing at appPath to fix.
  }
  if (latestLane !== undefined || linkExists) linkAppPath(latestLane);
}

// Builds preserve the running app, running daemon, and newest complete runtime.
function appBuildLane(): Lane {
  const available = lanes.filter(
    (lane) => lane !== runningLane && lane !== runningDaemonLane,
  );
  return available.find((lane) => lane !== latestLane)!;
}

// Retire a lane the moment bundling starts tearing it so nothing — including
// the appPath link — can still reach it.
function retireLane(lane: Lane): void {
  completeLanes = completeLanes.filter((entry) => entry !== lane);
  rmSync(laneMarkerPath(lane), { force: true });
  if (latestLane === lane) {
    latestLane = completeLanes.at(-1);
    linkAppPath(latestLane);
  }
}

function publishLane(lane: Lane): void {
  // The marker attests the entire runtime; a failed stamp cannot publish it.
  writeFileSync(laneMarkerPath(lane), `${new Date().toISOString()}\n`);
  completeLanes = completeLanes.filter((entry) => entry !== lane);
  completeLanes.push(lane);
  latestLane = lane;
  linkAppPath(lane);
}

async function build(target: BuildTarget): Promise<boolean> {
  if (target === "daemon") {
    return buildDaemon();
  }

  console.log(`[goddard-dev] Building ${isMacOS ? "app bundle" : "app"}...`);
  if (!(await buildDaemon(false))) {
    console.error(
      "[goddard-dev] Daemon build failed; keeping the current app open.",
    );
    return false;
  }
  const appArgs = isMacOS
    ? [
        ...(serveMode ? ["--profile", profile] : []),
        "--package",
        "waku",
        "--bin",
        "goddard",
        "--bin",
        "goddard_js_repl",
        // The release bundle embeds its own daemon next to the executable.
        ...(serveMode
          ? ["--package", "waku-daemon", "--bin", "goddard-daemon"]
          : []),
        "--package",
        "waku-agent",
        "--bin",
        "goddard-agent",
      ]
    : [
        "--package",
        "waku",
        "--bin",
        "goddard",
        "--bin",
        "goddard_js_repl",
        "--package",
        "waku-computer-use",
        "--bin",
        "goddard_computer_use",
        "--package",
        "waku-agent",
        "--bin",
        "goddard-agent",
      ];
  if (!(await cargoBuild("app", appArgs))) {
    console.error("[goddard-dev] Build failed; keeping the current app open.");
    return false;
  }
  if (isMacOS) {
    const lane = laned ? appBuildLane() : undefined;
    if (lane !== undefined) retireLane(lane);
    console.log("[goddard-dev] Packaging app bundle...");
    // The watcher already ran cargo itself so it could draw progress;
    // bundle.sh only packages and signs the binaries it just produced.
    const laneEnv = [
      `GODDARD_BUNDLE_DIR=${lane === undefined ? appPath : laneAppPath(lane)}`,
    ];
    const bundleArgs = [profile, ...(serveMode ? ["--debug-icon"] : [])];
    const result =
      await $`env GODDARD_SKIP_CARGO_BUILD=1 ${laneEnv} ${bundleScript} ${bundleArgs}`.nothrow();
    if (result.exitCode !== 0) {
      console.error(
        "[goddard-dev] Bundle failed; keeping the current app open.",
      );
      return false;
    }
    const bundledApp = lane === undefined ? appPath : laneAppPath(lane);
    // Feed publication stamps and signs the bundle too; finish it before the
    // complete marker makes this runtime available to concurrent commands.
    if (serveMode && serve !== undefined && !(await serve.deploy(bundledApp))) {
      console.error("[goddard-dev] Deploy failed; the update feed is stale.");
    }
    if (lane !== undefined) publishLane(lane);
  } else {
    try {
      console.log("[goddard-dev] Packaging Computer Use SDK...");
      await bundleComputerUse(
        join(targetDir, "debug"),
        join(targetDir, "debug", "resources"),
        "debug",
      );
    } catch (error) {
      console.error("[goddard-dev] Computer Use SDK packaging failed:", error);
      return false;
    }
  }
  return true;
}

async function buildDaemon(publishRuntime = true): Promise<boolean> {
  if (serveMode && publishRuntime) return build("app");
  // A first build needs the app and helpers too before any lane is launchable.
  if (laned && publishRuntime && latestLane === undefined) return build("app");
  if (
    !(await cargoBuild("daemon", [
      ...(serveMode ? ["--profile", profile] : []),
      "--package",
      "waku-daemon",
      ...(serveMode ? [] : ["--features", "dev-binary"]),
      "--bin",
      serveMode ? "goddard-daemon" : "goddard-debug-daemon",
      ...(process.platform === "win32"
        ? []
        : ["--package", "waku-runtime-host", "--bin", "waku-runtime-host"]),
      "--package",
      "waku-agent",
      "--bin",
      "goddard-agent",
    ]))
  ) {
    console.error(
      "[goddard-dev] Daemon build failed; keeping the current daemon running.",
    );
    return false;
  }
  if (laned && publishRuntime) {
    const source = laneAppPath(latestLane!);
    const lane = appBuildLane();
    retireLane(lane);
    // Refresh the daemon, runtime host and CLI in a copy of the latest
    // bundle. Re-sign it without modifying either live lane.
    console.log("[goddard-dev] Packaging rebuilt daemon...");
    const result = await $`env GODDARD_SKIP_CARGO_BUILD=1 GODDARD_BUNDLE_SOURCE=${source} GODDARD_BUNDLE_DIR=${laneAppPath(lane)} ${bundleScript} debug`.nothrow();
    if (result.exitCode !== 0) {
      console.error(
        "[goddard-dev] Could not package the rebuilt daemon; keeping the current runtime.",
      );
      return false;
    }
    publishLane(lane);
  }
  daemonBuildDirty = true;
  return true;
}

// The watcher owns the daemon and passes `--parent-pid` pointing at itself, so
// the daemon outlives every app relaunch but still dies with the watcher. The
// app connects over the socket like a remote client, which is what lets it
// re-attach to live sessions and reconnect on its own after a daemon restart.
type DaemonReady = { address: string };

function writeDaemonInfo(): void {
  if (daemonAddress === undefined) return;
  try {
    mkdirSync(dirname(daemonInfoPath), { recursive: true });
    writeFileSync(
      daemonInfoPath,
      `${JSON.stringify({ address: daemonAddress, token: daemonToken }, null, 2)}\n`,
      { mode: 0o600 },
    );
  } catch {
    // The info file is a convenience; a failed write changes nothing.
  }
}

function clearDaemonConnection(): void {
  daemonAddress = undefined;
  controlClient?.disconnect();
  controlClient = undefined;
  try {
    rmSync(daemonInfoPath, { force: true });
  } catch (error) {
    console.error("[goddard-dev] Could not remove stale daemon info:", error);
  }
}

async function spawnDaemon(
  port: number,
  preserveProtocolDirty = false,
): Promise<void> {
  await checkDaemonPort(daemonBindHost, port);
  const lane = laned ? latestLane : undefined;
  if (laned && lane === undefined) {
    throw new Error("No completed runtime to start the daemon from.");
  }
  const command = [
    process.env.GODDARD_DAEMON_PATH ||
      (lane !== undefined ? laneDaemonPath(lane) : daemonPath),
    "--bind",
    `${daemonBindHost}:${port}`,
    "--parent-pid",
    String(process.pid),
  ];
  if (!daemonBindIsLoopback) command.push("--allow-non-loopback");
  const child = Bun.spawn(command, {
      cwd: root,
      env: {
        ...process.env,
        GODDARD_DATA_DIR: developmentDataDir,
        ...(serveMode ? { GODDARD_DEV_DATA_DIR: developmentDataDir } : {}),
        GODDARD_DAEMON_TOKEN: daemonToken,
        GODDARD_APP_EXECUTABLE:
          lane === undefined
            ? appExecutablePath
            : join(laneAppPath(lane), "Contents", "MacOS", appName),
      },
      stdout: "pipe",
      stderr: "pipe",
    });
  pumpDaemonStderr(child);
  let ready: DaemonReady;
  try {
    ready = await readDaemonReady(child);
  } catch (error) {
    child.kill();
    throw error;
  }
  daemon = child;
  runningDaemonLane = lane;
  daemonPort = port;
  daemonAddress = ready.address;
  writeDaemonInfo();
  // Launching the current runtime clears this warning. An in-progress build
  // can restart an older lane, so that path preserves it.
  if (!preserveProtocolDirty) protocolDirty = false;
  controlClient = undefined;
  lastDaemonSpawnAt = Date.now();
  void watchDaemonExit(child);
}

// macOS arms MallocStackLogging inside the daemon on kernel memorystatus
// events; every fork() child of an armed process (each alacritty PTY spawn
// before exec, still named `goddard-debug-daemon`) then has libmalloc print
// "can't turn off malloc stack logging because it was not enabled" to the
// inherited stderr. The line is benign and cannot be prevented — drop exactly
// that whole line (only on macOS), forwarding every other byte untouched.
const mallocStackLoggingNoise = isMacOS
  ? /\(\d+\) MallocStackLogging: can't turn off malloc stack logging because it was not enabled\.$/
  : undefined;

function pumpDaemonStderr(child: ReturnType<typeof Bun.spawn>): void {
  const stderr = child.stderr;
  if (stderr == null || typeof stderr === "number") return;
  void (async () => {
    try {
      const reader = stderr.getReader();
      const decoder = new TextDecoder();
      let tail = "";
      for (;;) {
        const chunk = await reader.read();
        if (chunk.done) break;
        const text = tail + decoder.decode(chunk.value, { stream: true });
        const lines = text.split("\n");
        tail = lines.pop() ?? "";
        for (const line of lines) {
          if (mallocStackLoggingNoise?.test(line)) continue;
          terminal.log(() => process.stderr.write(`${line}\n`));
        }
      }
      tail += decoder.decode();
      if (tail && !mallocStackLoggingNoise?.test(tail)) {
        terminal.log(() => process.stderr.write(tail), false);
      }
    } catch {
      // A dead daemon ends its stderr stream; the exit watcher reports it.
    }
  })();
}

// The app connects as a remote client, so nothing else notices a dead daemon.
// A daemon that survived a while is restarted immediately; one that died fast
// is left for a manual 'd' so a crashing build cannot loop.
function watchDaemonExit(child: ReturnType<typeof Bun.spawn>): void {
  void child.exited.then(async (code) => {
    if (daemon !== child || stopping) return;
    daemon = undefined;
    runningDaemonLane = undefined;
    clearDaemonConnection();
    if (idleActivationInFlight || daemonRestarting) return;
    console.error(`[goddard-dev] Daemon exited unexpectedly (${code}).`);
    if (Date.now() - lastDaemonSpawnAt > 30_000) {
      await restartDaemon("unexpected exit");
    } else {
      daemonRestartPending = true;
      console.log("[goddard-dev] Press d + enter to restart the daemon.");
    }
  });
}

// The daemon announces its bound address as one JSON line on stdout. Keep
// draining the stream afterward so a chatty daemon can never block on a full
// pipe.
function readDaemonReady(
  child: ReturnType<typeof Bun.spawn>,
): Promise<DaemonReady> {
  return new Promise((resolveReady, rejectReady) => {
    let settled = false;
    const timer = setTimeout(() => {
      settled = true;
      rejectReady(new Error("timed out waiting for the daemon to start"));
    }, daemonReadyTimeoutMs);
    void child.exited.then((code) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      rejectReady(
        new Error(`Goddard daemon exited before becoming ready (${code})`),
      );
    });
    void (async () => {
      const stdout = child.stdout;
      if (stdout === null || typeof stdout === "number") {
        settled = true;
        clearTimeout(timer);
        rejectReady(new Error("daemon stdout was not piped"));
        return;
      }
      const reader = stdout.getReader();
      const decoder = new TextDecoder();
      let buffer = "";
      try {
        for (;;) {
          const { done, value } = await reader.read();
          if (done) break;
          if (settled) continue;
          buffer += decoder.decode(value, { stream: true });
          const newline = buffer.indexOf("\n");
          if (newline === -1) continue;
          settled = true;
          clearTimeout(timer);
          resolveReady(JSON.parse(buffer.slice(0, newline)) as DaemonReady);
        }
      } catch (error) {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        rejectReady(error instanceof Error ? error : new Error(String(error)));
      }
    })();
  });
}

// An explicit --daemon-address opts into a daemon owned by another process.
async function ensureDaemon(preserveProtocolDirty = false): Promise<void> {
  if (externalDaemonAddress) {
    daemonAddress = externalDaemonAddress;
    writeDaemonInfo();
    console.log(
      `[goddard-dev] Using external daemon at ${externalDaemonAddress}; the watcher will not restart it.`,
    );
    return;
  }
  let lastError: unknown;
  for (let offset = 0; offset < daemonPortScanLimit; offset++) {
    try {
      await spawnDaemon(daemonPortBase + offset, preserveProtocolDirty);
      console.log(
        `[goddard-dev] Daemon listening on ${daemonAddress}; it stays up across app relaunches.`,
      );
      return;
    } catch (error) {
      lastError = error;
      // The port was taken or the daemon refused the bind; try the next one.
    }
  }
  throw new Error("could not bind the Goddard daemon to a loopback port", {
    cause: lastError,
  });
}

async function stopDaemon(): Promise<void> {
  const child = daemon;
  daemon = undefined;
  if (child === undefined || child.exitCode !== null) {
    runningDaemonLane = undefined;
    if (child !== undefined) clearDaemonConnection();
    return;
  }
  try {
    if (controlClient?.connected) controlClient.shutdownDaemon();
  } catch {
    // Fall through to signal-based shutdown.
  }
  const finished = await Promise.race([
    child.exited.then(() => true),
    Bun.sleep(daemonShutdownTimeoutMs).then(() => false),
  ]);
  if (!finished) child.kill();
  await child.exited.catch(() => {});
  // Clear the lane only once the process is gone: until then it still holds
  // the lane's binary open and a build must not pick it as the copy target.
  runningDaemonLane = undefined;
  clearDaemonConnection();
}

// A live session is one with a provider runtime a daemon restart would kill.
// Persisted statuses are stale after any daemon restart, so sessions that look
// live are confirmed through AttachSession — it observes the actor without
// mutating it and returns a null runtimeId when no process is running.
async function liveSessionCount(): Promise<number | undefined> {
  if (daemonAddress === undefined) return undefined;
  try {
    controlClient ??= new WakuClient({
      address: daemonAddress,
      token: daemonToken,
      requestTimeoutMs: 5_000,
      receiveRuntimeEvents: false,
    });
    if (!controlClient.connected) await controlClient.connect();
    const response = await controlClient.request(
      { type: "loadTaskState" },
      undefined,
      undefined,
      { timeoutMs: 5_000 },
    );
    if (response.type !== "taskState") return undefined;
    const candidates = response.sessions.filter((session) =>
      liveSessionStatuses.has(session.status),
    );
    let live = 0;
    for (const session of candidates) {
      const attach = await controlClient.request(
        { type: "attachSession" },
        session.id,
      );
      if (attach.type !== "sessionRuntime") return undefined;
      if (attach.runtimeId !== null) {
        live += 1;
      }
    }
    return live;
  } catch {
    return undefined;
  }
}

async function restartDaemon(
  reason: string,
  preserveProtocolDirty = false,
): Promise<boolean> {
  if (daemonRestarting || stopping || idleActivationInFlight) return false;
  if (daemonPort === undefined) {
    if (daemonAddress === undefined) {
      // The daemon never came up — e.g. a serve run whose initial build
      // failed — so 'd' retries the spawn instead of reporting an external
      // daemon.
      daemonRestarting = true;
      try {
        await ensureDaemon(preserveProtocolDirty);
        daemonRestartPending = false;
        return (
          externalDaemonAddress === undefined &&
          process.env.GODDARD_DAEMON_PATH === undefined &&
          runningDaemonLane !== undefined
        );
      } catch (error) {
        console.error("[goddard-dev] Daemon start failed:", error);
        daemonRestartPending = true;
        return false;
      } finally {
        daemonRestarting = false;
      }
    }
    console.log(
      "[goddard-dev] The daemon is externally managed; restart it yourself.",
    );
    daemonRestartPending = false;
    return false;
  }
  daemonRestarting = true;
  try {
    console.log(
      `[goddard-dev] Restarting the daemon (${reason}); the app will reconnect on its own.`,
    );
    await stopDaemon();
    if (stopping) return false;
    try {
      await spawnDaemon(daemonPort, preserveProtocolDirty);
      daemonRestartPending = false;
      console.log(`[goddard-dev] Daemon restarted on ${daemonAddress}.`);
      return (
        process.env.GODDARD_DAEMON_PATH === undefined &&
        runningDaemonLane !== undefined
      );
    } catch (error) {
      console.error("[goddard-dev] Daemon restart failed:", error);
      daemonRestartPending = true;
      return false;
    }
  } finally {
    daemonRestarting = false;
  }
}

let idleActivationArmed = false;
let idleActivationInFlight = false;
let idlePollRunning = false;
let idleActivationGeneration = 0;

function armDaemonRestartWhenIdle(): void {
  if (!daemonRestartPending) {
    console.log("[goddard-dev] No pending daemon restart.");
    return;
  }
  idleActivationGeneration += 1;
  if (idleActivationArmed) {
    idleActivationArmed = false;
    console.log("[goddard-dev] Idle activation cancelled if shutdown has not committed.");
    return;
  }
  idleActivationArmed = true;
  console.log("[goddard-dev] Idle activation armed; requires daemon-owned admission fencing and all-work quiescence.");
  if (!idlePollRunning) void pollForDaemonIdle();
}

async function pollForDaemonIdle(): Promise<void> {
  idlePollRunning = true;
  try {
    while (idleActivationArmed && daemonRestartPending && !stopping) {
      const revision = daemonChangeRevision;
      const generation = idleActivationGeneration;
      const ready = () =>
        idleActivationArmed && generation === idleActivationGeneration &&
        !building && queuedBuild === undefined && debouncedBuild === undefined &&
        !daemonRestarting && !stopping && daemonRestartPending &&
        daemonChangeRevision === revision;
      if (ready() && daemonAddress && daemon && daemonPort) {
        const child = daemon;
        idleActivationInFlight = true;
        try {
          const committed = await requestIdleShutdown(daemonAddress, daemonToken, ready);
          if (committed || child.exitCode !== null) {
            daemonRestarting = true;
            // Conditional shutdown is the only stop authority. Never escalate
            // to kill if shutdown is slow or its acknowledgement was lost.
            await child.exited;
            if (stopping) return;
            runningDaemonLane = undefined;
            clearDaemonConnection();
            await spawnDaemon(daemonPort);
            daemonRestartPending = false;
            if (relaunchAfterBuild && !stopping) {
              relaunchAfterBuild = false;
              await relaunchApp();
            }
            console.log(committed
              ? "[goddard-dev] Daemon activated after fenced idle shutdown."
              : "[goddard-dev] Daemon exited during the idle attempt; replacement started after confirmed exit.");
            return;
          }
        } finally {
          daemonRestarting = false;
          idleActivationInFlight = false;
          void drainBuildQueue();
        }
      }
      await Bun.sleep(2_000);
    }
  } catch (error) {
    console.error("[goddard-dev] Idle activation failed; no forced shutdown:", error);
  } finally {
    idlePollRunning = false;
    idleActivationArmed = false;
  }
}

async function commandStdout(command: string[]): Promise<string | undefined> {
  const result = await $`${command}`.quiet().nothrow();
  if (result.exitCode !== 0) return undefined;
  const output = result.stdout.toString().trim();
  return output || undefined;
}

// Everything the mobile app needs to reach this daemon: the ws:// address to
// paste into a daemon profile, plus the token. Loopback daemons are reachable
// over USB via adb reverse; Tailscale needs GODDARD_DAEMON_BIND=0.0.0.0.
async function printMobileInfo(): Promise<void> {
  if (daemonAddress === undefined) {
    console.log("[goddard-dev] The daemon is not running yet.");
    return;
  }
  const port = daemonAddress.split(":").pop();
  const lines = [`  ${green("➜")}  ${dim("token")}   ${bold(daemonToken)}`];
  if (daemonBindIsLoopback && externalDaemonAddress === undefined) {
    if (port !== undefined) {
      const adb = await $`adb reverse ${`tcp:${port}`} ${`tcp:${port}`}`
        .quiet()
        .nothrow();
      lines.push(
        adb.exitCode === 0
          ? `  ${green("➜")}  ${dim("usb")}     ws://127.0.0.1:${port} ${dim("(adb reverse set up — connect the phone over USB)")}`
          : `  ${green("➜")}  ${dim("usb")}     ws://127.0.0.1:${port} ${dim("(run `adb reverse tcp:" + port + " tcp:" + port + "` first)")}`,
      );
    }
    lines.push(
      `  ${dim("tailscale/lan")}  restart the watcher with GODDARD_DAEMON_BIND=0.0.0.0`,
    );
  } else {
    const tailscaleIp = await commandStdout(["tailscale", "ip", "-4"]);
    const lanIp = isMacOS
      ? await commandStdout(["ipconfig", "getifaddr", "en0"])
      : (await commandStdout(["hostname", "-I"]))?.split(" ")[0];
    if (tailscaleIp !== undefined) {
      lines.push(
        `  ${green("➜")}  ${dim("tailscale")} ws://${tailscaleIp}:${port}`,
      );
    }
    if (lanIp !== undefined) {
      lines.push(`  ${green("➜")}  ${dim("lan")}      ws://${lanIp}:${port}`);
    }
    if (tailscaleIp === undefined && lanIp === undefined) {
      lines.push(
        `  ${green("➜")}  ${dim("address")}  ws://<this machine's ip>:${port}`,
      );
    }
  }
  console.log(`\n  ${bold("mobile daemon profile")}\n${lines.join("\n")}\n`);
}

function shortcutLine(key: string, description: string): string {
  return `  ${green("➜")}  ${dim("press")} ${bold(key)} ${dim(`+ enter to ${description}`)}`;
}

function printShortcuts(): void {
  console.log(
    [
      "",
      `  ${dim("Shortcuts")}`,
      shortcutLine(
        "a",
        "relaunch the app — the last completed build if one is compiling",
      ),
      shortcutLine("b", "restart the daemon, then relaunch the app"),
      shortcutLine("d", "restart the daemon now"),
      shortcutLine("D", "activate once the daemon grants an idle shutdown fence"),
      shortcutLine("m", "show mobile daemon address and token"),
      shortcutLine("e", "expand build output (toggle live, replay after)"),
      shortcutLine("q", "quit the watcher, app, and daemon"),
      shortcutLine("h", "show this help"),
      "",
    ].join("\n"),
  );
}

function printBanner(): void {
  const daemonDetail =
    externalDaemonAddress === undefined
      ? `survives app relaunches and quits${laned ? ` · lane ${latestLane ?? "none yet"}` : ""}`
      : "external — not restarted by the watcher";
  console.log(
    `\n  ${bold("goddard dev")} ${dim("— watching for changes")}\n\n` +
      `  ${green("➜")}  ${dim("app")}     ${appName}${isMacOS ? ".app" : ""}${laned ? dim(` · lane ${latestLane ?? "none yet"}`) : ""}\n` +
      `  ${green("➜")}  ${dim("daemon")}  ${daemonAddress ?? "not running yet"} ${dim(`(${daemonDetail})`)}` +
      (serve === undefined
        ? ""
        : `\n  ${green("➜")}  ${dim("feed")}    ${serve.appcastUrl} ${dim(`(serving ${serve.updatesDir})`)}`),
  );
}

async function handleCommand(command: string): Promise<void> {
  if (preparingHot && ["a", "b", "d", "D"].includes(command)) {
    console.log(
      "[goddard-hot] The app is still launching. Wait for the signed build to finish.",
    );
    return;
  }
  switch (command) {
    case "":
      return;
    case "d":
      if (building) {
        console.log(
          "[goddard-dev] A build is in progress; try again when it finishes.",
        );
        return;
      }
      await restartDaemon("requested");
      return;
    case "D":
      armDaemonRestartWhenIdle();
      return;
    case "m":
      await printMobileInfo();
      return;
    case "e":
      if (liveBuildLog !== undefined) {
        buildLogExpanded = !buildLogExpanded;
        if (buildLogExpanded) liveBuildLog.expand();
        return;
      }
      if (lastBuildLog === undefined || lastBuildLog.lines.length === 0) {
        console.log("[goddard-dev] No build output to show.");
        return;
      }
      console.log(
        `[goddard-dev] Output from the last ${lastBuildLog.label} build:`,
      );
      process.stdout.write(lastBuildLog.lines.join(""));
      return;
    case "a":
      if (protocolDirty) {
        console.log(
          "[goddard-dev] The protocol changed; press b + enter to restart the daemon before relaunching.",
        );
        return;
      }
      if (
        building ||
        queuedBuild !== undefined ||
        debouncedBuild !== undefined
      ) {
        if (latestLane !== undefined) {
          // The other lane holds the previous completed build, so testing
          // never waits on an in-progress compile.
          console.log(
            `[goddard-dev] A build is in progress — relaunching the last completed build (lane ${latestLane}). Press a + enter again once it finishes to pick it up.`,
          );
          await relaunchApp();
          return;
        }
        relaunchAfterBuild = true;
        console.log(
          "[goddard-dev] Will relaunch the app once the current build finishes.",
        );
        return;
      }
      await relaunchApp();
      return;
    case "b":
      if (
        building ||
        queuedBuild !== undefined ||
        debouncedBuild !== undefined
      ) {
        forceDaemonRestart = true;
        relaunchAfterBuild = true;
        // Daemon lanes keep the newest completed build runnable while a
        // compile is in flight — the same way 'a' relaunches the last
        // completed app lane — so swap now instead of queuing the restart.
        // The queued flags then swap onto the build's fresh lane and relaunch
        // the app once it lands.
        if (laned) {
          const restartedImmediately = await restartDaemon("requested", true);
          if (restartedImmediately) forceDaemonRestart = false;
          if (restartedImmediately && protocolDirty) {
            console.log(
              "[goddard-dev] Restarted the daemon from the last completed build; press b + enter after this build to restart on the new protocol and relaunch.",
            );
          } else if (restartedImmediately) {
            console.log(
              "[goddard-dev] Restarted the daemon from the last completed build; will relaunch the app once the current build finishes.",
            );
          } else if (daemonPort === undefined && daemonAddress !== undefined) {
            console.log(
              "[goddard-dev] The daemon is externally managed; will relaunch the app once the current build finishes.",
            );
          } else {
            console.log(
              "[goddard-dev] Will restart the daemon on the new build and relaunch the app once it finishes.",
            );
          }
        } else {
          console.log(
            "[goddard-dev] Will restart the daemon and relaunch the app once the current build finishes.",
          );
        }
        return;
      }
      await restartDaemon("requested");
      if (!stopping) await relaunchApp();
      return;
    case "q":
      await cleanup();
      return;
    case "h":
      printShortcuts();
      return;
    default:
      console.log(
        "[goddard-dev] Unknown command — press h + enter to show shortcuts.",
      );
  }
}

function startCommandLoop(): void {
  if (!interactive) return;
  commandInput = readline.createInterface({ input: process.stdin });
  commandInput.on("line", (line) => void handleCommand(line.trim()));
}

function closeCommandLoop(): void {
  commandInput?.close();
  commandInput = undefined;
}

// Read on each build so a palette toggle mid-build takes effect immediately.
function autoRestartEnabled(): boolean {
  try {
    const state = JSON.parse(readFileSync(devStatePath, "utf8")) as {
      auto_restart?: unknown;
    };
    return state.auto_restart === true;
  } catch {
    return false;
  }
}

async function stopApp(): Promise<void> {
  const previousHot = hot;
  hot = undefined;
  const waiter = app;
  app = undefined;
  // The app runs from its lane's real path — appPath is a symlink that may
  // already point at a different lane — so quit the resolved bundle.
  const runningBundle = appBundlePath ?? appPath;
  const runningExecutable =
    appBundlePath !== undefined && isMacOS
      ? join(appBundlePath, "Contents/MacOS", appName)
      : appExecutablePath;
  if (isMacOS) {
    // SIGTERM never reaches the app's quit hooks, and they are what flush UI
    // state to disk for the next launch. Ask for a graceful quit first and
    // only fall back to the kill if the app hangs. The `is running` guard
    // matters: a bare `tell application ... to quit` would launch it. Naming
    // the bundle by path keeps other worktrees' "Goddard Debug" instances
    // from being quit — a bare name hits whichever copy LaunchServices picks.
    // A leftover app can be running from any lane (e.g. after a crashed
    // watcher), so quit every lane path, not just the tracked one.
    const quitBundles = laned
      ? [...new Set([runningBundle, ...lanes.map(laneAppPath)])]
      : [runningBundle];
    for (const bundle of quitBundles) {
      await $`osascript -e 'if application "${bundle}" is running then tell application "${bundle}" to quit'`
        .quiet()
        .nothrow();
    }
    if (waiter?.exitCode === null) {
      const exited = await Promise.race([
        waiter.exited.then(() => true),
        Bun.sleep(3_000).then(() => false),
      ]);
      if (!exited) {
        await $`pkill -TERM -f ${runningExecutable}`.quiet().nothrow();
      }
    }
  } else if (waiter?.exitCode === null) {
    waiter.kill("SIGTERM");
  }
  if (waiter?.exitCode === null) {
    await waiter.exited;
  }
  await previousHot?.stop();
}

function launchApp(
  patched?: Awaited<ReturnType<HotReload["start"]>>,
): ReturnType<typeof Bun.spawn> | undefined {
  if (daemonAddress === undefined) {
    console.error(
      "[goddard-dev] The daemon is not running; press b + enter to restart it and launch the app.",
    );
    return undefined;
  }
  const lane = laned ? latestLane : undefined;
  if (laned && lane === undefined) {
    console.error(
      "[goddard-dev] No completed app build to launch; wait for the build to finish.",
    );
    return undefined;
  }
  const bundlePath =
    patched?.bundle ?? (lane === undefined ? appPath : laneAppPath(lane));
  console.log(`[goddard-dev] Launching ${bundlePath}`);
  const command = patched
    ? [patched.exe]
    : isMacOS
      ? ["open", "-n", "-W", bundlePath]
      : [bundlePath];
  const launchedApp = Bun.spawn(command, {
    cwd: root,
    env: {
      ...process.env,
      GODDARD_DATA_DIR: developmentDataDir,
      ...(serveMode ? { GODDARD_DEV_DATA_DIR: developmentDataDir } : {}),
      ...(!isMacOS
        ? { GODDARD_DAEMON_PATH: process.env.GODDARD_DAEMON_PATH || daemonPath }
        : {}),
      GODDARD_DAEMON_ADDRESS: daemonAddress,
      GODDARD_DAEMON_TOKEN: daemonToken,
      // Marks this launch as watcher-owned; the app writes its auto-restart
      // toggle to this file and the watcher reads it after each build.
      GODDARD_DEV_STATE: devStatePath,
      ...patched?.env,
    },
    stdout: patched ? "pipe" : "inherit",
    stderr: "inherit",
  });
  const session = hot;
  if (session && patched && launchedApp.stdout instanceof ReadableStream) {
    void readBuildLines(launchedApp.stdout, (line) =>
      session.onOutput(line),
    ).catch((error) =>
      console.warn("[goddard-hot] Could not read patch confirmations.", error),
    );
  }
  runningLane = lane;
  appBundlePath = bundlePath;
  void launchedApp.exited.then((exitCode) => {
    if (stopping || app !== launchedApp) return;
    app = undefined;
    hot = undefined;
    void session?.stop();
    runningLane = undefined;
    appBundlePath = undefined;
    // The daemon owns session state, so it and the watcher stay up when the
    // app exits; 'a' relaunches, 'q' shuts everything down.
    const processStatus = isMacOS
      ? `App launcher finished (${exitCode}); the app's exit status is unavailable`
      : `App exited (${exitCode})`;
    const recovery = daemonAddress === undefined
      ? "the daemon is not running — press b + enter to restart it and relaunch"
      : "the daemon is still running — press a + enter to relaunch";
    console.log(`[goddard-dev] ${processStatus}; ${recovery}.`);
  });
  return launchedApp;
}

async function relaunchApp(): Promise<void> {
  if (preparingHot) return;
  relaunchAfterBuild = false;
  await stopApp();
  if (stopping) return;
  await prepareHyprlandLaunch();
  if (stopping) return;
  if (
    hotMode &&
    hotEligible &&
    latestLane &&
    !protocolDirty &&
    !queuedBuild &&
    !debouncedBuild
  ) {
    const session = new HotReload(root, (line) =>
      console.log(`[goddard-hot] ${line}`),
    );
    hot = session;
    preparingHot = true;
    const revision = appChangeRevision;
    try {
      console.log("[goddard-hot] Preparing the signed hot-reload build…");
      const launch = await session.start(laneAppPath(latestLane));
      if (stopping) return;
      if (revision !== appChangeRevision)
        throw new Error("Source changed during launch");
      app = launchApp(launch);
      if (!app) await session.stop();
      return;
    } catch (error) {
      await session.stop();
      hot = undefined;
      if (stopping) return;
      console.warn("[goddard-hot] Using the normal debug bundle.", error);
    } finally {
      preparingHot = false;
      if (queuedBuild) void drainBuildQueue();
    }
  }
  if (!stopping) app = launchApp();
}

function clearRebuildTimer(): void {
  if (rebuildTimer === undefined) return;
  clearTimeout(rebuildTimer);
  rebuildTimer = undefined;
}

function closeWatchers(): void {
  for (const watcher of watchers.splice(0)) watcher.close();
}

function reportWatcherError(error: Error): void {
  console.error("[goddard-dev] File watcher failed:", error);
  process.exitCode = 1;
  void cleanup();
}

function mergedTarget(
  current: BuildTarget | undefined,
  next: BuildTarget,
): BuildTarget {
  return current === "app" || next === "app" ? "app" : "daemon";
}

// Workspace crates linked into the daemon/agent binaries but not the app:
// an edit copies the unchanged app into a fresh runtime lane. Crates linked
// by the app (waku-protocol, waku-localization, waku-client, waku-share) and the
// bundled waku-computer-use helper stay on the app lane.
const daemonOnlyCrates = new Set([
  "waku-agent",
  "waku-base",
  "waku-boss",
  "waku-core",
  "waku-daemon",
  "waku-drivers",
  "waku-exec",
  "waku-git",
  "waku-memory-engine",
  "waku-repo-map",
  "waku-runtime",
  "waku-runtime-codex",
  "waku-runtime-devin",
  "waku-runtime-host",
  "waku-server",
  "waku-sessions",
  "waku-store",
  "waku-vcs",
  "waku-workspace",
]);

function targetForChange(
  directory: string,
  filename: string | Buffer | null,
): BuildTarget {
  // Locale data compiles into waku-localization, which both binaries embed —
  // like the wire protocol, the running daemon must be replaced before the
  // rebuilt app launches or its embedded catalog disagrees with the app's.
  if (directory === "locales") {
    protocolDirty = true;
    return "app";
  }
  if (directory !== "crates" || filename === null) return "app";
  const relativePath = filename.toString().replaceAll("\\", "/");
  if (daemonOnlyCrates.has(relativePath.split("/", 1)[0])) {
    return "daemon";
  }
  // The wire protocol is shared by both sides, so the running daemon must be
  // replaced before the rebuilt app launches or the handshake mismatches.
  if (relativePath.startsWith("waku-protocol/")) protocolDirty = true;
  if (relativePath.startsWith("waku-localization/")) protocolDirty = true;
  return "app";
}

function scheduleBuild(target: BuildTarget, path = ""): void {
  if (noBuild || stopping) return;
  if (hotMode) hotFiles.add(path);
  daemonChangeRevision += 1;
  if (target === "app") appChangeRevision += 1;
  debouncedBuild = mergedTarget(debouncedBuild, target);
  clearRebuildTimer();
  rebuildTimer = setTimeout(() => {
    rebuildTimer = undefined;
    if (debouncedBuild !== undefined) {
      queuedBuild = mergedTarget(queuedBuild, debouncedBuild);
      debouncedBuild = undefined;
    }
    void drainBuildQueue();
  }, rebuildDebounceMs);
}

function startWatchers(): void {
  for (const directory of watchedDirectories) {
    const watcher = watch(
      join(root, directory),
      { recursive: true },
      (_eventType, filename) =>
        scheduleBuild(
          targetForChange(directory, filename),
          filename ? join(directory, filename.toString()) : "",
        ),
    );
    watcher.on("error", reportWatcherError);
    watchers.push(watcher);
  }

  const rootWatcher = watch(root, (_eventType, filename) => {
    if (filename && watchedFiles.includes(filename.toString()))
      scheduleBuild("app");
  });
  rootWatcher.on("error", reportWatcherError);
  watchers.push(rootWatcher);

  // The app's auto-restart palette toggle lands in this file; echo flips so
  // the terminal shows the same state the palette does.
  let lastAutoRestart: boolean | undefined;
  try {
    const devStateWatcher = watch(
      dirname(devStatePath),
      (_eventType, filename) => {
        if (filename?.toString() !== basename(devStatePath)) return;
        const enabled = autoRestartEnabled();
        if (enabled === lastAutoRestart) return;
        lastAutoRestart = enabled;
        console.log(
          enabled
            ? "[goddard-dev] Auto-restart enabled — the app relaunches after each successful build."
            : "[goddard-dev] Auto-restart disabled — press a + enter to relaunch.",
        );
      },
    );
    devStateWatcher.on("error", reportWatcherError);
    watchers.push(devStateWatcher);
  } catch {
    // target/debug does not exist until the first build; the toggle simply
    // stays quiet until the app's own write creates the file there.
  }
}

async function drainBuildQueue(): Promise<void> {
  if (building || preparingHot || stopping || idleActivationInFlight) return;
  building = true;
  try {
    while (queuedBuild !== undefined && !stopping) {
      const target = queuedBuild;
      queuedBuild = undefined;
      const changed = [...hotFiles];
      hotFiles.clear();
      if (target === "app" && hotMode) {
        if (
          hot &&
          changed.length === 1 &&
          !protocolDirty &&
          !relaunchAfterBuild
        ) {
          try {
            if (await hot.patch(changed[0]!)) continue;
          } catch (error) {
            console.warn("[goddard-hot] Could not patch the edit.", error);
          }
        }
        if (stopping) return;
        console.log(
          "[goddard-hot] Using a full build. Relaunch to resume patching.",
        );
        hotEligible = false;
        await hot?.stop();
      }
      const buildAppRevision = appChangeRevision;
      const buildDaemonRevision = daemonChangeRevision;
      // A thrown packaging/deploy error is a failed build like any other:
      // report it and keep watching so the next edit retries.
      let succeeded = false;
      try {
        succeeded = await build(target);
      } catch (error) {
        console.error("[goddard-dev] Build failed:", error);
      }
      if (!succeeded || stopping) continue;
      if (target === "app") hotEligible = true;
      const daemonRebuilt = daemonBuildDirty;
      daemonBuildDirty = false;
      // A serve run stays up when startup produced no usable runtime; the
      // first completed build is what makes a local daemon launchable.
      if (serveMode && daemonAddress === undefined && !daemonRestarting) {
        try {
          await ensureDaemon();
          daemonRestartPending = false;
        } catch (error) {
          console.error("[goddard-dev] Could not start the daemon:", error);
        }
      }

      if (target === "daemon") {
        if (daemonChangeRevision === buildDaemonRevision) {
          daemonRestartPending = true;
          const live = await liveSessionCount();
          const detail =
            live === undefined
              ? ""
              : live === 0
                ? "; no live sessions"
                : `; ${live} live session${live === 1 ? "" : "s"} would be interrupted`;
          console.log(
            `[goddard-dev] Daemon rebuilt${detail} — press d + enter to restart, D + enter for fenced idle activation.`,
          );
          // Automatic replacement requires the same fence as uppercase D.
          if (!interactive) {
            if (!idleActivationArmed) armDaemonRestartWhenIdle();
          } else if (forceDaemonRestart) {
            await restartDaemon("requested");
          }
          forceDaemonRestart = false;
          if (relaunchAfterBuild && !stopping) await relaunchApp();
        }
        continue;
      }

      // App changes make a bundle compiled from an older revision stale. A
      // daemon-only edit does not: the daemon survives the relaunch, so
      // sessions keep running while the window reloads.
      if (appChangeRevision !== buildAppRevision) {
        console.log(
          "[goddard-dev] More changes arrived during the build; waiting to rebuild.",
        );
        continue;
      }

      if (!interactive) {
        if (forceDaemonRestart) {
          await restartDaemon("requested");
          forceDaemonRestart = false;
        } else if (protocolDirty) {
          daemonRestartPending = true;
          relaunchAfterBuild = true;
          if (!idleActivationArmed) armDaemonRestartWhenIdle();
          continue;
        }
        await relaunchApp();
        continue;
      }

      // The daemon survives app relaunches, so a finished build only needs a
      // hint. A protocol change is the exception: the rebuilt app cannot
      // safely attach to the stale daemon, so 'b' must restart it first —
      // even auto-restart defers, since that restart would kill live sessions.
      if (protocolDirty) {
        daemonRestartPending = true;
        console.log(
          "[goddard-dev] App rebuilt, but the protocol changed — press b + enter to restart the daemon and relaunch.",
        );
      } else if (autoRestartEnabled() && app !== undefined) {
        // The app's "auto-restart" palette toggle is on and it is still
        // running; an app the user quit stays quit.
        console.log(
          daemonRebuilt
            ? "[goddard-dev] App rebuilt — auto-restarting (the daemon also rebuilt; press b + enter to restart it)."
            : "[goddard-dev] App rebuilt — auto-restarting.",
        );
        await relaunchApp();
      } else {
        console.log(
          daemonRebuilt
            ? "[goddard-dev] App and daemon rebuilt — press b + enter to restart both, a + enter to relaunch the app only."
            : "[goddard-dev] App rebuilt — press a + enter to relaunch.",
        );
      }

      if (relaunchAfterBuild) {
        relaunchAfterBuild = false;
        if (forceDaemonRestart) {
          await restartDaemon("requested");
          if (!stopping) await relaunchApp();
        } else if (!protocolDirty) {
          await relaunchApp();
        }
      }
      forceDaemonRestart = false;
    }
  } finally {
    building = false;
    if (queuedBuild !== undefined && !stopping) void drainBuildQueue();
  }
}

async function cleanup(): Promise<void> {
  if (stopping) return;
  stopping = true;
  console.log("[goddard-dev] Stopping watcher, app, and daemon...");
  closeWatchers();
  clearRebuildTimer();
  closeCommandLoop();
  await stopApp();
  await stopDaemon();
  await serve?.stop();
  await releaseHyprlandRules();
}

process.on("SIGINT", () => void cleanup());
process.on("SIGTERM", () => void cleanup());

if (laned) {
  adoptAppLanes();
}
// What the last completed build left behind: on macOS the newest surviving
// complete runtime lanes, elsewhere cargo's outputs at appPath/daemonPath.
const completedAppAvailable = laned
  ? latestLane !== undefined
  : existsSync(appPath);
const daemonBinaryAvailable =
  externalDaemonAddress !== undefined ||
  (laned ? latestLane !== undefined : existsSync(daemonPath));
// --no-build never compiles, so it can only start when a completed build
// exists to launch. Fail before the feed and watchers come up.
const noBuildViable = noBuild && completedAppAvailable && daemonBinaryAvailable;
if (noBuild && !noBuildViable) {
  console.error(
    "[goddard-dev] --no-build requested but there is no completed build to launch.",
  );
  process.exit(1);
}
startWatchers();
if (serveMode) {
  try {
    // Update archives are disposable build outputs, separate from app data.
    serve = await startDevServe({
      root,
      workDir: join(wakuCacheDir(), "dev-serve"),
      log: (line) => console.log(`[goddard-dev] ${line}`),
    });
  } catch (error) {
    console.error("[goddard-dev] Could not start the update feed:", error);
    closeWatchers();
    process.exit(1);
  }
}
const runInitialBuild = !noBuild;
building = true;
// A previous session's completed bundle is usable during the very first
// rebuild too. Start its daemon and accept commands while the initial build
// is running — lane copies mean the compile can't touch either binary.
if (completedAppAvailable && daemonBinaryAvailable) {
  try {
    await ensureDaemon();
  } catch (error) {
    console.error("[goddard-dev] Could not start the previous daemon:", error);
    // Retry with the freshly built daemon after the initial build.
  }
}
if (stopping) process.exit(0);
startCommandLoop();
if (interactive) printShortcuts();
// Interactive runs launch the newest completed build right away — the same
// path pressing a + enter mid-build takes — so testing never waits on the
// initial compile. Non-interactive runs keep build-first semantics so
// automation always gets current-tree bits; --wait opts back into that.
const laneSuffix = laned ? ` (lane ${latestLane})` : "";
if (
  completedAppAvailable &&
  daemonAddress !== undefined &&
  (noBuildViable || (interactive && !waitForBuild))
) {
  console.log(
    runInitialBuild
      ? `[goddard-dev] Launching the last completed build${laneSuffix}; the fresh build continues in the background.`
      : `[goddard-dev] --no-build: launching the last completed build${laneSuffix}; rebuilds are disabled.`,
  );
  await relaunchApp();
} else if (runInitialBuild && interactive) {
  console.log(
    completedAppAvailable
      ? "[goddard-dev] The app launches when this build finishes."
      : "[goddard-dev] No completed build yet — the app launches when this build finishes.",
  );
}
const initialAppRevision = appChangeRevision;
let daemonRebuilt = false;
let initialBuildSucceeded = true;
if (runInitialBuild) {
  try {
    initialBuildSucceeded = await build("app");
    hotEligible = initialBuildSucceeded;
  } catch (error) {
    console.error("[goddard-dev] The initial build failed:", error);
    initialBuildSucceeded = false;
  }
  daemonRebuilt = daemonBuildDirty;
  daemonBuildDirty = false;
  building = false;
  if (stopping) process.exit(0);
  // Serve runs keep going: the feed, tunnel, and any running runtime stay up
  // and the next source edit retries the build. Other modes still fail fast —
  // without a completed build there is nothing to run.
  if (!initialBuildSucceeded && !serveMode) {
    await cleanup();
    process.exit(1);
  }
} else {
  building = false;
}

try {
  if (daemonAddress === undefined) await ensureDaemon();
} catch (error) {
  if (!serveMode) {
    console.error("[goddard-dev]", error);
    await cleanup();
    process.exit(1);
  }
  // A serve watcher exists to publish builds, so a daemon that cannot start
  // (no completed runtime yet, or a broken one) is not fatal. 'd' and every
  // successful build retry it.
  console.error("[goddard-dev] Could not start the daemon:", error);
  daemonRestartPending = true;
}

if (stopping) process.exit(0);
if (!initialBuildSucceeded) {
  // Serve mode only — other modes exited above. The running previous runtime
  // and the feed are untouched; say so once instead of the rebuild hints.
  console.error(
    "[goddard-dev] The initial build failed; edit the source to retry — the watcher and update feed stay up.",
  );
  if (queuedBuild !== undefined) void drainBuildQueue();
} else if (appChangeRevision === initialAppRevision) {
  // An app already running a completed lane gets the same treatment a rebuild
  // gets in drainBuildQueue: auto-restart only on the palette toggle, and the
  // 'b' instruction whenever the protocol moved under it.
  if (app !== undefined && runInitialBuild && !relaunchAfterBuild) {
    if (protocolDirty) {
      daemonRestartPending = true;
      console.log(
        "[goddard-dev] App rebuilt, but the protocol changed — press b + enter to restart the daemon and relaunch.",
      );
    } else if (interactive && autoRestartEnabled()) {
      console.log(
        daemonRebuilt
          ? "[goddard-dev] App rebuilt — auto-restarting (the daemon also rebuilt; press b + enter to restart it)."
          : "[goddard-dev] App rebuilt — auto-restarting.",
      );
      await relaunchApp();
    } else {
      console.log(
        daemonRebuilt
          ? "[goddard-dev] App and daemon rebuilt — press b + enter to restart both, a + enter to relaunch the app only."
          : "[goddard-dev] App rebuilt — press a + enter to relaunch.",
      );
    }
  } else if (app === undefined || relaunchAfterBuild) {
    if (forceDaemonRestart) await restartDaemon("requested");
    if (!stopping) await relaunchApp();
  }
  forceDaemonRestart = false;
} else {
  console.log(
    "[goddard-dev] Changes arrived during the initial build; waiting to rebuild.",
  );
  if (queuedBuild !== undefined) void drainBuildQueue();
}

printBanner();
