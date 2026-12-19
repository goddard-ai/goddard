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

type initialReplayHost struct {
	failAck bool
	gap     bool
	omit    bool
	acks    []uint64
}

func (h *initialReplayHost) Reconcile(context.Context, uint64) (json.RawMessage, error) {
	return json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000006","epoch":1,"sessions":[{"session":{"sessionId":"00000000-0000-4000-8000-000000000005","generation":1},"adapter":"devin","launch":{"cwd":"/fixture"},"status":{"state":"live"},"highWater":2,"acknowledged":0,"pendingRequests":[],"heldCommands":0,"openTurns":[],"pendingIngress":[],"claims":[]}]}`), nil
}
func (h *initialReplayHost) Events(_ context.Context, _ uint64, cursor runtimeipc.EventCursor, _ uint64) (runtimeipc.EventPage, error) {
	if h.omit {
		return runtimeipc.EventPage{HighWater: cursor.Applied, RetainedFloor: 1, Events: []json.RawMessage{}}, nil
	}
	page := runtimeipc.EventPage{HighWater: 2, RetainedFloor: 1, Events: []json.RawMessage{}}
	if h.gap {
		page.RetainedFloor = 2
	}
	for _, item := range []struct {
		seq  uint64
		text string
	}{{1, "first"}, {2, " second"}} {
		if item.seq <= cursor.Applied {
			continue
		}
		raw, _ := json.Marshal(map[string]any{"runtimeInstance": "00000000-0000-4000-8000-000000000006", "sessionId": cursor.SessionID, "generation": cursor.Generation, "sequence": item.seq, "event": map[string]any{"kind": "turnDelta", "delta": item.text}})
		page.Events = append(page.Events, raw)
		break // One event per page exercises the initial high-water boundary.
	}
	return page, nil
}
func (h *initialReplayHost) Acknowledge(_ context.Context, _ uint64, cursor runtimeipc.EventCursor) error {
	h.acks = append(h.acks, cursor.Applied)
	if h.failAck {
		h.failAck = false
		return errors.New("injected lost acknowledgement")
	}
	return nil
}

func TestInitialReplayHandlesPagesAndLostAcknowledgement(t *testing.T) {
	for _, mode := range []string{"pages", "lost acknowledgement", "retained gap", "omitted page"} {
		t.Run(mode, func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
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
			raw, _ := json.Marshal(value)
			var fields map[string]json.RawMessage
			_ = json.Unmarshal(raw, &fields)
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
			raw, _ = json.Marshal(projection)
			fields = nil
			_ = json.Unmarshal(raw, &fields)
			live := NewLiveSessions(db)
			if err = live.Put(fields); err != nil {
				t.Fatal(err)
			}
			row := StableLink{SessionID: columns.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000005", RuntimeInstance: "00000000-0000-4000-8000-000000000006", Generation: 1, Status: "live"}
			if err = SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			host := &initialReplayHost{failAck: mode == "lost acknowledgement", gap: mode == "retained gap", omit: mode == "omitted page"}
			attach := func(link StableLink) *ManagedStableAttachment {
				t.Helper()
				attachment, err := live.ReattachStableRuntime(ctx, host, 1, link)
				if err != nil {
					t.Fatal(err)
				}
				manager := NewStableRuntimeManager(live, nil)
				managed := &ManagedStableAttachment{manager: manager, taskID: columns.ID, attachment: attachment}
				manager.attachments[columns.ID] = managed
				return managed
			}
			owner := attach(row)
			newID := func() (string, error) { return "00000000-0000-4000-8000-000000000007", nil }
			var emitted []StableDriverEvent
			notify := func(events []StableDriverEvent) { emitted = append(emitted, events...) }
			err = owner.CatchUpInitial(ctx, 2, 2000, newID, notify, nil)
			if mode == "retained gap" || mode == "omitted page" {
				if err == nil || len(emitted) != 0 || len(host.acks) != 0 {
					t.Fatalf("incomplete replay was accepted: %v events=%+v acks=%v", err, emitted, host.acks)
				}
				return
			}
			if mode == "lost acknowledgement" {
				if err == nil || len(emitted) != 1 || len(host.acks) != 1 || host.acks[0] != 1 {
					t.Fatalf("lost acknowledgement: %v events=%+v acks=%v", err, emitted, host.acks)
				}
				current, err := LoadStableLink(ctx, conn, row.SessionID)
				if err != nil || current == nil || current.AppliedSeq != 1 {
					t.Fatalf("committed cursor: %+v %v", current, err)
				}
				owner = attach(*current)
				if err = owner.CatchUpInitial(ctx, 2, 2000, newID, notify, nil); err != nil {
					t.Fatal(err)
				}
			} else if err != nil {
				t.Fatal(err)
			}
			task, err := live.Get(columns.ID)
			if err != nil || !strings.Contains(string(task["messages"]), "first second") || len(emitted) != 2 {
				t.Fatalf("replay output: %s events=%+v err=%v", task["messages"], emitted, err)
			}
			wantAcks := 2
			if mode == "lost acknowledgement" {
				wantAcks = 3
			}
			if len(host.acks) != wantAcks || host.acks[len(host.acks)-1] != 2 {
				t.Fatalf("acknowledgements: %v", host.acks)
			}
		})
	}
}
