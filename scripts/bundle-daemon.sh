#!/usr/bin/env bash

# Packages goddard-daemon alone for SSH remotes: the desktop fetches
# goddard-daemon-<version>-<target-triple>.tar.gz from the release bucket
# when a remote host needs the daemon installed or upgraded. Runs on the
# platform runners the Release workflow already uses, so the triple always
# matches the machine that built it.

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

target_dir="${CARGO_TARGET_DIR:-target}"
version="$(cargo metadata --no-deps --format-version 1 | sed -n 's/.*"name":"waku","version":"\([^"]*\)".*/\1/p')"
target_triple="$(rustc -vV | sed -n 's/^host: //p')"

staging="$(mktemp -d)"
trap 'rm -rf -- "$staging"' EXIT
mkdir -p "$staging/bin" "$target_dir/release"

case "${1:-}" in
  "")
    cargo build --locked --release --package waku-daemon --bin goddard-daemon
    archive="goddard-daemon-${version}-${target_triple}.tar.gz"
    install -m 0755 "$target_dir/release/goddard-daemon${EXE_SUFFIX:-}" "$staging/bin/goddard-daemon"
    ;;
  --go-candidate)
    case "$(go env GOHOSTOS)" in
      darwin|linux) ;;
      *) printf 'Go candidate bundles require macOS or Linux\n' >&2; exit 1 ;;
    esac
    host_binary="${WAKU_RUNTIME_HOST_BIN:-}"
    if [[ -z "$host_binary" ]]; then
      cargo build --locked --release --package waku-runtime-host --bin waku-runtime-host
      host_binary="$target_dir/release/waku-runtime-host"
    fi
    iroh_binary="${GODDARD_IROH_BIN:-}"
    if [[ -z "$iroh_binary" ]]; then
      cargo build --locked --release --package waku-share --bin goddard-iroh
      iroh_binary="$target_dir/release/goddard-iroh"
    fi
    agent_binary="${GODDARD_AGENT_BIN:-}"
    if [[ -z "$agent_binary" ]]; then
      cargo build --locked --release --package waku-agent --bin goddard-agent
      agent_binary="$target_dir/release/goddard-agent"
    fi
    archive="goddard-daemon-go-candidate-${version}-${target_triple}.tar.gz"
    (
      cd "$root/daemon-go"
      CGO_ENABLED=1 GOOS="$(go env GOHOSTOS)" GOARCH="$(go env GOHOSTARCH)" \
        ./scripts/go-with-whistle.sh build -trimpath -ldflags="-X github.com/goddard-ai/goddard/daemon-go/internal/whistle.releaseBuild=1" -o "$staging/bin/goddard-daemon" ./cmd/goddard-daemon
    )
    install -m 0755 "$iroh_binary" "$staging/bin/goddard-iroh"
    install -m 0755 "$host_binary" "$staging/bin/waku-runtime-host"
    install -m 0755 "$agent_binary" "$staging/bin/goddard-agent"
    ;;
  *)
    printf 'Usage: %s [--go-candidate]\n' "$0" >&2
    exit 2
    ;;
esac

tar -C "$staging" -czf "$target_dir/release/$archive" bin
(cd "$target_dir/release" && shasum -a 256 "$archive" >"$archive.sha256")
printf 'Created %s\n' "$target_dir/release/$archive"
