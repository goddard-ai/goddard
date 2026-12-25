//go:build unix

package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestCandidatePublishesReadinessAndAcceptsHello(t *testing.T) {
	testCandidate(t, "")
}

func TestCandidateRunsProviderTurn(t *testing.T) {
	host := os.Getenv("GODDARD_RUNTIME_HOST_BINARY")
	if host == "" {
		t.Skip("set GODDARD_RUNTIME_HOST_BINARY to the Rust runtime host")
	}
	testCandidate(t, host)
}

func testCandidate(t *testing.T, host string) {
	t.Helper()
	root, projectDir := t.TempDir(), t.TempDir()
	t.Setenv("GODDARD_DEV_DATA_DIR", root)
	t.Setenv("WAKU_RUNTIME_HOST_BIN", host)
	t.Setenv("WAKU_STABLE_RUNTIME_ROOT", "")
	var provider string
	if host != "" {
		runtimeRoot := filepath.Join(root, "runtime", "goddard")
		t.Cleanup(func() {
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			defer cancel()
			if out, err := exec.CommandContext(ctx, host, "drain", "--root", runtimeRoot, "--namespace", "goddard", "--policy", "forced").CombinedOutput(); err != nil {
				t.Errorf("drain host: %v %s", err, out)
			}
		})
		script, err := os.ReadFile("../../../crates/waku-runtime-codex/tests/app_server_fixture.py")
		if err != nil {
			t.Fatal(err)
		}
		provider = filepath.Join(root, "codex-fixture")
		if err := os.WriteFile(provider, script, 0700); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("GODDARD_DAEMON_TOKEN", "isolated-test")
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	reader, writer := io.Pipe()
	defer reader.Close()
	done := make(chan error, 1)
	go func() {
		err := run(ctx, nil, writer, io.Discard)
		_ = writer.CloseWithError(err)
		done <- err
	}()
	var ready transport.DaemonReady
	if err := json.NewDecoder(reader).Decode(&ready); err != nil {
		t.Fatal(err)
	}
	ws, _, err := websocket.DefaultDialer.DialContext(ctx, "ws://"+ready.Address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	deadline, _ := ctx.Deadline()
	_ = ws.SetReadDeadline(deadline)
	if err := ws.WriteJSON(map[string]any{"type": "hello", "token": "isolated-test", "clientId": "20000000-0000-4000-8000-000000000012", "protocolVersion": ready.ProtocolVersion}); err != nil {
		t.Fatal(err)
	}
	var hello struct{ Type string }
	if err := ws.ReadJSON(&hello); err != nil || hello.Type != "hello" {
		t.Fatalf("hello = %q, err = %v", hello.Type, err)
	}
	const project = "20000000-0000-4000-8000-000000000013"
	const task = "20000000-0000-4000-8000-000000000014"
	const request = "20000000-0000-4000-8000-000000000015"
	save := map[string]any{
		"type": "saveTaskState", "liveSessionIds": []string{},
		"projects": []map[string]any{{"id": project, "name": "Candidate", "path": projectDir}},
		"sessions": []map[string]any{{
			"id": task, "project_id": project, "title": "Candidate task",
			"provider": "codex", "model": "fixture", "runtime_mode": "ask", "status": "idle",
			"created_at": 1, "updated_at": 2, "messages": []map[string]any{{
				"id": "20000000-0000-4000-8000-000000000016", "role": "user",
				"content": "first prompt", "created_at": 2, "streaming": false,
			}}, "turns": []any{}, "transcript_blocks": []any{},
		}},
	}
	if err := ws.WriteJSON(map[string]any{
		"type": "request", "requestId": request, "sessionId": task,
		"runtimeId": "00000000-0000-0000-0000-000000000000", "command": save,
	}); err != nil {
		t.Fatal(err)
	}
	for {
		var reply struct {
			Type, RequestID string
			Outcome         struct {
				Status  string
				Error   struct{ Message string }
				Payload struct {
					Type     string
					Sessions []struct{ ID string }
				}
			}
		}
		if err := ws.ReadJSON(&reply); err != nil {
			t.Fatal(err)
		}
		if reply.Type != "response" || reply.RequestID != request {
			continue
		}
		if out := reply.Outcome; out.Status != "ok" || out.Payload.Type != "taskStateSaved" || len(out.Payload.Sessions) != 1 || out.Payload.Sessions[0].ID != task {
			t.Fatalf("save task: %+v", out)
		}
		break
	}
	if host != "" {
		const runtime = "20000000-0000-4000-8000-000000000017"
		send := func(id string, command map[string]any) {
			t.Helper()
			if err := ws.WriteJSON(map[string]any{
				"type": "request", "requestId": id, "sessionId": task, "runtimeId": runtime, "command": command,
			}); err != nil {
				t.Fatal(err)
			}
			for {
				var reply struct {
					Type, RequestID string
					Outcome         struct {
						Status string
						Error  struct{ Message string }
					}
				}
				if err := ws.ReadJSON(&reply); err != nil {
					t.Fatal(err)
				}
				if reply.Type == "response" && reply.RequestID == id {
					if reply.Outcome.Status != "ok" {
						t.Fatalf("%s: %+v", command["type"], reply.Outcome)
					}
					return
				}
			}
		}
		send("20000000-0000-4000-8000-000000000018", map[string]any{
			"type": "start", "options": map[string]any{
				"provider": "codex", "binary": provider, "cwd": projectDir, "mode": "ask", "computerUseEnabled": false, "model": "fixture",
			},
		})
		send("20000000-0000-4000-8000-000000000019", map[string]any{
			"type": "prompt", "prompt": "abandon", "runtimeMode": "ask",
			"turnId": "20000000-0000-4000-8000-000000000020", "messageId": "20000000-0000-4000-8000-000000000021",
		})
		db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=500")
		if err != nil {
			t.Fatal(err)
		}
		defer db.Close()
		ticker := time.NewTicker(20 * time.Millisecond)
		defer ticker.Stop()
		for {
			var found bool
			err := db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM messages WHERE session_id=? AND role='assistant' AND content='abandoned')`, task).Scan(&found)
			if err != nil {
				t.Fatal(err)
			}
			if found {
				break
			}
			select {
			case <-ctx.Done():
				t.Fatal("provider output was not persisted")
			case <-ticker.C:
			}
		}
	}
	cancel()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}
