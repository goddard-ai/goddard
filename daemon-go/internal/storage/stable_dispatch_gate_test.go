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

type dispatchGateCommander struct {
	calls       int
	err         error
	disposition string
}

func (c *dispatchGateCommander) Execute(_ context.Context, _ string, session *runtimeipc.SessionRef, action json.RawMessage) (runtimeipc.CommandReceipt, error) {
	c.calls++
	if session == nil || session.Generation != 1 || string(action) != `{"op":"permitDispatch"}` {
		return runtimeipc.CommandReceipt{}, errors.New("wrong release")
	}
	return runtimeipc.CommandReceipt{Disposition: json.RawMessage(c.disposition)}, c.err
}

func TestRecoveredDispatchHoldWaitsForAllTurnsAndFencesOwner(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	const first = "00000000-0000-4000-8000-000000000004"
	const second = "00000000-0000-4000-8000-000000000005"
	gate := stableDispatchGate{inherited: map[string]struct{}{first: {}, second: {}}, releasePending: true}
	commander := &dispatchGateCommander{disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`}
	attachment := &StableAttachment{live: NewLiveSessions(db), row: row, gate: gate}
	managed := &ManagedStableAttachment{attachment: attachment, owner: commander}
	newID := func() (string, error) { return "00000000-0000-4000-8000-000000000006", nil }
	if err := managed.releaseHeld(ctx, newID); err != nil || commander.calls != 0 {
		t.Fatalf("released open turn: %d %v", commander.calls, err)
	}
	next, err := gate.afterPage([]json.RawMessage{json.RawMessage(`{"event":{"kind":"turnCancelled","turnId":"` + first + `"}}`)})
	if err != nil || next.releaseReady() {
		t.Fatalf("released with second turn: %+v %v", next, err)
	}
	// A discarded page must not mutate the previous gate.
	if len(gate.inherited) != 2 {
		t.Fatal("uncommitted page changed the gate")
	}
	next, err = next.afterPage([]json.RawMessage{json.RawMessage(`{"event":{"kind":"turnCompleted","turnId":"` + second + `"}}`)})
	if err != nil || !next.releaseReady() {
		t.Fatalf("settled turns did not release: %+v %v", next, err)
	}
	attachment.gate = next
	if err = managed.releaseHeld(ctx, newID); err != nil || commander.calls != 1 || attachment.gate.releaseReady() {
		t.Fatalf("release: %d %v", commander.calls, err)
	}
	attachment.gate.releasePending = true
	uncertain := &dispatchGateCommander{err: errors.New("lost receipt")}
	uncertainAttachment := &StableAttachment{live: attachment.live, row: row, gate: attachment.gate}
	uncertainManaged := &ManagedStableAttachment{attachment: uncertainAttachment, owner: uncertain}
	if err = uncertainManaged.releaseHeld(ctx, newID); err == nil || !uncertainAttachment.stopped || uncertain.calls != 1 {
		t.Fatalf("uncertain release continued: %d %v", uncertain.calls, err)
	}
	replacement := row
	replacement.RuntimeSessionID = "00000000-0000-4000-8000-000000000007"
	if err = SaveStableLink(ctx, conn, replacement); err != nil {
		t.Fatal(err)
	}
	if err = managed.releaseHeld(ctx, newID); err == nil || commander.calls != 1 || !attachment.stopped {
		t.Fatalf("stale owner released: %d %v", commander.calls, err)
	}
}

func TestDispatchHoldRejectsMalformedSettlement(t *testing.T) {
	gate := stableDispatchGate{inherited: map[string]struct{}{"00000000-0000-4000-8000-000000000004": {}}, releasePending: true}
	if _, err := gate.afterPage([]json.RawMessage{json.RawMessage(`{"event":{"kind":"turnCancelled"}}`)}); err == nil {
		t.Fatal("accepted settlement without turn identity")
	}
	terminated, err := gate.afterPage([]json.RawMessage{json.RawMessage(`{"event":{"kind":"terminated"}}`)})
	if err != nil || terminated.releaseReady() {
		t.Fatalf("released terminated host: %+v %v", terminated, err)
	}
}

func TestManagedReplayReleasesHeldCommandOnlyAfterCheckpoint(t *testing.T) {
	for _, mode := range []string{"committed", "ack failed", "switch catchup", "untracked host hold"} {
		t.Run(mode, func(t *testing.T) {
			failAck := mode == "ack failed"
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			columns := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "devin", Status: "working", CreatedAt: 1, UpdatedAt: 1}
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
			row := StableLink{SessionID: columns.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000005", RuntimeInstance: "00000000-0000-4000-8000-000000000006", Generation: 1, Status: "live", UpdatedAt: 1}
			if err = SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			const turn = "00000000-0000-4000-8000-000000000007"
			inventory := json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000006","epoch":1,"sessions":[{"session":{"sessionId":"00000000-0000-4000-8000-000000000005","generation":1},"adapter":"devin","launch":{"cwd":"/fixture"},"status":{"state":"live"},"highWater":1,"acknowledged":0,"openTurns":["` + turn + `"],"pendingRequests":[],"heldCommands":1,"pendingIngress":[],"claims":[]}]}`)
			page := runtimeipc.EventPage{HighWater: 1, RetainedFloor: 1, Events: []json.RawMessage{json.RawMessage(`{"runtimeInstance":"00000000-0000-4000-8000-000000000006","sessionId":"00000000-0000-4000-8000-000000000005","generation":1,"sequence":1,"event":{"kind":"turnCancelled","turnId":"` + turn + `"}}`)}}
			commander := &dispatchGateCommander{disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`}
			host := &replayHost{inventory: inventory, page: page, ack: func(_ context.Context, _ uint64, cursor runtimeipc.EventCursor) error {
				if commander.calls != 0 || cursor.Applied != 1 {
					t.Fatalf("release before checkpoint acknowledgement: %d %+v", commander.calls, cursor)
				}
				if failAck {
					return errors.New("ack failed")
				}
				return nil
			}}
			if err = validateStableInventory(inventory, 1, row, "devin", nil); err == nil {
				t.Fatal("unmanaged reader accepted held command")
			}
			attachment, err := live.reattachStableRuntime(ctx, host, 1, row, true, nil)
			if err != nil {
				t.Fatal(err)
			}
			if mode != "untracked host hold" {
				// Model a local hold: the controller still owes a permit, but
				// the host itself has no unknown delivery in its queue.
				host.inventory = json.RawMessage(strings.Replace(string(inventory), `"heldCommands":1`, `"heldCommands":0`, 1))
			}
			manager := NewStableRuntimeManager(live, nil)
			managed := &ManagedStableAttachment{manager: manager, taskID: row.SessionID, attachment: attachment, owner: commander}
			manager.attachments[row.SessionID] = managed
			newID := func() (string, error) { return "00000000-0000-4000-8000-000000000008", nil }
			var result StablePageResult
			var notified []StableDriverEvent
			if mode == "switch catchup" {
				result, err = managed.PollBeforeProviderSwitch(ctx, 2, 2000, newID)
			} else if mode == "untracked host hold" {
				result, err = managed.PollAndNotify(ctx, 0, 2, 2000, newID, func(events []StableDriverEvent) { notified = append(notified, events...) }, nil)
			} else {
				result, err = managed.Poll(ctx, 0, 2, 2000, newID)
			}
			if mode == "untracked host hold" {
				if err != nil || !result.Committed || commander.calls != 0 || attachment.stopped || len(notified) == 0 || notified[len(notified)-1].Kind != "error" {
					t.Fatalf("untracked hold released: %+v %v calls %d", result, err, commander.calls)
				}
				host.page.Events = nil
				notified = nil
				if _, err := managed.PollAndNotify(ctx, 0, 2, 2000, newID, func(events []StableDriverEvent) { notified = append(notified, events...) }, nil); err != nil || len(notified) != 0 || commander.calls != 0 {
					t.Fatalf("untracked hold did not remain supervised: %v %+v", err, notified)
				}
				return
			}
			if err != nil || !result.Committed {
				t.Fatalf("poll: %+v %v", result, err)
			}
			if failAck {
				if result.AckErr == nil || commander.calls != 0 {
					t.Fatalf("released after failed ack: %+v calls %d", result, commander.calls)
				}
			} else if mode == "switch catchup" {
				if result.AckErr != nil || commander.calls != 0 || !attachment.gate.releaseReady() {
					t.Fatalf("switch catchup dispatched held command: %+v calls %d", result, commander.calls)
				}
			} else if result.AckErr != nil || commander.calls != 1 {
				t.Fatalf("held command not released: %+v calls %d", result, commander.calls)
			}
		})
	}
}

func TestRuntimeActiveTurnTracksCommittedEvents(t *testing.T) {
	const first = "00000000-0000-4000-8000-000000000001"
	const second = "00000000-0000-4000-8000-000000000002"
	gate := stableDispatchGate{active: first, inherited: map[string]struct{}{first: {}}}
	next, err := gate.afterPage([]json.RawMessage{json.RawMessage(`{"event":{"kind":"turnStarted","turnId":"` + second + `"}}`), json.RawMessage(`{"event":{"kind":"turnCancelled","turnId":"` + first + `"}}`)})
	if err != nil || next.active != second || gate.active != first || len(gate.inherited) != 1 {
		t.Fatalf("turn tracking: next=%+v original=%+v err=%v", next, gate, err)
	}
	if _, err = gate.afterPage([]json.RawMessage{json.RawMessage(`{"event":{"kind":"turnStarted"}}`)}); err == nil {
		t.Fatal("accepted started event without identity")
	}
}

func TestRuntimeHeldInventoryRequiresCurrentOwner(t *testing.T) {
	row := StableLink{RuntimeInstance: "00000000-0000-4000-8000-000000000006", RuntimeSessionID: "00000000-0000-4000-8000-000000000005", Generation: 1}
	valid := `{"runtimeInstance":"00000000-0000-4000-8000-000000000006","epoch":1,"sessions":[{"session":{"sessionId":"00000000-0000-4000-8000-000000000005","generation":1},"status":{"state":"live"},"heldCommands":2}]}`
	count, err := runtimeHeldCount(json.RawMessage(valid), 1, row)
	if err != nil || count != 2 {
		t.Fatalf("valid inventory: %d %v", count, err)
	}
	for _, raw := range []string{
		strings.Replace(valid, `"epoch":1`, `"epoch":2`, 1),
		strings.Replace(valid, `"generation":1`, `"generation":2`, 1),
		strings.Replace(valid, `"heldCommands":2`, `"heldCommands":null`, 1),
		strings.Replace(valid, `"state":"live"`, `"state":"terminated"`, 1),
		strings.Replace(valid, `"heldCommands":2`, `"heldCommands":0,"heldCommands":0`, 1),
	} {
		if _, err := runtimeHeldCount(json.RawMessage(raw), 1, row); err == nil {
			t.Fatalf("accepted unsafe inventory %s", raw)
		}
	}
}
