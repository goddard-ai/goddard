package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestResourceLifecycleCommitsWithCheckpointAndSurvivesLostAck(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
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
	value["turns"] = []any{}
	raw, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	if err = json.Unmarshal(raw, &fields); err != nil {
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
	link := StableLink{SessionID: columns.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", RuntimeInstance: "00000000-0000-4000-8000-000000000005", Generation: 1, Status: "live", UpdatedAt: 1}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	foreign := link
	foreign.RuntimeSessionID = "00000000-0000-4000-8000-000000000099"
	if err = WatchStableResourceLifecycle(ctx, conn, foreign); err == nil {
		t.Fatal("watch accepted a different runtime owner")
	}
	if err = WatchStableResourceLifecycle(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	turn := "00000000-0000-4000-8000-000000000006"
	const cancelID = "00000000-0000-4000-8000-000000000007"
	if err = insertUntrackedStableCancel(ctx, conn, link, turn, cancelID); err != nil {
		t.Fatal(err)
	}
	event := func(seq, body string) json.RawMessage {
		return json.RawMessage(`{"runtimeInstance":"` + link.RuntimeInstance + `","sessionId":"` + link.RuntimeSessionID + `","generation":1,"sequence":` + seq + `,"event":` + body + `}`)
	}
	page := runtimeipc.EventPage{HighWater: 3, RetainedFloor: 1, Events: []json.RawMessage{event("1", `{"kind":"turnStarted","turnId":"`+turn+`"}`), event("2", `{"kind":"turnCancelled","turnId":"`+turn+`"}`), event("3", `{"kind":"terminated"}`)}}
	project := func([]json.RawMessage) (*ExistingSessionWrite, error) {
		return PrepareExistingSessionWrite(columns, session, base)
	}
	applying, err := BeginStableCheckpoint(ctx, conn, link)
	if err != nil {
		t.Fatal(err)
	}
	write, err := project(nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = CommitStableCheckpoint(ctx, conn, applying, 1, write); err == nil {
		t.Fatal("watched checkpoint accepted no source events")
	}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	ackCount := 0
	host := testAcknowledger(func(context.Context, uint64, runtimeipc.EventCursor) error {
		ackCount++
		return errors.New("lost acknowledgement")
	})
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_resource_event BEFORE INSERT ON go_stable_resource_events WHEN NEW.sequence=2 BEGIN SELECT RAISE(ABORT,'injected failure'); END`); err != nil {
		t.Fatal(err)
	}
	result, err := ApplyStablePage(ctx, conn, host, 7, link, page, project, func() { t.Fatal("failed checkpoint published") })
	if err == nil || result.Committed || ackCount != 0 {
		t.Fatal("failed lifecycle write committed or acknowledged")
	}
	events, err := LoadStableResourceLifecycle(ctx, conn, link)
	if err != nil || len(events) != 0 {
		t.Fatalf("partial lifecycle persisted: %+v %v", events, err)
	}
	stored, err := LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || stored.Status != "applying" || stored.AppliedSeq != 0 {
		t.Fatal("checkpoint failure did not leave applying fence")
	}
	if _, err = conn.ExecContext(ctx, "DROP TRIGGER reject_resource_event"); err != nil {
		t.Fatal(err)
	}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_untracked_terminal BEFORE INSERT ON go_stable_deferred_cancel_terminals BEGIN SELECT RAISE(ABORT,'injected terminal failure'); END`); err != nil {
		t.Fatal(err)
	}
	result, err = ApplyStablePage(ctx, conn, host, 7, link, page, project, func() { t.Fatal("failed terminal checkpoint published") })
	if err == nil || result.Committed || ackCount != 0 {
		t.Fatalf("failed terminal evidence committed or acknowledged: %+v %v", result, err)
	}
	var terminalCount int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_deferred_cancel_terminals`).Scan(&terminalCount); err != nil || terminalCount != 0 {
		t.Fatalf("failed checkpoint left terminal evidence: %d %v", terminalCount, err)
	}
	events, err = LoadStableResourceLifecycle(ctx, conn, link)
	if err != nil || len(events) != 0 {
		t.Fatalf("failed terminal checkpoint left resource events: %+v %v", events, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_untracked_terminal`); err != nil {
		t.Fatal(err)
	}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_deferred_cancel_terminals VALUES(?,?,?,?,?,?,?,?)`, cancelID, link.SessionID, link.RuntimeInstance, foreign.RuntimeSessionID, link.Generation, turn, 2, "turnCancelled"); err != nil {
		t.Fatal(err)
	}
	result, err = ApplyStablePage(ctx, conn, host, 7, link, page, project, func() { t.Fatal("foreign terminal evidence published") })
	if err == nil || result.Committed || ackCount != 0 {
		t.Fatalf("foreign terminal evidence was acknowledged: %+v %v", result, err)
	}
	if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_deferred_cancel_terminals WHERE cancel_command_id=?`, cancelID); err != nil {
		t.Fatal(err)
	}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	published := false
	result, err = ApplyStablePage(ctx, conn, host, 7, link, page, project, func() { published = true })
	if err != nil || !result.Committed || result.AckErr == nil || !published || ackCount != 1 {
		t.Fatalf("lost acknowledgement: %+v %v", result, err)
	}
	// A new connection represents recovery after the original consumer exits.
	recovered, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer recovered.Close()
	var terminalSequence uint64
	if err = recovered.QueryRowContext(ctx, `SELECT sequence FROM go_stable_deferred_cancel_terminals WHERE cancel_command_id=?`, cancelID).Scan(&terminalSequence); err != nil || terminalSequence != 2 {
		t.Fatalf("lost terminal checkpoint evidence: %d %v", terminalSequence, err)
	}
	events, err = LoadStableResourceLifecycle(ctx, recovered, link)
	if err != nil || len(events) != 3 || events[0].Kind != "turnStarted" || events[1].Kind != "turnCancelled" || events[1].TurnID != turn || events[2].Kind != "terminated" {
		t.Fatalf("lost lifecycle evidence: %+v %v", events, err)
	}
	if _, err = BeginStableResourceLifecycle(ctx, recovered, link, events[1]); err == nil {
		t.Fatal("out-of-order lifecycle processing succeeded")
	}
	for _, event := range events {
		pending, err := BeginStableResourceLifecycle(ctx, recovered, link, event)
		if err != nil {
			t.Fatal(err)
		}
		if event.Kind == "turnCancelled" {
			if pending.Phase != "closing" || pending.CleanupScope != turn {
				t.Fatalf("missing cleanup fence: %+v", pending)
			}
			if err = CompleteStableResourceLifecycle(ctx, recovered, link, event, false); err == nil {
				t.Fatal("unconfirmed cleanup was acknowledged")
			}
			restarted, err := BeginStableResourceLifecycle(ctx, recovered, link, event)
			if err != nil || restarted != pending {
				t.Fatalf("pending transition changed on recovery: %+v %v", restarted, err)
			}
		}
		if err = CompleteStableResourceLifecycle(ctx, recovered, link, event, true); err != nil {
			t.Fatal(err)
		}
	}
	remaining, err := LoadStableResourceLifecycle(ctx, recovered, link)
	if err != nil || len(remaining) != 0 {
		t.Fatalf("acknowledged events remain: %+v %v", remaining, err)
	}
}
