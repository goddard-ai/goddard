//go:build darwin || linux

package main

import (
	"bufio"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/gorilla/websocket"
)

func TestFixtureProviderShellOverWebSocket(t *testing.T) {
	t.Run("explicit", func(t *testing.T) { testFixtureProviderShellOverWebSocket(t, false) })
	t.Run("automatic", func(t *testing.T) {
		if _, err := backend.NewDefaultProviderShellOwner(); err != nil {
			t.Skip("account shell lookup unavailable")
		}
		testFixtureProviderShellOverWebSocket(t, true)
	})
}

func testFixtureProviderShellOverWebSocket(t *testing.T, automatic bool) {
	t.Helper()
	root, migrations := prepareFixture(t)
	binDir := filepath.Join(root, "provider-bin")
	if err := os.Mkdir(binDir, 0700); err != nil {
		t.Fatal(err)
	}
	program := filepath.Join(binDir, "codex")
	if err := os.WriteFile(program, []byte("#!/bin/sh\ntest \"$FIXTURE_SHELL_VALUE\" = present && printf '3.7\\n'\n"), 0700); err != nil {
		t.Fatal(err)
	}
	shell := filepath.Join(root, "shell")
	if err := os.WriteFile(shell, []byte("#!/bin/sh\nprintf 'PATH=%s\\000FIXTURE_SHELL_VALUE=present\\000' \"$FIXTURE_PROVIDER_PATH\" > \"$GODDARD_SHELL_ENV_CAPTURE_FILE\"\n"), 0700); err != nil {
		t.Fatal(err)
	}
	selection := shell
	if automatic {
		selection = "auto"
	}
	args := []string{"-test.run=^TestFixtureHelperProcess$", "--", "--fixture-dir", root, "--migration-dir", migrations, "--partial-provider-probe", "--provider-shell", selection}
	cmd := exec.Command(os.Args[0], args...)
	cmd.Env = append(os.Environ(), "GODDARD_FIXTURE_TEST_CHILD=1", "GODDARD_DAEMON_TOKEN=fixture-secret", "FIXTURE_PROVIDER_PATH="+binDir, "SHELL="+shell, "HOME="+root, "ZDOTDIR="+root)
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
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
			t.Fatal("fixture did not start")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("fixture readiness timed out")
	}
	ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	_ = ws.SetReadDeadline(time.Now().Add(10 * time.Second))
	if err := ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
		t.Fatal(err)
	}
	var frame map[string]any
	if err := ws.ReadJSON(&frame); err != nil || frame["type"] != "hello" {
		t.Fatal("fixture handshake failed")
	}
	requestID := "00000000-0000-4000-8000-000000000099"
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "probeProvider", "provider": "codex", "binaryOverride": "codex", "discoverModels": false, "probeVersion": true}}); err != nil {
		t.Fatal(err)
	}
	for {
		if err := ws.ReadJSON(&frame); err != nil {
			t.Fatal(err)
		}
		if frame["type"] != "response" || frame["requestId"] != requestID {
			continue
		}
		outcome, _ := frame["outcome"].(map[string]any)
		payload, _ := outcome["payload"].(map[string]any)
		probe, _ := payload["probe"].(map[string]any)
		if outcome["status"] != "ok" || payload["version"] != "3.7" || probe["path"] != program {
			t.Fatal("fixture did not use the shell environment")
		}
		break
	}
}
