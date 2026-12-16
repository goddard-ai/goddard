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

func TestLiveStableReplayPublishesAfterCommitAndFencesEdits(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Provider: "devin", Status: "working", Title: "task", CreatedAt: 1, UpdatedAt: 1}
	value, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(value, "detail_loaded")
	value["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "prompt", "created_at": 1, "streaming": false}}
	value["turns"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000004", "turn_count": 1, "status": "running", "started_at": 1}}
	encoded, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	_ = json.Unmarshal(encoded, &fields)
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
	projection, _ := ProjectSession(columns)
	encoded, _ = json.Marshal(projection)
	var skeleton map[string]json.RawMessage
	_ = json.Unmarshal(encoded, &skeleton)
	live := NewLiveSessions(db)
	if err = live.Put(skeleton); err != nil {
		t.Fatal(err)
	}
	snapshot, stagedColumns, err := live.BeginSessionUpdate(ctx, columns.ID)
	if err != nil {
		t.Fatal(err)
	}
	edited := cloneSession(snapshot)
	edited["title"] = json.RawMessage(`"staged title"`)
	stagedColumns.Title = "staged title"
	if err = live.StageSessionUpdate(snapshot, edited, stagedColumns); err != nil {
		t.Fatal(err)
	}
	link := StableLink{SessionID: columns.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000005", RuntimeInstance: "00000000-0000-4000-8000-000000000006", Generation: 1, Status: "live", UpdatedAt: 1}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	page := runtimeipc.EventPage{HighWater: 1, RetainedFloor: 1, Events: []json.RawMessage{json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000006","sessionId":"00000000-0000-4000-8000-000000000005","generation":1,"sequence":1,"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thought"}}}}`)}}
	ackCount := 0
	host := testAcknowledger(func(ctx context.Context, epoch uint64, cursor runtimeipc.EventCursor) error {
		ackCount++
		visible, e := live.Get(columns.ID)
		if e != nil || !strings.Contains(string(visible["transcript_blocks"]), "thought") || string(visible["title"]) != `"staged title"` {
			t.Fatalf("not published before ack: %s %v", visible["transcript_blocks"], e)
		}
		if e = live.StageSessionUpdate(visible, visible, columns); !errors.Is(e, ErrSessionWriteConflict) {
			t.Fatalf("edit was not fenced: %v", e)
		}
		return nil
	})
	newID := func() (string, error) { return "00000000-0000-4000-8000-000000000007", nil }
	result, state, err := live.ApplyStableLivePage(ctx, host, 1, link, page, 2, 2000, newID, StableProjectionState{})
	if err != nil || !result.Committed || result.AckErr != nil || ackCount != 1 || state.PendingReasoningNewlines != 0 {
		t.Fatalf("apply %+v state %+v ack %d: %v", result, state, ackCount, err)
	}
	visible, err := live.Get(columns.ID)
	if err != nil {
		t.Fatal(err)
	}
	_, updatedColumns, err := live.BeginSessionUpdate(ctx, columns.ID)
	if err != nil {
		t.Fatal(err)
	}
	if err = live.StageSessionUpdate(visible, visible, updatedColumns); err != nil {
		t.Fatal(err)
	}
	if err = live.FlushSession(ctx, columns.ID); err != nil {
		t.Fatalf("checkpoint left a stale live baseline: %v", err)
	}
	current, err := LoadStableLink(ctx, conn, columns.ID)
	if err != nil {
		t.Fatal(err)
	}
	page.HighWater = 2
	page.Events = []json.RawMessage{json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000006","sessionId":"00000000-0000-4000-8000-000000000005","generation":1,"sequence":2,"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":" changed"}}}}`)}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_stable BEFORE UPDATE ON stable_runtime_links WHEN NEW.applied_seq > OLD.applied_seq BEGIN SELECT RAISE(ABORT,'injected failure'); END`); err != nil {
		t.Fatal(err)
	}
	result, _, err = live.ApplyStableLivePage(ctx, host, 1, *current, page, 3, 3000, newID, state)
	if err == nil || result.Committed || ackCount != 1 {
		t.Fatalf("failed checkpoint result %+v ack %d err %v", result, ackCount, err)
	}
	visible, err = live.Get(columns.ID)
	if err != nil || strings.Contains(string(visible["transcript_blocks"]), " changed") {
		t.Fatalf("failed page was published: %s %v", visible["transcript_blocks"], err)
	}
	current, err = LoadStableLink(ctx, conn, columns.ID)
	if err != nil || current.Status != "applying" || current.AppliedSeq != 1 {
		t.Fatalf("failed checkpoint fence %+v %v", current, err)
	}
}
