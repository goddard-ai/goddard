package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type cancellationCommander struct {
	attachment *StableAttachment
	calls      int
	receipt    string
	failure    error
}

func (*cancellationCommander) Grant() runtimeipc.ControlGrant {
	return runtimeipc.ControlGrant{Epoch: 7}
}

func (c *cancellationCommander) Execute(_ context.Context, command string, session *runtimeipc.SessionRef, action json.RawMessage) (runtimeipc.CommandReceipt, error) {
	c.calls++
	var body struct {
		Op   string `json:"op"`
		Turn string `json:"turnId"`
	}
	if json.Unmarshal(action, &body) != nil || body.Op != "cancelTurn" || session == nil || session.Generation != 1 {
		return runtimeipc.CommandReceipt{}, errors.New("invalid cancel")
	}
	if _, held := c.attachment.gate.cancelling[body.Turn]; !held {
		return runtimeipc.CommandReceipt{}, errors.New("cancel was sent before the hold")
	}
	return runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(c.receipt)}, c.failure
}

func TestManagedCancelKeepsHoldUntilSettlement(t *testing.T) {
	const turn = "00000000-0000-4000-8000-000000000004"
	const command = "00000000-0000-4000-8000-000000000005"
	for _, tc := range []struct {
		name, receipt                     string
		failure, inherited, held, stopped bool
	}{
		{"accepted", `{"state":"providerAccepted"}`, false, false, true, false},
		{"uncertain", `{"state":"uncertain","stage":"acceptanceUnknown","detail":"lost"}`, false, false, true, false},
		{"refused after dispatch", `{"state":"terminal","outcome":{"kind":"refused"}}`, false, false, true, false},
		{"rejected", `{"state":"rejected","code":"invalidAction","detail":"closed"}`, false, false, false, false},
		{"rejected inherited", `{"state":"rejected","code":"invalidAction","detail":"closed"}`, false, true, false, false},
		{"transport unknown", "", true, false, true, true},
		{"invalid receipt", `{"state":"surprise"}`, false, false, true, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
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
			attachment := &StableAttachment{live: NewLiveSessions(db), row: row, gate: stableDispatchGate{inherited: map[string]struct{}{}, releasePending: true}}
			if tc.inherited {
				attachment.gate.inherited[turn] = struct{}{}
			}
			owner := &cancellationCommander{attachment: attachment, receipt: tc.receipt}
			if tc.failure {
				owner.failure = errors.New("lost response")
			}
			manager := NewStableRuntimeManager(attachment.live, nil)
			managed := &ManagedStableAttachment{manager: manager, taskID: row.SessionID, attachment: attachment, owner: owner}
			manager.attachments[row.SessionID] = managed
			_, err := managed.CancelTurn(ctx, turn, command)
			if (err != nil) != tc.stopped || owner.calls != 1 || attachment.stopped != tc.stopped {
				t.Fatalf("cancel: calls=%d stopped=%v err=%v", owner.calls, attachment.stopped, err)
			}
			_, held := attachment.gate.cancelling[turn]
			if held != tc.held {
				t.Fatalf("cancelling hold=%v", held)
			}
			if tc.held && !tc.stopped {
				if _, err := managed.CancelTurn(ctx, turn, command); err == nil || owner.calls != 1 {
					t.Fatal("duplicate cancellation reached the host")
				}
			}
			if attachment.gate.releaseReady() != (!tc.held && !tc.inherited) {
				t.Fatal("incorrect dispatch readiness")
			}
			other, err := attachment.gate.afterPage([]json.RawMessage{json.RawMessage(`{"event":{"kind":"turnCancelled","turnId":"00000000-0000-4000-8000-000000000006"}}`)})
			if err != nil || other.releaseReady() != attachment.gate.releaseReady() {
				t.Fatal("other turn released hold")
			}
			settled, err := attachment.gate.afterPage([]json.RawMessage{json.RawMessage(`{"event":{"kind":"turnCancelled","turnId":"` + turn + `"}}`)})
			if err != nil || !settled.releaseReady() {
				t.Fatalf("settlement did not release: %v", err)
			}
		})
	}
}

func TestManagedCancelRejectsReplacedOwner(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	replacement := row
	replacement.RuntimeSessionID = "00000000-0000-4000-8000-000000000009"
	if err := SaveStableLink(ctx, conn, replacement); err != nil {
		t.Fatal(err)
	}
	attachment := &StableAttachment{live: NewLiveSessions(db), row: row}
	owner := &cancellationCommander{attachment: attachment, receipt: `{"state":"providerAccepted"}`}
	manager := NewStableRuntimeManager(attachment.live, nil)
	managed := &ManagedStableAttachment{manager: manager, taskID: row.SessionID, attachment: attachment, owner: owner}
	manager.attachments[row.SessionID] = managed
	if _, err := managed.CancelTurn(ctx, "00000000-0000-4000-8000-000000000004", "00000000-0000-4000-8000-000000000005"); err == nil || owner.calls != 0 || !attachment.stopped {
		t.Fatalf("replaced owner reached host: calls=%d err=%v", owner.calls, err)
	}
}
