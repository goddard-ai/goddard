# One desktop app

This app uses One v3 `3.30.2`. The app package pins the same
version, and its command wrapper refuses to run a different One CLI. One's
native build command downloads the compiler and macOS runtime pinned by that
CLI release.

## Set up the pinned toolchain

From the Goddard repository root, install the One CLI into the app's ignored
`.one-cli/` directory:

```sh
export ONE_VERSION=3.30.2
export ONE_CLI_PREFIX="$PWD/apps/one/.one-cli"
export ONE_NO_MODIFY_PATH=1
curl -fsSL https://onestack.dev/install.sh | sh
bun install --filter @waku/one --ignore-scripts
```

The installer verifies the downloaded CLI checksum and exact version. For
native macOS builds, use an Apple Silicon Mac with Xcode. The One preview
requires macOS 26 or later. On an older Mac, keep using the existing Goddard
desktop app. The first build also
downloads the native support files for this One release. The Computer Use
helper builds from the pinned Cua SDK and requires Git and Xcode’s Swift compiler.

## Check and build

Run these from the repository root. The wrapper checks that the CLI version
matches the package pin before invoking it.

```sh
export ONE_CLI_PREFIX="$PWD/apps/one/.one-cli"
bun run --filter @waku/one check
bun run --filter @waku/one build
```

To check link handling after a One upgrade on macOS 26 or later, run
`bun apps/one/scripts/smoke-macos-links.ts`. This builds a background app
with the preview router settings and Goddard’s link listener. It uses a
temporary URL scheme and leaves your installed apps and data alone. The
check expects one delivery at launch and two more when the same link is
opened twice, with the workspace mounted throughout.

The macOS app is written to
`apps/one/.one/native/macos/Goddard.app`. The build bundles the Rust daemon,
agent CLI, runtime host, JavaScript REPL, and Computer Use helper. The
helper uses the preview’s own bundle identifier for macOS permissions.
The build signs and verifies the app and its helpers.
It uses ad hoc signing by
default; set `GODDARD_ONE_CODESIGN_IDENTITY` to use a local signing identity.
This is a development build, not a release distribution or notarization flow.

After building, run `bun apps/one/scripts/smoke-macos-daemon.ts` from the
repository root. It starts the bundled daemon with temporary data, writes
a test project, task, transcript, and draft, then verifies that they survive
a daemon restart. It also checks staged-only commits in a disposable
worktree, checkpoint rewind of a fixture turn, and terminal reconnect.
It archives and restores two disposable worktrees. Ordinary archive must
restore edited and untracked files. The clean option must restore only
the committed files.
During a landing, it reconnects the client, cancels a second queued
landing, and checks that only the intended base advances. After restart,
each linked task must show one landing notice and the canceled task must
retain its cancellation message.
The check also verifies that the daemon installs its Computer Use helper,
that the generated skill matches its tool list, and that the JavaScript REPL
retains state between calls. The checks run without opening the desktop app,
capturing the screen, or sending desktop input. Local fixture providers
handle prompts. After a simulated lost reply and daemon restart, the checks
verify that the replacement prompt reached the fixture once, the transcript
kept its attachment, and the unwanted worktree edit was reverted.
It also simulates an older checkpoint index and checks that the bundled
daemon repairs it on startup and preserves it on the next restart.

To check a task moved to a worktree, run
`bun apps/one/scripts/smoke-macos-daemon.ts --move-only`. The check creates a
branch and saves the worktree base after separate daemon restarts. A local
recording provider verifies that the move notice survives those edits, reaches
the first confirmed prompt and stays out of the transcript. A second task
loses the acknowledgement and must retain the pending notice after restart.
Set `GODDARD_ONE_SMOKE_ROLLBACK_APP=/Applications/Goddard.app` to create
the move with the GPUI daemon and test a read-only rollback. GPUI 0.18.0
cannot display the pending notice through its session API after restart.
One verifies the notice before and after the rollback. Set
`GODDARD_ONE_SMOKE_SSH=1` to repeat the lost-reply check over loopback
OpenSSH. It restarts the disposable remote daemon between edits and
compares the checked-out Git branch with the saved task workspace.

The same check switches a task between two repositories and restarts the
daemon. It verifies that the provider runs in the new checkout and that
a delayed acknowledgement cannot clear a later switch from another client.

