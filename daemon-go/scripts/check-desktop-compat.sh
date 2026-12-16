#!/bin/sh
# Exercise the desktop supervisor and client against a marked Go fixture.
# Requires Bun and the workspace's installed JavaScript dependencies.
set -eu
project_dir=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
fixture_dir=$(mktemp -d "${TMPDIR:-/tmp}/goddard-go-desktop.XXXXXX")
trap 'rm -rf "$fixture_dir"' EXIT HUP INT TERM
cd "$project_dir/daemon-go"
go build -o "$fixture_dir/goddard-go-fixture" ./cmd/goddard-go-fixture
cd "$project_dir"
if [ -z "${GODDARD_RUNTIME_HOST_BINARY:-}" ] && [ -x "$project_dir/target/debug/waku-runtime-host" ]; then
  GODDARD_RUNTIME_HOST_BINARY="$project_dir/target/debug/waku-runtime-host"
  export GODDARD_RUNTIME_HOST_BINARY
fi
GODDARD_GO_FIXTURE_BINARY="$fixture_dir/goddard-go-fixture" bun test apps/one/src/managed-daemon-go.test.ts
