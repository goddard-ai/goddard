#!/bin/sh
# Run the experimental daemon tests with the Rust daemon and host oracles.
# Build the target/debug binaries and examples, or override their paths below.
# Build the example with: mbx build -p waku-drivers --example projection_oracle
# Build the Iroh adapter with: mbx build -p waku-share --bin goddard-iroh
# Build the agent CLI with: mbx build -p waku-agent --bin goddard-agent
# Build the broker oracle with: mbx build -p waku-base --example resource_broker_oracle
# Build the transcript oracle with: mbx build -p waku-store --example transcript_store_oracle
# Build the model cache oracle with: mbx build -p waku-protocol --example model_cache_oracle
# Build search oracles with: mbx build -p waku-store --example agent_search_oracle --example agent_history_oracle
# Build the session oracle with: mbx build -p waku-protocol --example session_model_oracle
# Build the driver wire oracle with: mbx build -p waku-protocol --example driver_wire_oracle
set -eu

project_dir=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
GODDARD_COMPAT_DAEMON=${GODDARD_COMPAT_DAEMON:-"$project_dir/target/debug/goddard-daemon"}
GODDARD_RUNTIME_FIXTURE_BINARY=${GODDARD_RUNTIME_FIXTURE_BINARY:-"$project_dir/target/debug/waku-runtime-fixture"}
GODDARD_RUNTIME_HOST_BINARY=${GODDARD_RUNTIME_HOST_BINARY:-"$project_dir/target/debug/waku-runtime-host"}
GODDARD_IROH_BIN=${GODDARD_IROH_BIN:-"$project_dir/target/debug/goddard-iroh"}
GODDARD_AGENT_CLI_BINARY=${GODDARD_AGENT_CLI_BINARY:-"$project_dir/target/debug/goddard-agent"}
GODDARD_PROJECTION_ORACLE=${GODDARD_PROJECTION_ORACLE:-"$project_dir/target/debug/examples/projection_oracle"}
GODDARD_RESOURCE_BROKER_ORACLE=${GODDARD_RESOURCE_BROKER_ORACLE:-"$project_dir/target/debug/examples/resource_broker_oracle"}
GODDARD_TRANSCRIPT_STORE_ORACLE=${GODDARD_TRANSCRIPT_STORE_ORACLE:-"$project_dir/target/debug/examples/transcript_store_oracle"}
GODDARD_COMPAT_MODEL_ORACLE=${GODDARD_COMPAT_MODEL_ORACLE:-"$project_dir/target/debug/examples/model_cache_oracle"}
GODDARD_SESSION_MODEL_ORACLE=${GODDARD_SESSION_MODEL_ORACLE:-"$project_dir/target/debug/examples/session_model_oracle"}
GODDARD_AGENT_SEARCH_ORACLE=${GODDARD_AGENT_SEARCH_ORACLE:-"$project_dir/target/debug/examples/agent_search_oracle"}
GODDARD_AGENT_HISTORY_ORACLE=${GODDARD_AGENT_HISTORY_ORACLE:-"$project_dir/target/debug/examples/agent_history_oracle"}
GODDARD_DRIVER_WIRE_ORACLE=${GODDARD_DRIVER_WIRE_ORACLE:-"$project_dir/target/debug/examples/driver_wire_oracle"}
# The tests run from daemon-go, so preserve relative overrides from the caller.
case $GODDARD_COMPAT_DAEMON in /*) ;; *) GODDARD_COMPAT_DAEMON="$PWD/$GODDARD_COMPAT_DAEMON" ;; esac
case $GODDARD_RUNTIME_FIXTURE_BINARY in /*) ;; *) GODDARD_RUNTIME_FIXTURE_BINARY="$PWD/$GODDARD_RUNTIME_FIXTURE_BINARY" ;; esac
case $GODDARD_RUNTIME_HOST_BINARY in /*) ;; *) GODDARD_RUNTIME_HOST_BINARY="$PWD/$GODDARD_RUNTIME_HOST_BINARY" ;; esac
case $GODDARD_IROH_BIN in /*) ;; *) GODDARD_IROH_BIN="$PWD/$GODDARD_IROH_BIN" ;; esac
case $GODDARD_AGENT_CLI_BINARY in /*) ;; *) GODDARD_AGENT_CLI_BINARY="$PWD/$GODDARD_AGENT_CLI_BINARY" ;; esac
case $GODDARD_PROJECTION_ORACLE in /*) ;; *) GODDARD_PROJECTION_ORACLE="$PWD/$GODDARD_PROJECTION_ORACLE" ;; esac
case $GODDARD_RESOURCE_BROKER_ORACLE in /*) ;; *) GODDARD_RESOURCE_BROKER_ORACLE="$PWD/$GODDARD_RESOURCE_BROKER_ORACLE" ;; esac
case $GODDARD_TRANSCRIPT_STORE_ORACLE in /*) ;; *) GODDARD_TRANSCRIPT_STORE_ORACLE="$PWD/$GODDARD_TRANSCRIPT_STORE_ORACLE" ;; esac
case $GODDARD_COMPAT_MODEL_ORACLE in /*) ;; *) GODDARD_COMPAT_MODEL_ORACLE="$PWD/$GODDARD_COMPAT_MODEL_ORACLE" ;; esac
case $GODDARD_SESSION_MODEL_ORACLE in /*) ;; *) GODDARD_SESSION_MODEL_ORACLE="$PWD/$GODDARD_SESSION_MODEL_ORACLE" ;; esac
case $GODDARD_AGENT_SEARCH_ORACLE in /*) ;; *) GODDARD_AGENT_SEARCH_ORACLE="$PWD/$GODDARD_AGENT_SEARCH_ORACLE" ;; esac
case $GODDARD_AGENT_HISTORY_ORACLE in /*) ;; *) GODDARD_AGENT_HISTORY_ORACLE="$PWD/$GODDARD_AGENT_HISTORY_ORACLE" ;; esac
case $GODDARD_DRIVER_WIRE_ORACLE in /*) ;; *) GODDARD_DRIVER_WIRE_ORACLE="$PWD/$GODDARD_DRIVER_WIRE_ORACLE" ;; esac
for executable in "$GODDARD_COMPAT_DAEMON" "$GODDARD_RUNTIME_FIXTURE_BINARY" "$GODDARD_RUNTIME_HOST_BINARY" "$GODDARD_IROH_BIN" "$GODDARD_AGENT_CLI_BINARY" "$GODDARD_PROJECTION_ORACLE" "$GODDARD_RESOURCE_BROKER_ORACLE" "$GODDARD_TRANSCRIPT_STORE_ORACLE" "$GODDARD_COMPAT_MODEL_ORACLE" "$GODDARD_SESSION_MODEL_ORACLE" "$GODDARD_AGENT_SEARCH_ORACLE" "$GODDARD_AGENT_HISTORY_ORACLE" "$GODDARD_DRIVER_WIRE_ORACLE"; do
    if [ ! -f "$executable" ] || [ ! -x "$executable" ]; then
        printf 'Required compatibility executable is unavailable: %s\n' "$executable" >&2
        exit 1
    fi
done
export GODDARD_COMPAT_DAEMON GODDARD_RUNTIME_FIXTURE_BINARY GODDARD_RUNTIME_HOST_BINARY GODDARD_IROH_BIN GODDARD_AGENT_CLI_BINARY GODDARD_PROJECTION_ORACLE GODDARD_RESOURCE_BROKER_ORACLE
export GODDARD_AGENT_SEARCH_ORACLE GODDARD_AGENT_HISTORY_ORACLE
export GODDARD_TRANSCRIPT_STORE_ORACLE GODDARD_COMPAT_MODEL_ORACLE GODDARD_SESSION_MODEL_ORACLE GODDARD_DRIVER_WIRE_ORACLE
cd "$project_dir/daemon-go"
# Apple Silicon links the pinned engine. Supply GODDARD_TEST_WHISTLE_MODEL
# and optionally GODDARD_TEST_WHISTLE_PCM (16 kHz mono signed 16-bit LE speech)
# to exercise transcription without downloading a model during the suite.
./scripts/go-with-whistle.sh test -race -count=1 ./...