To check remote reconnects alone, run
`bun apps/one/scripts/smoke-macos-daemon.ts --remote-only`. Set
`GODDARD_ONE_SMOKE_SSH=1` to include loopback SSH. The check disconnects
a direct client or stops an SSH master, then delivers delayed callbacks
from the old connection. The replacement must reconnect automatically
and show a task title changed by a second client.

To check prompt recovery alone, run
`bun apps/one/scripts/smoke-macos-daemon.ts --prompt-only`. Set
`GODDARD_ONE_SMOKE_SSH=1` to include loopback SSH. The SSH check drops
the replies to a queued prompt and an accepted steer, reconnects, and
counts requests at the fixture provider. Each must arrive once, while a
rejected steer must remain queued.

The prompt suite also restores a missing worktree from a saved snapshot.
To run just that case, use
`bun apps/one/scripts/smoke-macos-daemon.ts --recovery-only`. After a
daemon restart, the check confirms that the restored worktree contains
the saved edit, the original checkout is unchanged, and the provider
received the queued follow-up exactly once.

To check just MCP integrations, run
`bun apps/one/scripts/smoke-macos-daemon.ts --integrations-only` from the
repository root. The test uses a temporary provider configuration and a
loopback HTTP server. It checks that turning integrations off stops new
requests from a running client and that turning them back on restores
access. It uses no provider login or external service.

To test the relocated archive locally with OpenSSH enabled, choose a
new zip path and run from the repository root:

```sh
GODDARD_ONE_SMOKE_SSH=1 bun apps/one/scripts/smoke-macos-preview.ts ./Goddard-One-preview.zip
```

The ZIP appears at the requested path only after verification passes. If
another file appears there during the checks, the script leaves it intact.

The SSH test starts a temporary loopback server with fixture keys and data.
It verifies that only an explicit first connection accepts a new host key
and that both connection modes reject a changed key. It uses a temporary
known-hosts file and leaves your SSH configuration untouched.
It also checks release installation, checksum rejection, bundled-daemon upload
fallback, passphrase prompts, automatic reconnection after losing an SSH
control connection, and cleanup. It repeats the archive, landing, and
cancellation checks over the SSH connection.

To check daemon upgrade and rollback on fixture data, point the smoke test at an
installed Rust desktop app:

```sh
GODDARD_ONE_SMOKE_ROLLBACK_APP=/Applications/Goddard.app bun apps/one/scripts/smoke-macos-daemon.ts
```

The check starts the installed daemon in a temporary profile and creates
a task, two queued follow-ups, two drafts, and two disabled MCP server
configurations. The preview queues a new prompt and removes one of the
original follow-ups. The test stops the preview daemon abruptly after
it acknowledges a draft edit. The installed daemon must read and edit
that draft, see both remaining follow-ups in order, and remove the first
one. Both daemons must preserve the MCP settings and provider assignments.
One then edits the task draft again and runs the smoke checks.
The older daemon then opens the same profile, reads the transcript and
landing history, and edits the draft again. On the final restart, One must
read that edit, only the remaining follow-up, the untouched new-task
draft, the saved rewind draft with its attachment, and the fork and
landing history.

To check an existing release-profile archive with the same rollback test,
run this from the repository root with the path to your ZIP.

```sh
GODDARD_ONE_SMOKE_ROLLBACK_APP=/Applications/Goddard.app bun apps/one/scripts/smoke-macos-preview.ts --verify ./Goddard-One-release.zip --release
```

Every **One desktop** workflow run unpacks the macOS archive and checks
the app signature, deployment targets, profile-specific app icon, WebKit
terminal, runtime host, and bundled daemon. The check fails if a bundled
executable or library requires a newer macOS version than the app declares.
It also checks linked libraries and their search paths after relocation.
If a dependency points to a build directory or a Homebrew installation,
bundle the library with the app or link against a macOS system library.
To download the zip, run the workflow manually. Only manual runs upload
the verified archive as a macOS artifact.

The preview is ad hoc signed. Its managed daemon
requires an explicit `GODDARD_DEV_DATA_DIR`. When running the preview,
point that variable at the absolute path of a fresh private directory and
clear inherited external-daemon settings. The bundled daemon uses the
directory as its home, including for startup migrations. Tools launched by
the daemon may need separate Git settings and provider logins. Environment
credentials and access to project files are still inherited. Keep the unpacked preview in its own directory.
Both applications are named `Goddard.app`, so copying the preview over an
existing installation replaces that installation. The preview uses its own
bundle identifier.

