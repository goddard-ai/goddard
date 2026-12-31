package storage

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type providerStopFixture struct {
	calls                       int
	disposition                 string
	err                         error
	wrongID                     bool
	cancel                      func()
	after                       func()
	before                      func(string)
	pendingBefore, pendingAfter bool
	held                        uint64
}

func (f *providerStopFixture) Reconcile(_ context.Context, epoch uint64) (json.RawMessage, error) {
	return json.RawMessage(fmt.Sprintf(`{"runtimeInstance":"00000000-0000-4000-8000-000000000003","epoch":%d,"sessions":[{"session":{"sessionId":"00000000-0000-4000-8000-000000000002","generation":1},"status":{"state":"live"},"heldCommands":%d}]}`, epoch, f.held)), nil
}

func TestStopProviderRejectsUntrackedHostQueue(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Namespace: "test", Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	fixture := &providerStopFixture{held: 1, disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`}
	live := NewLiveSessions(db)
	manager := NewStableRuntimeManager(live, nil)
	attachment := &StableAttachment{live: live, row: row, host: fixture}
	owner := &ManagedStableAttachment{manager: manager, taskID: row.SessionID, attachment: attachment, owner: fixture}
	manager.attachments[row.SessionID] = owner
	live.sessions[row.SessionID] = sessionFields{"status": json.RawMessage(`"idle"`), "turns": json.RawMessage("[]"), "messages": json.RawMessage("[]")}
	if !live.RuntimeEvictable(row.SessionID, false) {
		t.Fatal("expected idle before enqueue")
	}
	live.sessions[row.SessionID]["queued_messages"] = json.RawMessage(`[{"content":"new work"}]`)
	if _, err := owner.StopIdleProviderSession(ctx, "00000000-0000-4000-8000-000000000004", false); !errors.Is(err, ErrRuntimeWorkUnsettled) {
		t.Fatalf("late enqueue: %v", err)
	}
	delete(live.sessions[row.SessionID], "queued_messages")
	if _, err := owner.StopProviderSessionForSwitch(ctx, "00000000-0000-4000-8000-000000000004"); err == nil {
		t.Fatal("untracked host work was retired")
	}
	if fixture.calls != 0 {
		t.Fatal("untracked host work reached stopSession")
	}
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil || stored == nil || *stored != row {
		t.Fatalf("runtime link changed: %+v %v", stored, err)
	}
}
func (f *providerStopFixture) Acknowledge(context.Context, uint64, runtimeipc.EventCursor) error {
	return nil
}
func (f *providerStopFixture) Events(_ context.Context, _ uint64, cursor runtimeipc.EventCursor, _ uint64) (runtimeipc.EventPage, error) {
	event := func(seq uint64, kind string) json.RawMessage {
		value, _ := json.Marshal(map[string]any{"runtimeInstance": "00000000-0000-4000-8000-000000000003", "sessionId": cursor.SessionID, "generation": cursor.Generation, "sequence": seq, "event": map[string]any{"kind": kind, "reason": map[string]any{"kind": "requested"}}})
		return value
	}
	page := runtimeipc.EventPage{Events: []json.RawMessage{}, HighWater: cursor.Applied, RetainedFloor: 1}
	if f.calls == 0 && f.pendingBefore {
		page.Events = append(page.Events, event(cursor.Applied+1, "turnDelta"))
		page.HighWater++
	}
	if f.calls > 0 {
		if f.pendingAfter {
			page.Events = append(page.Events, event(cursor.Applied+1, "turnDelta"))
			page.HighWater++
		}
		page.Events = append(page.Events, event(page.HighWater+1, "terminated"))
		page.HighWater++
	}
	return page, nil
}

func (f *providerStopFixture) Execute(_ context.Context, id string, ref *runtimeipc.SessionRef, action json.RawMessage) (runtimeipc.CommandReceipt, error) {
	f.calls++
	if f.before != nil {
		f.before(id)
	}
	if f.cancel != nil {
		f.cancel()
	}
	if f.after != nil {
		f.after()
	}
	if ref == nil || ref.SessionID != "00000000-0000-4000-8000-000000000002" || ref.Generation != 1 || string(action) != `{"op":"stopSession"}` {
		return runtimeipc.CommandReceipt{}, errors.New("wrong stop envelope")
	}
	if f.wrongID {
		id = "00000000-0000-4000-8000-000000000099"
	}
	return runtimeipc.CommandReceipt{CommandID: id, Disposition: json.RawMessage(f.disposition)}, f.err
}

func TestStopProviderSessionRequiresConfirmedTermination(t *testing.T) {
	for _, test := range []struct {
		name, disposition                                                                                       string
		commandErr                                                                                              error
		wrongID, stale, failDelete, failInsert, success, remainsUsable, cancelAfterReceipt, replaceAfterReceipt bool
	}{
		{name: "confirmed", disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`, success: true},
		{name: "cancel-after-confirmation", disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`, success: true, cancelAfterReceipt: true},
		{name: "uncertain", disposition: `{"state":"uncertain","stage":"outcomeUnknown"}`},
		{name: "accepted-is-not-stopped", disposition: `{"state":"providerAccepted"}`},
		{name: "refused", disposition: `{"state":"terminal","outcome":{"kind":"refused"}}`, remainsUsable: true},
		{name: "rejected", disposition: `{"state":"rejected","code":"invalidAction","detail":"no"}`, remainsUsable: true},
		{name: "malformed-rejection", disposition: `{"state":"rejected"}`},
		{name: "malformed-sequence", disposition: `{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":false}`},
		{name: "invalid-outcome", disposition: `{"state":"terminal","outcome":{"kind":"failed"}}`},
		{name: "malformed", disposition: `{"state":"terminal"}`},
		{name: "wrong-command", disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`, wrongID: true},
		{name: "lost-receipt", commandErr: errors.New("lost receipt")},
		{name: "stale-owner", disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`, stale: true},
		{name: "delete-failure", disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`, failDelete: true},
		{name: "intent-write-failure", disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`, failInsert: true, remainsUsable: true},
		{name: "owner-replaced-after-stop", disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`, replaceAfterReceipt: true},
	} {
		t.Run(test.name, func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Namespace: "test", Generation: 1, Status: "live"}
			if err := SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			live := NewLiveSessions(db)
			manager := NewStableRuntimeManager(live, nil)
			fixture := &providerStopFixture{disposition: test.disposition, err: test.commandErr, wrongID: test.wrongID}
			fixture.before = func(id string) {
				var recorded string
				if err := conn.QueryRowContext(context.Background(), `SELECT command_id FROM go_stable_switch_stops WHERE task_id=?`, row.SessionID).Scan(&recorded); err != nil || recorded != id {
					t.Fatalf("stop contacted host before durable identity: %q %v", recorded, err)
				}
			}
			attachment := &StableAttachment{live: live, row: row, host: fixture}
			owner := &ManagedStableAttachment{manager: manager, taskID: row.SessionID, attachment: attachment, owner: fixture}
			manager.attachments[row.SessionID] = owner
			if test.stale {
				changed := row
				changed.Generation = 2
				if err := SaveStableLink(ctx, conn, changed); err != nil {
					t.Fatal(err)
				}
			}
			if test.failDelete {
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_link_delete BEFORE DELETE ON stable_runtime_links BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
					t.Fatal(err)
				}
			}
			if test.failInsert {
				if _, err := conn.ExecContext(ctx, stableSwitchStopSchema); err != nil {
					t.Fatal(err)
				}
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_stop_intent BEFORE INSERT ON go_stable_switch_stops BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
					t.Fatal(err)
				}
			}
			if test.cancelAfterReceipt {
				var cancel context.CancelFunc
				ctx, cancel = context.WithCancel(ctx)
				fixture.cancel = cancel
			}
			if test.replaceAfterReceipt {
				fixture.after = func() {
					changed := row
					changed.Generation = 2
					if err := SaveStableLink(context.Background(), conn, changed); err != nil {
						t.Fatal(err)
					}
				}
			}
			_, err := owner.StopProviderSessionForSwitch(ctx, "00000000-0000-4000-8000-000000000004")
			if (err == nil) != test.success {
				t.Fatalf("stop result: %v", err)
			}
			if attachment.stopped == test.remainsUsable {
				t.Fatal("unexpected attachment state")
			}
			if test.stale && fixture.calls != 0 {
				t.Fatal("stale owner sent stop")
			}
			if !test.stale && !test.failInsert && fixture.calls != 1 {
				t.Fatalf("stop calls=%d", fixture.calls)
			}
			if test.failInsert && fixture.calls != 0 {
				t.Fatal("host contacted after stop intent write failed")
			}
			link, err := LoadStableLink(context.Background(), conn, row.SessionID)
			if err != nil {
				t.Fatal(err)
			}
			if (link == nil) != test.success {
				t.Fatalf("link after stop: %+v", link)
			}
			if !test.stale {
				pending := ensureNoPendingSwitchStop(context.Background(), conn, row.SessionID)
				if (pending == nil) != (test.success || test.remainsUsable) {
					t.Fatalf("unexpected stop intent: %v", pending)
				}
			}
			if test.failDelete {
				var table bool
				if err := conn.QueryRowContext(context.Background(), `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_retired_checkpoints')`).Scan(&table); err != nil || table {
					t.Fatalf("failed retirement left proof: %v %v", table, err)
				}
			}
			if (test.stale || test.replaceAfterReceipt) && (link == nil || link.Generation != 2) {
				t.Fatal("replacement link was removed")
			}
			if !test.remainsUsable {
				if _, err := owner.StopProviderSessionForSwitch(ctx, "00000000-0000-4000-8000-000000000005"); err == nil || fixture.calls > 1 {
					t.Fatal("fenced attachment sent another stop")
				}
			}
		})
	}
}

