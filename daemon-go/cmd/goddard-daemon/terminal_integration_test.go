//go:build darwin || linux

package main

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestCandidateTerminalOwnershipAndResize(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	t.Setenv("GODDARD_DEV_DATA_DIR", t.TempDir())
	t.Setenv("GODDARD_DAEMON_TOKEN", "terminal-fixture-token")
	t.Setenv("WAKU_RUNTIME_HOST_BIN", "")
	t.Setenv("WAKU_STABLE_RUNTIME_ROOT", "")
	t.Setenv("SHELL", "/bin/sh")
	ctx, cancel := context.WithTimeout(t.Context(), 12*time.Second)
	reader, writer := io.Pipe()
	done := make(chan error, 1)
	go func() {
		err := run(ctx, nil, writer, io.Discard)
		_ = writer.CloseWithError(err)
		done <- err
	}()
	defer func() {
		cancel()
		_ = reader.Close()
		select {
		case err := <-done:
			if err != nil {
				t.Errorf("daemon shutdown: %v", err)
			}
		case <-time.After(3 * time.Second):
			t.Error("terminal prevented daemon shutdown")
		}
	}()
	var ready transport.DaemonReady
	if err := json.NewDecoder(reader).Decode(&ready); err != nil {
		t.Fatal(err)
	}

	dial := func(client string) *websocket.Conn {
		t.Helper()
		ws, _, err := websocket.DefaultDialer.DialContext(ctx, "ws://"+ready.Address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = ws.Close() })
		deadline, _ := ctx.Deadline()
		_ = ws.SetReadDeadline(deadline)
		if err := ws.WriteJSON(map[string]any{"type": "hello", "token": "terminal-fixture-token", "clientId": client, "protocolVersion": ready.ProtocolVersion}); err != nil {
			t.Fatal(err)
		}
		var hello struct{ Type string }
		if err := ws.ReadJSON(&hello); err != nil || hello.Type != "hello" {
			t.Fatalf("hello = %q, err = %v", hello.Type, err)
		}
		return ws
	}
	a := dial("60000000-0000-4000-8000-000000000001")
	b := dial("60000000-0000-4000-8000-000000000002")
	const terminal = "60000000-0000-4000-8000-000000000003"
	session := terminal
	const runtime = "60000000-0000-4000-8000-000000000004"
	const stale = "60000000-0000-4000-8000-000000000005"

	type message struct {
		RequestID string
		Event     struct {
			Kind    string
			Payload json.RawMessage
		}
		Outcome struct {
			Status string
			Error  json.RawMessage
		}
	}
	type captured struct {
		output strings.Builder
		exited bool
	}
	read := func(ws *websocket.Conn, observed *captured) message {
		t.Helper()
		var msg message
		if err := ws.ReadJSON(&msg); err != nil {
			t.Fatal(err)
		}
		switch msg.Event.Kind {
		case "terminalExited":
			observed.exited = true
		case "terminalOutput":
			var payload struct{ Data string }
			if err := json.Unmarshal(msg.Event.Payload, &payload); err != nil {
				t.Fatal(err)
			}
			raw, err := base64.StdEncoding.DecodeString(payload.Data)
			if err != nil {
				t.Fatal(err)
			}
			observed.output.Write(raw)
		}
		return msg
	}
	var sequence int
	request := func(ws *websocket.Conn, observed *captured, rt, expected string, command map[string]any) {
		t.Helper()
		sequence++
		id := fmt.Sprintf("60000000-0000-4000-8000-%012d", sequence+100)
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": session, "runtimeId": rt, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			msg := read(ws, observed)
			if msg.RequestID == id {
				if msg.Outcome.Status != expected {
					t.Fatalf("%v returned %q: %s", command["type"], msg.Outcome.Status, msg.Outcome.Error)
				}
				return
			}
		}
	}
	input := func(text string) map[string]any {
		return map[string]any{"type": "writeTerminal", "data": base64.StdEncoding.EncodeToString([]byte(text))}
	}
	aEvents, bEvents := &captured{}, &captured{}
	cwd := t.TempDir()
	request(a, aEvents, runtime, "ok", map[string]any{"type": "openTerminal", "cwd": cwd, "cols": 80, "rows": 24})
	request(a, aEvents, runtime, "ok", input("printf 'first-%s\\n' owner\n"))
	for !strings.Contains(aEvents.output.String(), "first-owner") {
		read(a, aEvents)
	}
	request(b, bEvents, stale, "error", map[string]any{"type": "resizeTerminal", "cols": 91, "rows": 31})
	if bEvents.output.Len() != 0 {
		t.Fatal("unclaimed connection received terminal output")
	}

	_ = a.Close()
	request(b, bEvents, runtime, "ok", map[string]any{"type": "resizeTerminal", "cols": 91, "rows": 31})
	request(b, bEvents, runtime, "ok", input("stty size\nexit\n"))
	for !bEvents.exited {
		read(b, bEvents)
	}
	if out := bEvents.output.String(); !strings.Contains(out, "first-owner") || !strings.Contains(out, "31 91") {
		t.Fatalf("terminal tail or resize missing: %q", out)
	}
	request(b, bEvents, runtime, "ok", map[string]any{
		"type": "openCommandTerminal", "cwd": cwd, "cols": 80, "rows": 24,
		"command": map[string]any{"id": "60000000-0000-4000-8000-000000000008", "shell": "/bin/sh", "script": "printf 'cmd-%s\\n' success", "close_on_success": true},
	})
	bEvents.exited = false
	for !bEvents.exited {
		read(b, bEvents)
	}
	if !strings.Contains(bEvents.output.String(), "cmd-success") || !strings.Contains(bEvents.output.String(), "goddard-command-exit:0") {
		t.Fatalf("custom command output or status missing: %q", bEvents.output.String())
	}
	bEvents.output.Reset()
	bEvents.exited = false
	request(b, bEvents, runtime, "ok", map[string]any{
		"type": "openCommandTerminal", "cwd": cwd, "cols": 80, "rows": 24,
		"command": map[string]any{
			"id": "60000000-0000-4000-8000-000000000010", "shell": "/bin/sh",
			"script": "false", "close_on_success": true,
		},
	})
	for !strings.Contains(bEvents.output.String(), "goddard-command-exit:1") {
		read(b, bEvents)
		if bEvents.exited {
			t.Fatal("a failed custom command closed its terminal")
		}
	}
	request(b, bEvents, runtime, "ok", input("printf 'still-%s\\n' open\n"))
	for !strings.Contains(bEvents.output.String(), "still-open") {
		read(b, bEvents)
	}
	request(b, bEvents, runtime, "ok", map[string]any{"type": "closeTerminal"})
	open := map[string]any{"type": "openTerminal", "cwd": cwd, "cols": 80, "rows": 24}
	request(b, bEvents, runtime, "ok", open)
	request(b, bEvents, runtime, "ok", map[string]any{"type": "closeTerminal"})
	request(b, bEvents, runtime, "error", input("exit\n"))

	const task = "60000000-0000-4000-8000-000000000006"
	const project = "60000000-0000-4000-8000-000000000007"
	session = task
	request(b, bEvents, runtime, "ok", map[string]any{
		"type": "saveTaskState", "liveSessionIds": []string{},
		"projects": []map[string]any{{"id": project, "name": "Fixture project", "path": cwd}},
		"sessions": []map[string]any{{
			"id": task, "project_id": project, "title": "Terminal owner", "provider": "codex",
			"model": "fixture", "runtime_mode": "ask", "status": "idle", "created_at": 1, "updated_at": 2,
			"messages": []map[string]any{{
				"id": "60000000-0000-4000-8000-000000000009", "role": "user",
				"content": "Terminal test task", "created_at": 2, "streaming": false,
			}}, "turns": []any{}, "transcript_blocks": []any{},
		}},
	})
	session = terminal
	open["owner"] = task
	request(b, bEvents, runtime, "ok", open)
	session = task
	request(b, bEvents, runtime, "ok", map[string]any{"type": "removeSession"})
	session = terminal
	request(b, bEvents, runtime, "error", input("exit\n"))
	delete(open, "owner")
	request(b, bEvents, runtime, "ok", open)
}
