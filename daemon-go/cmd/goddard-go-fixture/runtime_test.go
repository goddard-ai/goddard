package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/gorilla/websocket"
)

func TestFixtureProcessReconnectsStableRuntime(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	hostRoot := filepath.Join(t.TempDir(), "runtime")
	if err := os.Mkdir(hostRoot, 0700); err != nil {
		t.Fatal(err)
	}
	host := exec.Command(binary, "--root", hostRoot, "--namespace", "go-process-e2e", "--enable-fake-codex", "--event-stdin")
	stdin, err := host.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := host.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = host.Start(); err != nil {
		t.Fatal(err)
	}
	type socket struct {
		path string
		info os.FileInfo
	}
	var sockets []socket
	t.Cleanup(func() {
		_ = host.Process.Kill()
		_ = host.Wait()
		for _, s := range sockets {
			if info, err := os.Lstat(s.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(s.info, info) {
				_ = os.Remove(s.path)
			}
		}
	})
	deadline := time.Now().Add(15 * time.Second)
	for {
		endpoint, err := runtimeipc.ReadEndpoint(hostRoot)
		if err == nil {
			paths := []string{endpoint.Socket}
			if endpoint.EmergencySocket != nil {
				paths = append(paths, *endpoint.EmergencySocket)
			}
			for _, path := range paths {
				if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, socket{path, info})
				}
			}
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("runtime fixture did not publish endpoint")
		}
		time.Sleep(10 * time.Millisecond)
	}
	raw, err := os.ReadFile(filepath.Join(hostRoot, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct {
		Controller string `json:"controller"`
	}
	if json.Unmarshal(raw, &identity) != nil || identity.Controller == "" {
		t.Fatal("invalid runtime fixture identity")
	}
	replies := bufio.NewReader(stdout)
	const hostSession = "00000000-0000-4000-8000-000000000042"
	inject := func(event any) {
		t.Helper()
		payload, err := json.Marshal(map[string]any{"sessionId": hostSession, "event": event})
		if err != nil {
			t.Fatal(err)
		}
		if _, err = fmt.Fprintln(stdin, string(payload)); err != nil {
			t.Fatal(err)
		}
		line, err := replies.ReadString('\n')
		if err != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("fixture event: %q %v", line, err)
		}
	}
	root, migrations := prepareFixture(t)
	connect := func() (*exec.Cmd, *websocket.Conn) {
		t.Helper()
		cmd, out := startFixture(t, root, migrations, hostRoot, "")
		var ready struct {
			Address      string `json:"address"`
			Experimental bool   `json:"experimental"`
		}
		if err := json.NewDecoder(out).Decode(&ready); err != nil || !ready.Experimental {
			t.Fatalf("fixture readiness: %+v %v", ready, err)
		}
		conn, _, err := websocket.DefaultDialer.Dial("ws://"+ready.Address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		_ = conn.SetReadDeadline(time.Now().Add(10 * time.Second))
		if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
			t.Fatal(err)
		}
		var hello map[string]any
		if err = conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
			t.Fatalf("hello: %+v %v", hello, err)
		}
		return cmd, conn
	}
	sendStart := func(conn *websocket.Conn, requestID, runtime string) {
		t.Helper()
		command := map[string]any{"type": "start", "options": map[string]any{"provider": "codex", "binary": "/fixture/provider", "cwd": root, "mode": "autoAcceptEdits", "computerUseEnabled": false}}
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": runtime, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := conn.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == requestID {
				outcome, ok := msg["outcome"].(map[string]any)
				if !ok || outcome["status"] != "ok" {
					t.Fatalf("start: %+v", msg)
				}
				return
			}
		}
	}
	waitActivation := func(conn *websocket.Conn, model string) {
		t.Helper()
		for {
			var msg map[string]any
			if err := conn.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "event" {
				event, _ := msg["event"].(map[string]any)
				if event["kind"] == "configActivated" {
					payload, _ := event["payload"].(map[string]any)
					if payload["model"] != model {
						t.Fatalf("activation: %+v", msg)
					}
					return
				}
			}
		}
	}
	first, client := connect()
	sendStart(client, "00000000-0000-4000-8000-000000000043", hostSession)
	inject(map[string]any{"kind": "configActivated", "revision": 1, "boundary": "immediate", "effective": map[string]any{"provider": "codex", "model": "before-restart", "effort": nil, "options": map[string]any{"codexThreadId": "thread-1"}}})
	waitActivation(client, "before-restart")
	_ = client.Close()
	if err := first.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	_ = first.Wait()
	second, client := connect()
	defer client.Close()
	sendStart(client, "00000000-0000-4000-8000-000000000044", "00000000-0000-4000-8000-000000000045")
	inject(map[string]any{"kind": "configActivated", "revision": 2, "boundary": "immediate", "effective": map[string]any{"provider": "codex", "model": "after-restart", "effort": nil, "options": map[string]any{"codexThreadId": "thread-1"}}})
	waitActivation(client, "after-restart")
	request := func(id string, command map[string]any) map[string]any {
		t.Helper()
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": "00000000-0000-4000-8000-000000000045", "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := client.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == id {
				outcome := msg["outcome"].(map[string]any)
				if outcome["status"] != "ok" {
					t.Fatalf("runtime save request: %+v", outcome)
				}
				return outcome["payload"].(map[string]any)
			}
		}
	}
	snapshot := request("00000000-0000-4000-8000-000000000046", map[string]any{"type": "hydrateSession", "sessionId": fixtureSession})["session"].(map[string]any)
	snapshot["title"] = "runtime save"
	snapshot["updated_at"] = uint64(time.Now().Unix()) + 1
	snapshot["messages"] = []any{}
	saved := request("00000000-0000-4000-8000-000000000047", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{snapshot}})["sessions"].([]any)
	if len(saved) != 1 || len(saved[0].(map[string]any)["messages"].([]any)) == 0 {
		t.Fatal("stable save lost daemon-owned transcript")
	}
	inject(map[string]any{"kind": "configActivated", "revision": 3, "boundary": "immediate", "effective": map[string]any{"provider": "codex", "model": "after-save", "effort": nil, "options": map[string]any{"codexThreadId": "thread-1"}}})
	waitActivation(client, "after-save")
	if err := host.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	exited := make(chan error, 1)
	go func() { exited <- second.Wait() }()
	select {
	case err := <-exited:
		if err == nil {
			t.Fatal("fixture stayed successful after losing runtime supervision")
		}
	case <-time.After(10 * time.Second):
		t.Fatal("fixture did not stop after losing runtime supervision")
	}
}