func TestProviderSwitchKeepsLinkWhileGoDeliveryNeedsReconciliation(t *testing.T) {
	for _, tc := range []struct {
		name, disposition string
		blocked           bool
	}{
		{"accepted", `{"state":"providerAccepted"}`, true},
		{"terminal event checkpointed", `{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":5}`, false},
		{"terminal event ahead of checkpoint", `{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":6}`, true},
		{"rejected", `{"state":"rejected","code":"invalidAction","detail":"no"}`, false},
		{"terminal without event", `{"state":"terminal","outcome":{"kind":"refused"}}`, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Namespace: "test", Generation: 1, AppliedSeq: 5, Status: "live"}
			if err := SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			submission := StableSubmission{MessageID: "00000000-0000-4000-8000-000000000005", ProductTurnID: "00000000-0000-4000-8000-000000000006", DeliveryID: "00000000-0000-4000-8000-000000000007", RuntimeTurnID: "00000000-0000-4000-8000-000000000008", PermitCommandID: "00000000-0000-4000-8000-000000000009", SubmitCommandID: "00000000-0000-4000-8000-000000000010"}
			if err := insertStableSubmissionIntent(ctx, conn, row, submission); err != nil {
				t.Fatal(err)
			}
			if err := recordStableSubmissionReceipt(ctx, conn, row.SessionID, submission.SubmitCommandID, runtimeipc.CommandReceipt{CommandID: submission.SubmitCommandID, Disposition: json.RawMessage(tc.disposition)}); err != nil {
				t.Fatal(err)
			}
			live := NewLiveSessions(db)
			manager := NewStableRuntimeManager(live, nil)
			fixture := &providerStopFixture{disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`}
			attachment := &StableAttachment{live: live, row: row, host: fixture}
			owner := &ManagedStableAttachment{manager: manager, taskID: row.SessionID, attachment: attachment, owner: fixture}
			manager.attachments[row.SessionID] = owner
			_, err := owner.StopProviderSessionForSwitch(ctx, "00000000-0000-4000-8000-000000000004")
			if (err != nil) != tc.blocked {
				t.Fatalf("stop result: %v", err)
			}
			link, err := LoadStableLink(ctx, conn, row.SessionID)
			if err != nil || (link != nil) != tc.blocked || (fixture.calls == 0) != tc.blocked || attachment.stopped == tc.blocked {
				t.Fatalf("link=%+v calls=%d stopped=%v err=%v", link, fixture.calls, attachment.stopped, err)
			}
			intent, err := LoadStableSubmissionIntent(ctx, conn, row.SessionID, submission.SubmitCommandID)
			if err != nil || intent == nil || intent.Receipt == nil || string(intent.Receipt.Disposition) != tc.disposition {
				t.Fatal("switch changed recorded delivery evidence")
			}
			if !tc.blocked {
				if err = ensureSwitchCanRetireIntents(ctx, conn, row.SessionID, nil); err != nil {
					t.Fatalf("retired proof was not recognized: %v", err)
				}
				if tc.name == "terminal event checkpointed" {
					if _, err = conn.ExecContext(ctx, `UPDATE go_stable_retired_checkpoints SET applied_seq=4`); err != nil {
						t.Fatal(err)
					}
					if err = ensureSwitchCanRetireIntents(ctx, conn, row.SessionID, nil); err == nil {
						t.Fatal("accepted insufficient retired checkpoint")
					}
				}
			}
		})
	}
}

func TestProviderSwitchFencesUnverifiedConfiguration(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Namespace: "test", Generation: 1, Status: "live"}
	const command = "00000000-0000-4000-8000-000000000004"
	if err := insertStableConfigIntent(ctx, conn, row, command, 1, json.RawMessage(`{"op":"reconfigure","revision":1,"target":{"provider":"devin"}}`)); err != nil {
		t.Fatal(err)
	}
	if err := ensureSwitchCanRetireIntents(ctx, conn, row.SessionID, &row); err == nil {
		t.Fatal("accepted unresolved configuration")
	}
	receipt, _ := json.Marshal(runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(`{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":5}`)})
	if _, err := conn.ExecContext(ctx, `UPDATE go_stable_config_intents SET resolved=1,receipt_json=? WHERE command_id=?`, string(receipt), command); err != nil {
		t.Fatal(err)
	}
	if err := ensureSwitchCanRetireIntents(ctx, conn, row.SessionID, &row); err == nil {
		t.Fatal("accepted unverified activation")
	}
	if _, err := conn.ExecContext(ctx, `UPDATE go_stable_config_intents SET activation_verified=1 WHERE command_id=?`, command); err != nil {
		t.Fatal(err)
	}
	if err := ensureSwitchCanRetireIntents(ctx, conn, row.SessionID, &row); err != nil {
		t.Fatalf("verified activation rejected: %v", err)
	}
}

func TestProviderSwitchRetainsUnappliedRuntimeEvents(t *testing.T) {
	for _, after := range []bool{false, true} {
		t.Run(map[bool]string{false: "before stop", true: "during stop"}[after], func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Namespace: "test", Generation: 1, Status: "live"}
			if err := SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			live := NewLiveSessions(db)
			manager := NewStableRuntimeManager(live, nil)
			fixture := &providerStopFixture{disposition: `{"state":"terminal","outcome":{"kind":"completed"}}`, pendingBefore: !after, pendingAfter: after}
			attachment := &StableAttachment{live: live, row: row, host: fixture}
			owner := &ManagedStableAttachment{manager: manager, taskID: row.SessionID, attachment: attachment, owner: fixture}
			manager.attachments[row.SessionID] = owner
			if _, err := owner.StopProviderSessionForSwitch(ctx, "00000000-0000-4000-8000-000000000004"); err == nil {
				t.Fatal("unapplied event allowed link retirement")
			}
			link, err := LoadStableLink(ctx, conn, row.SessionID)
			if err != nil || link == nil || fixture.calls != map[bool]int{false: 0, true: 1}[after] || attachment.stopped != after {
				t.Fatalf("link=%+v calls=%d stopped=%v err=%v", link, fixture.calls, attachment.stopped, err)
			}
		})
	}
}

type blockingStopReader struct{ StableRuntimeReader }

func (blockingStopReader) Events(ctx context.Context, _ uint64, _ runtimeipc.EventCursor, _ uint64) (runtimeipc.EventPage, error) {
	<-ctx.Done()
	return runtimeipc.EventPage{}, fmt.Errorf("runtime socket: %w", ctx.Err())
}

func TestRequestedStopPollTimeoutLeavesTerminationPending(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if ok, err := waitRequestedStopEvent(ctx, blockingStopReader{}, 1, StableLink{}); ok || err != nil {
		t.Fatalf("local timeout should leave stop pending: confirmed=%v err=%v", ok, err)
	}
	cancel()
	if ok, err := waitRequestedStopEvent(ctx, blockingStopReader{}, 1, StableLink{}); ok || !errors.Is(err, context.Canceled) {
		t.Fatalf("lost caller cancellation: confirmed=%v err=%v", ok, err)
	}
}
