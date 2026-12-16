package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type orderedPromptOwner struct {
	notified *bool
	actions  []string
}

func (c *orderedPromptOwner) Execute(_ context.Context, id string, _ *runtimeipc.SessionRef, action json.RawMessage) (runtimeipc.CommandReceipt, error) {
	if !*c.notified {
		return runtimeipc.CommandReceipt{}, errors.New("provider contacted before notification")
	}
	var v struct {
		Op string `json:"op"`
	}
	if json.Unmarshal(action, &v) != nil {
		return runtimeipc.CommandReceipt{}, errors.New("bad action")
	}
	c.actions = append(c.actions, v.Op)
	if v.Op == "permitDispatch" {
		return runtimeipc.CommandReceipt{CommandID: id, Disposition: json.RawMessage(`{"state":"terminal","outcome":{"kind":"completed"}}`)}, nil
	}
	return runtimeipc.CommandReceipt{CommandID: id, Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}, nil
}

func TestManagedPromptPersistsAndNotifiesBeforeHost(t *testing.T) {
	for _, cancelled := range []bool{false, true} {
		name := "delivered"
		if cancelled {
			name = "cancelled after commit"
		}
		t.Run(name, func(t *testing.T) { runManagedPromptTransaction(t, cancelled) })
	}
}

func runManagedPromptTransaction(t *testing.T, cancelled bool) {
	t.Helper()
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	cols := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "devin", Status: "idle", CreatedAt: 1, UpdatedAt: 1}
	value, err := ProjectSession(cols)
	if err != nil {
		t.Fatal(err)
	}
	delete(value, "detail_loaded")
	value["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "earlier", "created_at": 1, "streaming": false}}
	raw, _ := json.Marshal(value)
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
	row := StableLink{SessionID: cols.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", RuntimeInstance: "00000000-0000-4000-8000-000000000005", Generation: 1, Status: "live"}
	if err = SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	projection, _ := ProjectSession(cols)
	raw, _ = json.Marshal(projection)
	fields = nil
	_ = json.Unmarshal(raw, &fields)
	live := NewLiveSessions(db)
	if err = live.Put(fields); err != nil {
		t.Fatal(err)
	}
	attachment := &StableAttachment{live: live, row: row}
	notified := false
	owner := &orderedPromptOwner{notified: &notified}
	manager := NewStableRuntimeManager(live, nil)
	managed := &ManagedStableAttachment{manager: manager, taskID: cols.ID, attachment: attachment, owner: owner}
	manager.attachments[cols.ID] = managed
	prompt := SubmittedPrompt{Message: "new prompt", TurnID: "00000000-0000-4000-8000-000000000006", MessageID: "00000000-0000-4000-8000-000000000007"}
	delivery := StableSubmission{MessageID: prompt.MessageID, ProductTurnID: prompt.TurnID, DeliveryID: "00000000-0000-4000-8000-000000000008", RuntimeTurnID: "00000000-0000-4000-8000-000000000009", PermitCommandID: "00000000-0000-4000-8000-000000000010", SubmitCommandID: "00000000-0000-4000-8000-000000000011", Input: "provider input"}
	notify := func() {
		var content string
		if err := conn.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=? AND id=?`, cols.ID, prompt.MessageID).Scan(&content); err != nil || content != "new prompt" {
			t.Fatalf("notification before persistence: %q %v", content, err)
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
		if err != nil || intent == nil || intent.State != "attempting" || intent.Receipt != nil || intent.Submission != delivery {
			t.Fatalf("notification before durable intent: %+v %v", intent, err)
		}
		if len(owner.actions) != 0 {
			t.Fatal("host contacted before notification")
		}
		notified = true
	}
	if _, err = managed.SubmitPromptAndNotify(ctx, prompt, delivery, "ask", 5, 5000, notify); err == nil || notified || len(owner.actions) != 0 {
		t.Fatal("stale runtime mode was accepted")
	}
	if _, err = conn.ExecContext(ctx, stableIntentSchema); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_intent BEFORE INSERT ON go_stable_submission_intents BEGIN SELECT RAISE(ABORT,'intent failure'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = managed.SubmitPromptAndNotify(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify); err == nil || notified || len(owner.actions) != 0 {
		t.Fatal("failed intent notified or contacted host")
	}
	var count int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND id=?`, cols.ID, prompt.MessageID).Scan(&count); err != nil || count != 0 {
		t.Fatalf("failed intent left prompt: count=%d err=%v", count, err)
	}
	if intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID); err != nil || intent != nil {
		t.Fatalf("failed transaction left intent: %+v %v", intent, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_intent`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_prompt BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = managed.SubmitPromptAndNotify(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify); err == nil || notified || len(owner.actions) != 0 {
		t.Fatal("failed save notified or contacted host")
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_prompt`); err != nil {
		t.Fatal(err)
	}
	if cancelled {
		attemptCtx, cancel := context.WithCancel(ctx)
		defer cancel()
		_, err = managed.SubmitPromptAndNotify(attemptCtx, prompt, delivery, "autoAcceptEdits", 5, 5000, func() { notify(); cancel() })
		if err == nil || !notified || len(owner.actions) != 0 {
			t.Fatalf("cancelled attempt: notified=%v calls=%v err=%v", notified, owner.actions, err)
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
		if err != nil || intent == nil || intent.State != "attempting" || intent.Receipt != nil {
			t.Fatalf("lost prepared intent: %+v %v", intent, err)
		}
		restoredColumns, err := querySessionColumns(ctx, conn, cols.ID)
		if err != nil || len(restoredColumns) != 1 {
			t.Fatalf("reload columns: %v", err)
		}
		restored, err := ProjectSession(restoredColumns[0])
		if err != nil {
			t.Fatal(err)
		}
		encoded, _ := json.Marshal(restored)
		var skeleton map[string]json.RawMessage
		_ = json.Unmarshal(encoded, &skeleton)
		replacementLive := NewLiveSessions(db)
		if err = replacementLive.Put(skeleton); err != nil {
			t.Fatal(err)
		}
		if _, _, err = replacementLive.BeginSessionUpdate(ctx, cols.ID); err != nil {
			t.Fatal(err)
		}
		replacementManager := NewStableRuntimeManager(replacementLive, nil)
		replacement := &ManagedStableAttachment{manager: replacementManager, taskID: cols.ID, attachment: &StableAttachment{live: replacementLive, row: row}, owner: owner}
		replacementManager.attachments[cols.ID] = replacement
		if _, err = replacement.SubmitSavedPrompt(ctx, delivery); err == nil || len(owner.actions) != 0 {
			t.Fatal("unconfirmed prepared prompt was resent")
		}
		return
	}
	receipt, err := managed.SubmitPromptAndNotify(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify)
	if err != nil || !notified || string(receipt.Disposition) != `{"state":"providerAccepted"}` || len(owner.actions) != 2 || owner.actions[0] != "permitDispatch" || owner.actions[1] != "submit" {
		t.Fatalf("submission: actions=%v notified=%v err=%v", owner.actions, notified, err)
	}
	notified = false
	if _, err = managed.SubmitPromptAndNotify(ctx, prompt, delivery, "autoAcceptEdits", 5, 5000, notify); err == nil || notified || len(owner.actions) != 2 {
		t.Fatal("duplicate prompt emitted again")
	}
}
