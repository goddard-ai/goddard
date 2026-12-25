//go:build unix

package main

import (
	"context"
	"encoding/json"
	"io"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestCandidatePublishesReadinessAndAcceptsHello(t *testing.T) {
	t.Setenv("GODDARD_DEV_DATA_DIR", t.TempDir())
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
		"projects": []map[string]any{{"id": project, "name": "Candidate", "path": t.TempDir()}},
		"sessions": []map[string]any{{
			"id": task, "project_id": project, "title": "Candidate task",
			"provider": "codex", "runtime_mode": "ask", "status": "idle",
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
	cancel()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}
