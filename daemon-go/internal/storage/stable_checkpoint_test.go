package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type testAcknowledger func(context.Context, uint64, runtimeipc.EventCursor) error

func (f testAcknowledger) Acknowledge(ctx context.Context, epoch uint64, cursor runtimeipc.EventCursor) error {
	return f(ctx, epoch, cursor)
}

func TestStableCheckpointRollsBackAndFencesReplacement(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "devin", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	value, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(value, "detail_loaded")
	value["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "before", "created_at": 3, "streaming": false}}
	value["turns"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000007", "turn_count": 1, "status": "running", "started_at": 1}}
	value["transcript_blocks"] = []any{map[string]any{"after_message": 1, "turn_id": "00000000-0000-4000-8000-000000000007", "content": map[string]any{"kind": "activities", "data": []any{map[string]any{"id": "00000000-0000-4000-8000-000000000009", "kind": "reasoning", "title": "Reasoning", "detail": nil, "failed": false, "complete": false, "reasoning": map[string]any{"content": "thinking", "started_at_ms": 1000, "finished_at_ms": 0}}}}}}
	encoded, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	initial, err := PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = initial.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	skeletonValue, _ := ProjectSession(columns)
	skeletonJSON, _ := json.Marshal(skeletonValue)
	var skeleton map[string]json.RawMessage
	_ = json.Unmarshal(skeletonJSON, &skeleton)
	session, base, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	session["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"after","created_at":3,"streaming":false}]`)
	update, err := PrepareExistingSessionWrite(columns, session, base)
	if err != nil {
		t.Fatal(err)
	}
	link := StableLink{SessionID: columns.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", RuntimeInstance: "00000000-0000-4000-8000-000000000005", Generation: 1, Status: "live", UpdatedAt: 1}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	applying, err := BeginStableCheckpoint(ctx, conn, link)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_checkpoint BEFORE UPDATE ON stable_runtime_links WHEN NEW.applied_seq > OLD.applied_seq BEGIN SELECT RAISE(ABORT,'injected checkpoint failure'); END`); err != nil {
		t.Fatal(err)
	}
	if err = CommitStableCheckpoint(ctx, conn, applying, 3, update); err == nil {
		t.Fatal("checkpoint unexpectedly succeeded")
	}
	stored, err := LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || *stored != applying {
		t.Fatalf("failed checkpoint changed owner: %+v %v", stored, err)
	}
	got, _, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "before") {
		t.Fatalf("failed checkpoint changed transcript: %s %v", got["messages"], err)
	}
	if _, err = conn.ExecContext(ctx, "DROP TRIGGER reject_checkpoint"); err != nil {
		t.Fatal(err)
	}
	if err = CommitStableCheckpoint(ctx, conn, applying, 3, update); err != nil {
		t.Fatal(err)
	}
	stored, err = LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || stored.Status != "live" || stored.AppliedSeq != 3 {
		t.Fatalf("committed cursor: %+v %v", stored, err)
	}
	got, freshBase, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "after") {
		t.Fatalf("committed transcript: %s %v", got["messages"], err)
	}
	applying, err = BeginStableCheckpoint(ctx, conn, *stored)
	if err != nil {
		t.Fatal(err)
	}
	got["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"obsolete","created_at":3,"streaming":false}]`)
	obsolete, err := PrepareExistingSessionWrite(columns, got, freshBase)
	if err != nil {
		t.Fatal(err)
	}
	replacement := link
	replacement.RuntimeSessionID = "00000000-0000-4000-8000-000000000006"
	if err = SaveStableLink(ctx, conn, replacement); err != nil {
		t.Fatal(err)
	}
	if err = CommitStableCheckpoint(ctx, conn, applying, 4, obsolete); err == nil {
		t.Fatal("replaced owner wrote checkpoint")
	}
	stored, err = LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || *stored != replacement {
		t.Fatalf("replacement changed: %+v %v", stored, err)
	}
	got, _, err = LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "after") {
		t.Fatalf("obsolete owner changed transcript: %s %v", got["messages"], err)
	}
	page := runtimeipc.EventPage{HighWater: 2, RetainedFloor: 1, Events: []json.RawMessage{json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000005","sessionId":"00000000-0000-4000-8000-000000000006","generation":1,"sequence":1,"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":" more"}}}}`), json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000005","sessionId":"00000000-0000-4000-8000-000000000006","generation":1,"sequence":2,"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"actual streamed text"}}}}`)}}
	published := false
	host := testAcknowledger(func(ctx context.Context, epoch uint64, cursor runtimeipc.EventCursor) error {
		persisted, e := LoadStableLink(ctx, conn, link.SessionID)
		if e != nil || persisted == nil || persisted.AppliedSeq != 2 || persisted.Status != "live" || !published || cursor.Applied != 2 || epoch != 7 {
			t.Fatalf("ack before commit and publication: %+v %+v %v", persisted, cursor, e)
		}
		return errors.New("lost acknowledgement")
	})
	result, err := ApplyStablePage(ctx, conn, host, 7, replacement, page, func(events []json.RawMessage) (*ExistingSessionWrite, error) {
		if len(events) != 2 {
			t.Fatal("projector did not receive page")
		}
		projectedColumns, projected, _, err := ProjectStablePage(columns, got, events, 5, 5000, func() (string, error) {
			return "00000000-0000-4000-8000-000000000008", nil
		}, StableProjectionState{})
		if err != nil {
			return nil, err
		}
		return PrepareExistingSessionWrite(projectedColumns, projected, freshBase)
	}, func() { published = true })
	if err != nil || !result.Committed || result.Sequence != 2 || result.AckErr == nil || !published {
		t.Fatalf("lost acknowledgement must retain committed result: %+v %v", result, err)
	}
	got, _, err = LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "actual streamed text") {
		t.Fatalf("page transcript was not committed: %s %v", got["messages"], err)
	}
	if !strings.Contains(string(got["transcript_blocks"]), `"content":"thinking more"`) || !strings.Contains(string(got["transcript_blocks"]), `"finished_at_ms":5000`) || !strings.Contains(string(got["transcript_blocks"]), `"complete":true`) {
		t.Fatalf("reasoning did not close in stored transcript: %s", got["transcript_blocks"])
	}
	current, err := LoadStableLink(ctx, conn, link.SessionID)
	if err != nil {
		t.Fatal(err)
	}
	page.HighWater = 3
	page.Events = []json.RawMessage{json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000005","sessionId":"00000000-0000-4000-8000-000000000006","generation":1,"sequence":3,"event":{"kind":"sessionLive"}}`)}
	_, err = ApplyStablePage(ctx, conn, host, 7, *current, page, func([]json.RawMessage) (*ExistingSessionWrite, error) {
		return nil, errors.New("projection failed")
	}, func() { t.Fatal("published failed projection") })
	if err == nil {
		t.Fatal("failed projection succeeded")
	}
	current, err = LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || current.Status != "applying" || current.AppliedSeq != 2 {
		t.Fatalf("failed projection did not retain fence: %+v %v", current, err)
	}
}
