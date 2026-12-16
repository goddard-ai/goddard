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

type replayHost struct {
	inventory json.RawMessage
	page      runtimeipc.EventPage
	ack       testAcknowledger
	cursor    runtimeipc.EventCursor
}

func (h *replayHost) Reconcile(context.Context, uint64) (json.RawMessage, error) {
	if h.inventory != nil {
		return h.inventory, nil
	}
	return json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000006","epoch":1,"sessions":[{"session":{"sessionId":"00000000-0000-4000-8000-000000000005","generation":1},"adapter":"devin","launch":{"cwd":"/fixture"},"status":{"state":"live"},"highWater":1,"acknowledged":0,"pendingRequests":[],"heldCommands":0,"openTurns":[],"pendingIngress":[],"claims":[]}]}`), nil
}
func (h *replayHost) Events(_ context.Context, _ uint64, cursor runtimeipc.EventCursor, _ uint64) (runtimeipc.EventPage, error) {
	h.cursor = cursor
	return h.page, nil
}
func (h *replayHost) Acknowledge(ctx context.Context, epoch uint64, cursor runtimeipc.EventCursor) error {
	return h.ack(ctx, epoch, cursor)
}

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
	notified := false
	host := testAcknowledger(func(ctx context.Context, epoch uint64, cursor runtimeipc.EventCursor) error {
		ackCount++
		if !notified {
			t.Fatal("host acknowledged before client notification")
		}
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
	reader := &replayHost{page: page, ack: host}
	attachment, err := live.ReattachStableRuntime(ctx, reader, 1, link)
	if err != nil {
		t.Fatal(err)
	}
	result, err := attachment.poll(ctx, 0, 2, 2000, newID, func(events []StableDriverEvent) {
		if len(events) != 1 || events[0].Kind != "reasoningDelta" {
			t.Fatalf("unexpected notification: %+v", events)
		}
		visible, e := live.Get(columns.ID)
		if e != nil || !strings.Contains(string(visible["transcript_blocks"]), "thought") {
			t.Fatalf("not notified after commit: %v", e)
		}
		notified = true
	}, nil, nil)
	if err != nil || !result.Committed || result.AckErr != nil || ackCount != 1 || reader.cursor.Applied != 0 || len(result.Events) != 1 || result.Events[0].Kind != "reasoningDelta" || string(result.Events[0].Payload) != `"thought"` || result.Events[0].Replayable {
		t.Fatalf("apply %+v cursor %+v ack %d: %v", result, reader.cursor, ackCount, err)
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
	repeatedAck := false
	reader.ack = func(_ context.Context, _ uint64, cursor runtimeipc.EventCursor) error {
		if cursor.Applied != 1 {
			t.Fatalf("wrong recovered cursor: %+v", cursor)
		}
		repeatedAck = true
		return nil
	}
	reader.page = runtimeipc.EventPage{HighWater: 1, RetainedFloor: 1, Events: []json.RawMessage{}}
	reattached, err := live.ReattachStableRuntime(ctx, reader, 1, *current)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = reattached.Poll(ctx, 0, 3, 3000, newID); err != nil || !repeatedAck {
		t.Fatalf("recovered acknowledgement: %v", err)
	}
	reader.ack = host
	page.HighWater = 2
	page.Events = []json.RawMessage{json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000006","sessionId":"00000000-0000-4000-8000-000000000005","generation":1,"sequence":2,"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":" changed"}}}}`)}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_stable BEFORE UPDATE ON stable_runtime_links WHEN NEW.applied_seq > OLD.applied_seq BEGIN SELECT RAISE(ABORT,'injected failure'); END`); err != nil {
		t.Fatal(err)
	}
	reader.page = page
	result, err = attachment.Poll(ctx, 0, 3, 3000, newID)
	if err == nil || result.Committed || len(result.Events) != 0 || ackCount != 1 {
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
	if _, err = attachment.Poll(ctx, 0, 3, 3000, newID); err == nil {
		t.Fatal("failed attachment resumed without reconciliation")
	}
}
