package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type providerStopFixture struct {
	calls       int
	disposition string
	err         error
	wrongID     bool
	cancel      func()
	after       func()
}

func (f *providerStopFixture) Execute(_ context.Context, id string, ref *runtimeipc.SessionRef, action json.RawMessage) (runtimeipc.CommandReceipt, error) {
	f.calls++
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
		name, disposition                                                                           string
		commandErr                                                                                  error
		wrongID, stale, failDelete, success, remainsUsable, cancelAfterReceipt, replaceAfterReceipt bool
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
			attachment := &StableAttachment{live: live, row: row}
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
			if !test.stale && fixture.calls != 1 {
				t.Fatalf("stop calls=%d", fixture.calls)
			}
			link, err := LoadStableLink(context.Background(), conn, row.SessionID)
			if err != nil {
				t.Fatal(err)
			}
			if (link == nil) != test.success {
				t.Fatalf("link after stop: %+v", link)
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
