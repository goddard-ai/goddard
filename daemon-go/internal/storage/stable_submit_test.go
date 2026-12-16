package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type submitTestOwner struct {
	actions []string
	failAt  int
	fail    bool
}

func (c *submitTestOwner) Execute(_ context.Context, _ string, _ *runtimeipc.SessionRef, action json.RawMessage) (runtimeipc.CommandReceipt, error) {
	var body struct {
		Op string `json:"op"`
	}
	if json.Unmarshal(action, &body) != nil {
		return runtimeipc.CommandReceipt{}, errors.New("bad action")
	}
	c.actions = append(c.actions, body.Op)
	if len(c.actions) == c.failAt {
		if c.fail {
			return runtimeipc.CommandReceipt{}, errors.New("lost response")
		}
		return runtimeipc.CommandReceipt{Disposition: json.RawMessage(`{"state":"rejected","code":"invalidAction","detail":"no"}`)}, nil
	}
	if body.Op == "permitDispatch" {
		return runtimeipc.CommandReceipt{Disposition: json.RawMessage(`{"state":"terminal","outcome":{"kind":"completed"}}`)}, nil
	}
	return runtimeipc.CommandReceipt{Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}, nil
}

func TestSavedPromptSubmitStopsOnUnconfirmedCommand(t *testing.T) {
	for _, tc := range []struct {
		name      string
		failAt    int
		fail      bool
		wantCalls int
	}{{"permission rejected", 1, false, 1}, {"submit response lost", 2, true, 2}} {
		t.Run(tc.name, func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			cols := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "devin", Status: "working", CreatedAt: 1, UpdatedAt: 1}
			session, err := ProjectSession(cols)
			if err != nil {
				t.Fatal(err)
			}
			delete(session, "detail_loaded")
			const msg = "00000000-0000-4000-8000-000000000003"
			const turn = "00000000-0000-4000-8000-000000000004"
			session["messages"] = []any{map[string]any{"id": msg, "turn_id": turn, "role": "user", "content": "saved", "created_at": 1, "streaming": false}}
			session["turns"] = []any{map[string]any{"id": turn, "turn_count": 1, "status": "running", "started_at": 1}}
			raw, _ := json.Marshal(session)
			var fields map[string]json.RawMessage
			_ = json.Unmarshal(raw, &fields)
			write, err := PrepareIndexedNewSessionWrite(cols, fields)
			if err != nil {
				t.Fatal(err)
			}
			if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
				t.Fatal(err)
			}
			if err = write.Write(ctx, conn); err != nil {
				t.Fatal(err)
			}
			if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
				t.Fatal(err)
			}
			row := StableLink{SessionID: cols.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000005", RuntimeInstance: "00000000-0000-4000-8000-000000000006", Generation: 1, Status: "live"}
			if err = SaveStableLink(ctx, conn, row); err != nil {
				t.Fatal(err)
			}
			skeleton, _ := ProjectSession(cols)
			raw, _ = json.Marshal(skeleton)
			fields = nil
			_ = json.Unmarshal(raw, &fields)
			live := NewLiveSessions(db)
			if err = live.Put(fields); err != nil {
				t.Fatal(err)
			}
			if _, _, err = live.BeginSessionUpdate(ctx, cols.ID); err != nil {
				t.Fatal(err)
			}
			attachment := &StableAttachment{live: live, row: row}
			owner := &submitTestOwner{failAt: tc.failAt, fail: tc.fail}
			manager := NewStableRuntimeManager(live, nil)
			managed := &ManagedStableAttachment{manager: manager, taskID: cols.ID, attachment: attachment, owner: owner}
			manager.attachments[cols.ID] = managed
			input := StableSubmission{MessageID: msg, ProductTurnID: turn, DeliveryID: "00000000-0000-4000-8000-000000000007", RuntimeTurnID: "00000000-0000-4000-8000-000000000008", PermitCommandID: "00000000-0000-4000-8000-000000000009", SubmitCommandID: "00000000-0000-4000-8000-000000000010", Input: "saved"}
			if _, err = managed.SubmitSavedPrompt(ctx, input); err == nil || !attachment.stopped || len(owner.actions) != tc.wantCalls {
				t.Fatalf("unexpected result: calls=%v stopped=%v err=%v", owner.actions, attachment.stopped, err)
			}
			if _, err = managed.SubmitSavedPrompt(ctx, input); err == nil || len(owner.actions) != tc.wantCalls {
				t.Fatal("unconfirmed command was repeated")
			}
			live.mu.Lock()
			reserved := live.updates[cols.ID].reserved
			live.mu.Unlock()
			if reserved {
				t.Fatal("failed submission retained write reservation")
			}
		})
	}
}
