//go:build darwin || linux

package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestFixtureProviderVersionMatchesRustWire(t *testing.T) {
	rustBinary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if rustBinary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to the Rust daemon")
	}
	root, rustRoot := t.TempDir(), t.TempDir()
	searchDir := filepath.Join(root, "search")
	if err := os.Mkdir(searchDir, 0700); err != nil {
		t.Fatal(err)
	}
	searchPath := "/usr/bin:/bin"
	lookupEnv := providers.SearchEnvironment{InheritedPath: &searchPath, ShellPath: &searchDir, Home: rustRoot}
	provider, commandName := "", ""
	for _, candidate := range [][2]string{{"antigravity", "agy"}, {"deepSeek", "dsh"}, {"ohMyPi", "omp"}, {"fx", "fx"}, {"muse", "muse"}, {"pi", "pi"}, {"devin", "devin"}, {"droid", "droid"}, {"grok", "grok"}} {
		if _, found := lookupEnv.FindExecutable(candidate[1]); !found {
			provider, commandName = candidate[0], candidate[1]
			break
		}
	}
	lookupPath := filepath.Join(root, "interactive-provider")
	if err := os.WriteFile(lookupPath, []byte("#!/bin/sh\nprintf '7.6\\n'\n"), 0700); err != nil {
		t.Fatal(err)
	}
	shell := filepath.Join(root, "fixture-shell")
	if err := os.WriteFile(shell, []byte("#!/bin/sh\nprintf 'profile noise\\n'\ncase \"$*\" in\n  *\"command -v\"*) printf '%s\\000%s\\000' \"$FIXTURE_LOOKUP_NAME\" \"$FIXTURE_LOOKUP_PATH\" > \"$GODDARD_SHELL_ENV_CAPTURE_FILE\" ;;\n  *) printf 'PATH=%s\\000FIXTURE_SHELL_VALUE=present\\000' \"$FIXTURE_PROVIDER_PATH\" > \"$GODDARD_SHELL_ENV_CAPTURE_FILE\" ;;\nesac\n"), 0700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("FIXTURE_PROVIDER_PATH", searchDir)
	t.Setenv("FIXTURE_LOOKUP_NAME", commandName)
	t.Setenv("FIXTURE_LOOKUP_PATH", lookupPath)
	shellOwner, err := NewProviderShellOwner(shell)
	if err != nil {
		t.Fatal(err)
	}
	b := &FixtureProviderProbeBackend{Config: providers.FastProbeConfig{CacheDir: root, Environment: providers.SearchEnvironment{InheritedPath: &searchPath}}, Shell: shellOwner}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: b}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Pair: func(_ context.Context, _ string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	candidate := openFixtureClient(t, strings.TrimPrefix(server.URL, "http://"))
	defer candidate.Close()
	cmd := exec.Command(rustBinary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + rustRoot, "ZDOTDIR=" + rustRoot, "SHELL=" + shell, "FIXTURE_PROVIDER_PATH=" + searchDir, "FIXTURE_LOOKUP_NAME=" + commandName, "FIXTURE_LOOKUP_PATH=" + lookupPath, "GODDARD_DATA_DIR=" + rustRoot, "GODDARD_DEV_DATA_DIR=" + rustRoot, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + searchPath}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	ready := make(chan string, 1)
	go func() {
		var value struct {
			Address string `json:"address"`
		}
		_ = json.NewDecoder(bufio.NewReader(stdout)).Decode(&value)
		ready <- value.Address
	}()
	var address string
	select {
	case address = <-ready:
		if address == "" {
			t.Fatal("Rust daemon did not start")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon readiness timed out")
	}
	rust := openFixtureClient(t, address)
	defer rust.Close()
	send := func(client *websocket.Conn, id int, provider string, binary any) map[string]any {
		t.Helper()
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		command := map[string]any{"type": "probeProvider", "provider": provider, "binaryOverride": binary, "discoverModels": false, "probeVersion": true}
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var frame map[string]any
			if err := client.ReadJSON(&frame); err != nil {
				t.Fatal(err)
			}
			if frame["type"] == "response" && frame["requestId"] == requestID {
				outcome, _ := frame["outcome"].(map[string]any)
				if outcome["status"] != "ok" {
					t.Fatalf("probe failed: %+v", frame)
				}
				return outcome["payload"].(map[string]any)
			}
		}
	}
	for path, version := range map[string]string{filepath.Join(root, "goddard-version-helper"): "4.5", filepath.Join(searchDir, "goddard-version-helper"): "6.7"} {
		if err := os.WriteFile(path, []byte("#!/bin/sh\nprintf '"+version+"\\n'\n"), 0700); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(filepath.Join(root, "goddard-local-helper"), []byte("#!/bin/sh\nprintf '8.9\\n'\n"), 0700); err != nil {
		t.Fatal(err)
	}
	for i, body := range []string{
		`printf 'codex v1.2.3-beta\n'`,
		`printf 'provider 2.4.0\n' >&2; exit 2`,
		`printf 'warning\n'; printf 'version 3.4\n' >&2`,
		`printf '[v1.2] 3.4\n'`,
		`printf 'no version\n'`,
		`goddard-version-helper`,
		`goddard-local-helper`,
		`test "$FIXTURE_SHELL_VALUE" = present && printf '9.1\n'`,
	} {
		path := filepath.Join(root, fmt.Sprintf("cli-%d", i))
		if err := os.WriteFile(path, []byte("#!/bin/sh\n"+body+"\n"), 0700); err != nil {
			t.Fatal(err)
		}
		got, want := send(candidate, i+10, "codex", path), send(rust, i+10, "codex", path)
		gotProbe, wantProbe := got["probe"].(map[string]any), want["probe"].(map[string]any)
		if !reflect.DeepEqual(got["version"], want["version"]) || gotProbe["installed"] != wantProbe["installed"] || gotProbe["path"] != wantProbe["path"] {
			t.Fatalf("case %d: Go=%+v Rust=%+v", i, got, want)
		}
		if i == 5 && want["version"] != "6.7" {
			t.Fatalf("Rust did not prefer the configured helper path: %+v", want)
		}
		if i == 6 && want["version"] != "8.9" {
			t.Fatalf("Rust did not find the helper beside the provider: %+v", want)
		}
		if i == 7 && want["version"] != "9.1" {
			t.Fatalf("Rust did not apply the captured shell environment: %+v", want)
		}
	}
	t.Run("interactive default lookup", func(t *testing.T) {
		if provider == "" {
			t.Skip("all candidate commands exist in standard paths")
		}
		got, want := send(candidate, 90, provider, nil), send(rust, 90, provider, nil)
		gotProbe, wantProbe := got["probe"].(map[string]any), want["probe"].(map[string]any)
		if got["version"] != "7.6" || want["version"] != "7.6" || gotProbe["path"] != lookupPath || wantProbe["path"] != lookupPath {
			t.Fatal("interactive lookup or version differed from Rust")
		}
	})
}
