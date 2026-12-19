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

type lateSwitchHost struct {
	stopped, failAck bool
	acknowledged     uint64
}

func (h *lateSwitchHost) Execute(_ context.Context, id string, _ *runtimeipc.SessionRef, _ json.RawMessage) (runtimeipc.CommandReceipt, error) {
	h.stopped = true
	return runtimeipc.CommandReceipt{CommandID: id, Disposition: json.RawMessage(`{"state":"terminal","outcome":{"kind":"completed"}}`)}, nil
}
func (h *lateSwitchHost) Reconcile(ctx context.Context, epoch uint64) (json.RawMessage, error) {
	return (&replayHost{}).Reconcile(ctx, epoch)
}
func (h *lateSwitchHost) Acknowledge(_ context.Context, _ uint64, cursor runtimeipc.EventCursor) error {
	if h.failAck {
		return errors.New("ack failed")
	}
	h.acknowledged = cursor.Applied
	return nil
}
func (h *lateSwitchHost) Events(_ context.Context, _ uint64, cursor runtimeipc.EventCursor, _ uint64) (runtimeipc.EventPage, error) {
	page := runtimeipc.EventPage{Events: []json.RawMessage{}, RetainedFloor: 1}
	if !h.stopped {
		return page, nil
	}
	page.HighWater = 2
	for i, event := range []any{map[string]any{"kind": "turnDelta", "delta": map[string]any{"sessionUpdate": "agent_message_chunk", "content": map[string]any{"type": "text", "text": "late output"}}}, map[string]any{"kind": "terminated", "reason": map[string]any{"kind": "requested"}}} {
		seq := uint64(i + 1)
		if seq <= cursor.Applied {
			continue
		}
		raw, _ := json.Marshal(map[string]any{"runtimeInstance": "00000000-0000-4000-8000-000000000006", "sessionId": cursor.SessionID, "generation": cursor.Generation, "sequence": seq, "event": event})
		page.Events = append(page.Events, raw)
	}
	return page, nil
}

func TestStoppedSwitchReplaysLateOutputBeforeRetirement(t *testing.T) {
	for _, failAck := range []bool{false, true} {
		t.Run(map[bool]string{false: "complete", true: "lost acknowledgement"}[failAck], func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Provider: "devin", Status: "idle", Title: "task", CreatedAt: 1, UpdatedAt: 1}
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
			fields = nil
			_ = json.Unmarshal(encoded, &fields)
			live := NewLiveSessions(db)
			if err = live.Put(fields); err != nil {
				t.Fatal(err)
			}
			if _, _, err = live.BeginSessionUpdate(ctx, columns.ID); err != nil {
				t.Fatal(err)
			}
			row := StableLink{SessionID: columns.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000005", RuntimeInstance: "00000000-0000-4000-8000-000000000006", Generation: 1, Status: "live", UpdatedAt: 1}
			if err = SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			host := &lateSwitchHost{failAck: failAck}
			manager := NewStableRuntimeManager(live, nil)
			attachment := &StableAttachment{live: live, host: host, row: row, epoch: 1}
			owner := &ManagedStableAttachment{manager: manager, taskID: row.SessionID, attachment: attachment, owner: host}
			manager.attachments[row.SessionID] = owner
			if _, err = owner.StopProviderSessionForSwitch(ctx, "00000000-0000-4000-8000-000000000007"); !errors.Is(err, ErrSwitchReplayPending) {
				t.Fatalf("stop: %v", err)
			}
			var emitted []StableDriverEvent
			err = owner.ReplayStoppedProviderSwitch(ctx, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000008", nil }, func(events []StableDriverEvent) { emitted = append(emitted, events...) })
			if failAck {
				if err == nil || !strings.Contains(err.Error(), "ack failed") {
					t.Fatalf("ack failure: %v", err)
				}
			} else if !errors.Is(err, ErrSwitchReplayChanged) {
				t.Fatalf("replay: %v", err)
			}
			got, err := live.Get(columns.ID)
			if err != nil || !strings.Contains(string(got["messages"]), "late output") {
				t.Fatalf("late output lost: %s %v", got["messages"], err)
			}
			link, err := LoadStableLink(ctx, conn, row.SessionID)
			if err != nil || (link != nil) != failAck {
				t.Fatalf("link=%+v err=%v", link, err)
			}
			if len(emitted) == 0 {
				t.Fatal("committed late output was not published")
			}
			if !failAck && host.acknowledged != 2 {
				t.Fatalf("acknowledged %d", host.acknowledged)
			}
			if failAck {
				// The next owner has independently verified the terminated
				// inventory and retries the already committed cursor first.
				host.failAck = false
				attachment = &StableAttachment{live: live, host: host, row: *link, epoch: 1, needsAck: true, stopped: true}
				owner.attachment = attachment
				owner.switchStopConfirmed = true
				owner.switchRecoveryVerified = true
				var replayed []StableDriverEvent
				err = owner.ReplayStoppedProviderSwitch(ctx, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000008", nil }, func(events []StableDriverEvent) { replayed = append(replayed, events...) })
				if !errors.Is(err, ErrSwitchReplayChanged) || host.acknowledged != 2 || len(replayed) != 0 {
					t.Fatalf("ack recovery: %v ack=%d replayed=%d", err, host.acknowledged, len(replayed))
				}
				if link, err = LoadStableLink(ctx, conn, row.SessionID); err != nil || link != nil {
					t.Fatalf("recovery link=%+v err=%v", link, err)
				}
			}
		})
	}
}
