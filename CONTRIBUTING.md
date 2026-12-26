# Contributing to Goddard

This guide covers development setup, checks, and contribution policies.
For the product overview and installation, see [README.md](README.md).

## Development setup

The debug app requires:

- macOS, Linux (Wayland or X11), or Windows 10 1809 and newer
- Rust 1.96 or newer
- Bun
- A supported agent CLI when testing a provider integration

On Ubuntu and Debian, install the Linux compiler and GPUI runtime
prerequisites with:

```sh
sudo apt install build-essential clang cmake pkg-config libfontconfig-dev \
  libwayland-dev libx11-xcb-dev libxkbcommon-x11-dev libvulkan1 \
  xdg-desktop-portal
```

Equivalent packages are available on Fedora, Arch, and other desktop Linux
distributions. A working Vulkan or OpenGL driver is required at runtime.

Install dependencies and start the development watcher from the repository
root:

```sh
bun install
bun run dev
```

On macOS the watcher builds and signs `temp/debug/Goddard Debug.app` (a symlink
to the newest completed lane, so `mbx clean` never strands the last build); on
Linux and Windows it builds `target/debug/goddard`. The watcher also manages
the separate provider daemon. Keep it running while you work; do not start a
second watcher or launch a second debug app yourself.

After a successful rebuild, type `a` and Enter in the watcher terminal to
relaunch the app, or `b` and Enter to restart the daemon as well. Quitting the
app leaves the watcher running. Type `q` and Enter, or press Ctrl-C, to stop
the watcher and its processes.

The embedded browser is available on macOS and Windows. Computer use is
experimental, with platform-specific requirements described in the
[computer-use guide](docs/computer-use.md).

Windows needs the MSVC toolchain (Visual Studio Build Tools with the C++
workload and the Windows SDK) so Cargo can link and so the resource compiler
is available for the executable's icon and version block.

### Live style edits on Apple Silicon

Start the watcher with `bun run dev --hot-reload`. The first launch builds
the normal debug app, downloads a checksum-verified Dioxus CLI 0.7.10 into
`temp/hot-reload/`, then builds a separate signed app. This requires a
macOS development signing identity. The first build can take several minutes.

Wait for `GPUI hot reload connected`, then change an existing style literal
in one Rust file under `src/`, for example `.gap(px(8.0))` to
`.gap(px(12.0))`. Look for `GPUI hot reload applied` and check the open
window. The patcher accepts selected pixel and color literals. Other edits,
including changes to types, and failed patches use the normal build workflow.
Press `a` after that build to resume live edits, or `b` when the watcher
reports a protocol change. Each patch loads a large library, so the
watcher also requests a full rebuild after 12 patches. Run `bun run dev`
without the flag for the normal workflow.

## Linux bundle

To produce a distro-compatible release archive with the desktop and daemon
binaries, desktop entry, icon, and license:

```sh
./scripts/bundle-linux.sh
```

The archive is written under `target/release` with an install-prefix layout
(`bin/` and `share/`) beneath one versioned directory. It intentionally does
not bundle system graphics libraries; distribution packages should declare
those runtime dependencies normally.

`install.sh` — fetched from
`https://raw.githubusercontent.com/goddard-ai/goddard/main/install.sh` — is what
users run to install that archive. Point it at a local build to exercise it
without publishing:

```sh
GODDARD_BUNDLE_PATH=target/release/Goddard-<version>-<target>.tar.gz \
  sh install.sh
```

Replace `<version>` and `<target>` with the archive's actual version and target
from `target/release`.

[docs/linux.md](docs/linux.md) documents both paths for users.

## Windows bundle

To produce the portable archive and the installer, on Windows:

```sh
bun scripts/bundle-windows.ts
```

The script targets the host architecture by default. To build the other
Windows architecture — for example the x86_64 release from an Arm64 Windows
VM, which needs the x64 MSVC build tools installed alongside the arm64 ones:

```sh
bun scripts/bundle-windows.ts --target x86_64-pc-windows-msvc
```

Both land under `target/release`. The zip holds the two executables side by
side beneath one versioned directory — the layout Goddard needs to find its
daemon — and the installer is built from
[`resources/windows/waku.iss`](resources/windows/waku.iss), so Inno Setup 6.3
or newer must be installed (`choco install innosetup`) — the architecture
gate uses identifiers added in 6.3. Set `WINDOWS_CERTIFICATE`
(base64 `.pfx`) and `WINDOWS_CERTIFICATE_PASSWORD` to Authenticode-sign them;
without those the script packages unsigned binaries and says so.
[docs/windows.md](docs/windows.md) documents installing for users, and
[RELEASING.md](RELEASING.md) the signed update feed.

## Making changes

Use `main` as the base for contributions. It contains validated code, while
`dev` is a rough checkpoint branch that may contain broken or unfinished work.
Published release tags identify exactly what shipped. Maintainers promote
release candidates through the [release PR process](RELEASING.md#cutting-a-release).

- Before starting work on anything larger than a bug fix, open an issue and
  discuss the proposal first.
- Keep changes focused and follow the existing Rust and GPUI conventions.
- Keep filesystem, process, network, and other blocking work off the UI thread.
  Rendering and row-building paths must read data already held in memory.
- Keep long collections virtualized and per-frame work proportional to visible
  content.
- Make every mouse control keyboard-operable, preserve visible focus, honor
  reduce-motion settings, and do not communicate state with color alone.
- Prefer provider-neutral behavior when a change applies to every agent, while
  preserving provider-native event order and session semantics.
- Add or update tests for behavior that can be verified without the UI.

### Updating GPUI

Develop GPUI changes on [the fork’s dev branch](https://github.com/goddard-ai/gpui/tree/dev).
Goddard pins a specific commit so builds stay reproducible as the branch
advances. When adopting a new revision, set all GPUI `rev` entries in
`Cargo.toml` to the same full commit SHA and commit the updated `Cargo.lock`
alongside it.

## Checks

Run the focused checks relevant to your change, then run the full baseline
before opening a pull request:

```sh
cargo fmt --package waku --package waku-protocol --package waku-client --package waku-core --package waku-daemon -- --check
cargo check
cargo test
bun run protocol:check
bun run --filter @waku/client check
bun run --filter @waku/client test
```

When a Rust wire type changes, run `bun run protocol:generate` and commit the
updated files under `packages/waku-client/src/generated`.

For user-visible changes, wait for the watcher to report a successful rebuild
and validate the freshly relaunched app. Include screenshots or a short
recording in the pull request when they make the result easier to review.

## Pull requests

Use the [pull request template](.github/pull_request_template.md).

- Explain the problem and the chosen solution.
- List the checks you ran.
- Call out known limitations or follow-up work.
- Link the related issue, if one exists.
- Add a `.changelog/<prefix>-<slug>.md` fragment (one bullet) for user-visible
  changes — `highlight-` for headline features, `feat-` for other features,
  `exp-` for experimental opt-ins, `fix-` for bugs that existed in a released
  version. A non-highlight fragment may add a topic group as a second
  segment — `<prefix>-<group>-<slug>.md` — to file under a `- **Group**`
  subsection (the vocabulary lives in `scripts/changelog.ts`).
  `bun run changelog`
  folds them into `CHANGELOG.md` at release time. Highlight fragments must
  embed a screenshot or recording via `![](media/<slug>.{png,gif,mp4,mov})`
  with the asset at `.changelog/media/<slug>.<ext>`.

## License

By contributing, you agree that your contribution will be licensed under the
[GNU General Public License v3.0 only](LICENSE).
