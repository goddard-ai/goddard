//go:build darwin || linux

package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"testing"
	"time"
)

// Exercise the shipping ACP adapter with the runtime crate's deterministic
// peer. No installed CLI, user profile, or service credentials are needed.
func TestCandidateDevinACP(t *testing.T) {
	t.Run("manual", func(t *testing.T) { testDevinACP(t, false) })
	t.Run("readonly", func(t *testing.T) { testDevinACP(t, true) })
}

func testDevinACP(t *testing.T, readonly bool) {
	host := os.Getenv("GODDARD_RUNTIME_HOST_BINARY")
	if host == "" {
		t.Skip("set GODDARD_RUNTIME_HOST_BINARY to the Rust runtime host")
	}
	root, home, repo := t.TempDir(), t.TempDir(), t.TempDir()
	binary := filepath.Join(home, "devin")
	raw, err := os.ReadFile("../../../crates/waku-runtime-devin/src/fixture.py")
	if err != nil {
		t.Fatal(err)
	}
	if readonly {
		raw = bytes.Replace(raw, []byte(`"title": "controlled tool"`), []byte(`"title": "controlled tool", "kind":"execute", "rawInput":{"command":"goddard-agent read task"}`), 1)
	}
	if err = os.WriteFile(binary, raw, 0700); err != nil {
		t.Fatal(err)
	}
	runtimeRoot := filepath.Join(root, "host")
	for key, value := range map[string]string{
		"HOME": home, "SHELL": "/bin/sh", "GODDARD_DEV_DATA_DIR": root, "GODDARD_DAEMON_TOKEN": "isolated-devin", "WAKU_RUNTIME_HOST_BIN": host,
		"WAKU_STABLE_RUNTIME_ROOT": runtimeRoot, "WAKU_RUNTIME_DEVIN_BINARY": binary, "GODDARD_AGENT_CLI_BINARY": "", "GODDARD_TEST_BOSS_AGENT_HELPER": "",
	} {
		t.Setenv(key, value)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	startOwnedRuntimeHost(t, ctx, host, runtimeRoot)
	ws, stop := connectCandidate(t, ctx)
	defer stop()
	const project = "40000000-0000-4000-8000-000000000001"
	const task = "40000000-0000-4000-8000-000000000002"
	const runtime = "40000000-0000-4000-8000-000000000003"
	sequence := 10
	var permission string
	var finished, uncertain int
	read := func() string {
		t.Helper()
		var msg struct {
			Type, RequestID string
			Outcome         struct {
				Status string
				Error  struct{ Message string }
			}
			Event struct {
				Kind    string
				Payload json.RawMessage
			}
		}
		if err := ws.ReadJSON(&msg); err != nil {
			t.Fatal(err)
		}
		if msg.Type == "response" {
			if msg.Outcome.Status != "ok" {
				t.Fatalf("request %d: %s", sequence, msg.Outcome.Error.Message)
			}
			return msg.RequestID
		}
		switch msg.Event.Kind {
		case "permission", "userInputRequested":
			if readonly && msg.Event.Kind == "permission" {
				t.Fatal("read-only request reached client")
			}
			var card struct{ RequestID string }
			if err := json.Unmarshal(msg.Event.Payload, &card); err != nil || card.RequestID == "" {
				t.Fatalf("invalid %s request: %v", msg.Event.Kind, err)
			}
			permission = card.RequestID
		case "error":
			var detail string
			if json.Unmarshal(msg.Event.Payload, &detail) == nil && detail == "runtime answer acceptance is uncertain" {
				uncertain++
			}
		case "turnFinished":
			finished++
		}
		return ""
	}
	send := func(cmd map[string]any) {
		t.Helper()
		sequence++
		id := fmt.Sprintf("40000000-0000-4000-8000-%012d", sequence)
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": task, "runtimeId": runtime, "command": cmd}); err != nil {
			t.Fatal(err)
		}
		for read() != id {
		}
	}
	send(map[string]any{"type": "saveTaskState", "liveSessionIds": []string{}, "projects": []map[string]any{{"id": project, "name": "Devin", "path": repo}}, "sessions": []map[string]any{{
		"id": task, "project_id": project, "title": "ACP", "provider": "devin", "model": "model-a", "runtime_mode": "ask", "status": "idle", "created_at": 1, "updated_at": 2,
		"messages": []map[string]any{{"id": "40000000-0000-4000-8000-000000000004", "role": "user", "content": "Fixture", "created_at": 2, "streaming": false}}, "turns": []any{}, "transcript_blocks": []any{},
	}}})
	send(map[string]any{"type": "start", "options": map[string]any{"provider": "devin", "binary": binary, "cwd": repo, "mode": "ask", "computerUseEnabled": false, "model": "model-a"}})
	for i, text := range []string{"approval", "input"} {
		permission = ""
		send(map[string]any{"type": "prompt", "prompt": text, "runtimeMode": "ask", "turnId": fmt.Sprintf("40000000-0000-4000-8000-%012d", 100+i), "messageId": fmt.Sprintf("40000000-0000-4000-8000-%012d", 200+i)})
		if i == 0 && readonly {
			for finished == 0 {
				read()
			}
			continue
		}
		for permission == "" {
			if finished > i {
				t.Fatalf("turn ended before %s", text)
			}
			read()
		}
		if i == 0 {
			send(map[string]any{"type": "respond", "requestId": permission, "optionId": "allow"})
		} else {
			send(map[string]any{"type": "respondUserInput", "requestId": permission, "answers": []any{map[string]any{"questionId": "label", "answers": []string{"fixture"}}}})
		}
		for finished <= i {
			read()
		}
	}
	if uncertain != 2 {
		t.Fatalf("got %d answer uncertainty events, want 2", uncertain)
	}
	prompts, err := os.ReadFile(filepath.Join(repo, "prompts"))
	if err != nil || string(prompts) != "2\n" {
		t.Fatalf("prompt count: %q %v", prompts, err)
	}
	var answer struct {
		Action  string
		Content map[string]string
	}
	raw, err = os.ReadFile(filepath.Join(repo, "input-answer"))
	if err != nil || json.Unmarshal(raw, &answer) != nil || answer.Action != "accept" || answer.Content["label"] != "fixture" {
		t.Fatalf("ACP answer: %s %v", raw, err)
	}
}