Use the same `GODDARD_DEV_DATA_DIR` path each time you reopen a managed
preview. One uses that path to identify saved drafts, pending message
records and unread replies. Changing the path, even to an alias for the
same folder, selects a different profile. Before upgrading an earlier
preview that shared one local profile, finish any pending sends and copy
out saved drafts you need. The earlier records stay in storage, but One
cannot determine which preview directory should inherit them.

For remote hosts, finish pending sends and save any draft text you need
before upgrading from a preview that keyed drafts by host ID alone.
Renaming a host keeps its drafts. Changing the SSH destination, direct
address or token switches to a separate set of drafts. Restoring the
previous connection on the same host record restores access to its drafts.
Older direct connections need to reconnect once to refresh offline projects.

To return to the Rust desktop after trying the isolated preview, quit the
preview and open your existing installation. Keep the preview data directory
separate from the Rust installation's data. Preview-created tasks stay in
the preview data directory.

With the packaged preview already open, use
`goddard-preview://task/<task-id>?message=<message-id>` to open a task
in the local catalog or a loaded remote catalog. Use
`goddard-preview://new-task?prompt=<encoded-text>` to stage a draft.
The preview has a dedicated scheme so the Rust desktop keeps handling
`goddard://` links.


To build the bundle with a release-profile daemon, run:

```sh
bun run --filter @waku/one build:release
```

This builds and signs a local preview at the same app path as the development
build. Pass `--release` when packaging that build. If you set
`GODDARD_BUILD_NUMBER` during the build, keep it set to the same value
for verification.

```sh
bun apps/one/scripts/smoke-macos-preview.ts ./Goddard-One-release.zip --release
```

To retest an existing ZIP from a trusted build, check out its source revision
and run the following command. The verifier executes the bundled helpers
and daemon in a temporary directory and leaves the ZIP unchanged. Omit
`--release` for a debug-profile daemon.

```sh
bun apps/one/scripts/smoke-macos-preview.ts --verify ./Goddard-One-release.zip --release
```

To verify a release archive after the release process has signed and notarized
the app and stapled its ticket, set `APPLE_TEAM_ID` to the expected ten-character
team ID and run the stricter check.

```sh
bun apps/one/scripts/smoke-macos-preview.ts --verify ./Goddard-One-release.zip --release --distribution-team "$APPLE_TEAM_ID"
```

Before running any bundled helper, this checks the Developer ID Application
signatures, team, hardened runtime and signing timestamps for the app, bundled
tools and native libraries. It also validates the stapled ticket and runs a
Gatekeeper assessment. An ad hoc preview will fail this check. The verifier
does not submit the app for notarization.

To obtain a verified archive from CI, enable `release_profile` when
dispatching the **One desktop** workflow. Launch either preview with
`GODDARD_DEV_DATA_DIR` pointing to isolated preview data. Release distribution
and notarization use a separate release process.

Onyxia's Panda styles are generated automatically for `dev`, `check`, and
`build`, or manually with `bun run --filter @waku/one styles`. Generated files
are ignored. The shell is being migrated to the recipes incrementally. The
package is pinned to `1.0.0-beta.6` because the published
beta.5 package does not export the Panda preset present in the local checkout.

For local development, run `bun run --filter @waku/one dev`. To attach it to
an isolated development daemon, set the runtime variables described below for
the development process. Do not put a daemon token in `ONE_PUBLIC_*` build
variables; One embeds those values in generated app code.

On macOS, the app also reads `GODDARD_DAEMON_ADDRESS` and
`GODDARD_DAEMON_TOKEN` from its process environment, matching the existing
desktop's external-daemon mode. Set both or neither. These values are read
at runtime; they are not compiled into the app. A Goddard task shell can
inherit these variables from its serving daemon, so check or clear them before
starting a preview. Attaching does not make the app the daemon's owner.
The packaged app attempts to launch its bundled daemon when neither variable
is set. Fresh-install settings initialization and native startup still need
verification.

To verify this connection mode, use an isolated daemon and launch the packaged
app from a process with both variables set. Confirm that the workspace loads
and that the daemon remains running after the app quits. Launching with only
one variable should report the missing counterpart without displaying the
token. The runtime connection and shutdown behavior still need native testing.
