package providers

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

// This compares the lookup primitive with the Rust daemon's actual RPC, not
// with a second implementation of the lookup algorithm.
func TestResolveOverrideAgainstRustDaemon(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to the Rust daemon")
	}
	root := t.TempDir()
	binDir := filepath.Join(root, "bin")
	if err := os.MkdirAll(binDir, 0700); err != nil {
		t.Fatal(err)
	}
	provider := filepath.Join(binDir, "lookup-fixture")
	if err := os.WriteFile(provider, []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "ZDOTDIR=" + root, "SHELL=/bin/sh", "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-secret", "PATH=" + binDir}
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
		_ = json.NewDecoder(stdout).Decode(&value)
		ready <- value.Address
	}()
	var address string
	select {
	case address = <-ready:
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon readiness timed out")
	}
	if address == "" {
		t.Fatal("Rust daemon did not start")
	}
	ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	_ = ws.SetReadDeadline(time.Now().Add(30 * time.Second))
	const session = "00000000-0000-4000-8000-000000000001"
	if err := ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": session}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err := ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello: %v %v", hello, err)
	}
	env := SearchEnvironment{InheritedPath: &binDir, Home: root}
	for i, spec := range []string{"lookup-fixture", " lookup-fixture ", provider, "~/bin/lookup-fixture", "~/" + provider, filepath.Join(root, "missing"), binDir, ""} {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", i+10)
		command := map[string]any{"type": "probeProvider", "provider": "claude", "binaryOverride": spec, "discoverModels": false, "probeVersion": false}
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": session, "runtimeId": session, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := ws.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] != "response" || response["requestId"] != id {
				continue
			}
			outcome := response["outcome"].(map[string]any)
			if outcome["status"] != "ok" {
				t.Fatalf("probe %q: %v", spec, outcome)
			}
			probe := outcome["payload"].(map[string]any)["probe"].(map[string]any)
			got, ok := env.ResolveOverride(spec)
			if probe["installed"] != ok || (ok && probe["path"] != got) || (!ok && probe["path"] != nil) {
				t.Errorf("override %q: Go (%q, %v), Rust %v", spec, got, ok, probe)
			}
			break
		}
	}
}
