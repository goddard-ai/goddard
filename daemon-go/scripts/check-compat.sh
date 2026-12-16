#!/bin/sh
# Run the experimental daemon tests with the Rust daemon and host oracles.
# Build the three target/debug executables and the waku-drivers projection_oracle
# example first, or override their paths with the GODDARD_* variables below.
# Build the example with: mbx build -p waku-drivers --example projection_oracle
set -eu

project_dir=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
GODDARD_COMPAT_DAEMON=${GODDARD_COMPAT_DAEMON:-"$project_dir/target/debug/goddard-daemon"}
GODDARD_RUNTIME_FIXTURE_BINARY=${GODDARD_RUNTIME_FIXTURE_BINARY:-"$project_dir/target/debug/waku-runtime-fixture"}
GODDARD_RUNTIME_HOST_BINARY=${GODDARD_RUNTIME_HOST_BINARY:-"$project_dir/target/debug/waku-runtime-host"}
GODDARD_PROJECTION_ORACLE=${GODDARD_PROJECTION_ORACLE:-"$project_dir/target/debug/examples/projection_oracle"}
# The tests run from daemon-go, so preserve relative overrides from the caller.
case $GODDARD_COMPAT_DAEMON in /*) ;; *) GODDARD_COMPAT_DAEMON="$PWD/$GODDARD_COMPAT_DAEMON" ;; esac
case $GODDARD_RUNTIME_FIXTURE_BINARY in /*) ;; *) GODDARD_RUNTIME_FIXTURE_BINARY="$PWD/$GODDARD_RUNTIME_FIXTURE_BINARY" ;; esac
case $GODDARD_RUNTIME_HOST_BINARY in /*) ;; *) GODDARD_RUNTIME_HOST_BINARY="$PWD/$GODDARD_RUNTIME_HOST_BINARY" ;; esac
case $GODDARD_PROJECTION_ORACLE in /*) ;; *) GODDARD_PROJECTION_ORACLE="$PWD/$GODDARD_PROJECTION_ORACLE" ;; esac
for executable in "$GODDARD_COMPAT_DAEMON" "$GODDARD_RUNTIME_FIXTURE_BINARY" "$GODDARD_RUNTIME_HOST_BINARY" "$GODDARD_PROJECTION_ORACLE"; do
    if [ ! -f "$executable" ] || [ ! -x "$executable" ]; then
        printf 'Required compatibility executable is unavailable: %s\n' "$executable" >&2
        exit 1
    fi
done
export GODDARD_COMPAT_DAEMON GODDARD_RUNTIME_FIXTURE_BINARY GODDARD_RUNTIME_HOST_BINARY GODDARD_PROJECTION_ORACLE
cd "$project_dir/daemon-go"
go test -race -count=1 ./...
