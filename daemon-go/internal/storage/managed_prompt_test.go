package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type orderedPromptOwner struct {
	notified         *bool
	actions          []string
	fail             bool
	started, release chan struct{}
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
	if c.started != nil && v.Op == "permitDispatch" {
		close(c.started)
		<-c.release
	}
	if c.fail {
		return runtimeipc.CommandReceipt{}, errors.New("lost host response")
	}
	if v.Op == "permitDispatch" {
		return runtimeipc.CommandReceipt{CommandID: id, Disposition: json.RawMessage(`{"state":"terminal","outcome":{"kind":"completed"}}`)}, nil
	}
	return runtimeipc.CommandReceipt{CommandID: id, Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}, nil
}

func TestManagedPromptPersistsAndNotifiesBeforeHost(t *testing.T) {
	for _, scenario := range []string{"delivered", "configured stopped", "nonblocking gate", "resume", "stop", "gate denied", "stop during notification", "mode changed", "uncertain"} {
		t.Run(scenario, func(t *testing.T) { runManagedPromptTransaction(t, scenario) })
	}
}

func runManagedPromptTransaction(t *testing.T, scenario string) {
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
	delivery := StableSubmission{MessageID: prompt.MessageID, ProductTurnID: prompt.TurnID, DeliveryID: "00000000-0000-4000-8000-000000000008", RuntimeTurnID: "00000000-0000-4000-8000-000000000009", PermitCommandID: "00000000-0000-4000-8000-000000000010", SubmitCommandID: "00000000-0000-4000-8000-000000000011", Input: "provider input", RuntimeMode: "autoAcceptEdits"}
	notify := func() {
		var content string
		if err := conn.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=? AND id=?`, cols.ID, prompt.MessageID).Scan(&content); err != nil || content != "new prompt" {
			t.Fatalf("notification before persistence: %q %v", content, err)
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
		if err != nil || intent == nil || intent.State != "attempting" || intent.Phase != "prepared" || intent.Receipt != nil || intent.Submission != delivery {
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
	if scenario == "configured stopped" {
		configID := "00000000-0000-4000-8000-000000000013"
		action := json.RawMessage(`{"op":"reconfigure","revision":1,"target":{"provider":"devin","model":"new","options":null}}`)
		if err = insertStableConfigIntent(ctx, conn, row, configID, 1, action); err != nil {
			t.Fatal(err)
		}
		config := json.RawMessage(`{"provider":"devin","options":{"mode":"autoAcceptEdits","model":"new"}}`)
		_, err = managed.SubmitConfiguredPromptAndEnqueue(ctx, prompt, delivery, "", config, true, 5, 5000, func() { notified = true }, nil)
		if err != nil || !notified || len(owner.actions) != 0 {
			t.Fatalf("stopped configured prompt: notified=%v calls=%v err=%v", notified, owner.actions, err)
		}
		if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND id=?`, cols.ID, prompt.MessageID).Scan(&count); err != nil || count != 1 {
			t.Fatalf("stopped prompt persistence: %d %v", count, err)
		}
		if intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID); err != nil || intent != nil {
			t.Fatalf("stopped prompt created delivery intent: %+v %v", intent, err)
		}
		return
	}
	if scenario == "nonblocking gate" {
		owner.started, owner.release = make(chan struct{}), make(chan struct{})
		gateReturned, done := make(chan struct{}), make(chan error, 1)
		go func() {
			_, err := managed.SubmitPromptAndEnqueue(ctx, prompt, delivery, "autoAcceptEdits", nil, 5, 5000, func() { notified = true }, func(enqueue func()) error { enqueue(); close(gateReturned); return nil })
			done <- err
		}()
		select {
		case <-gateReturned:
		case <-time.After(3 * time.Second):
			t.Fatal("enqueue gate blocked on host")
		}
		select {
		case <-owner.started:
		case <-time.After(3 * time.Second):
			t.Fatal("host call did not start")
		}
		close(owner.release)
		select {
		case err := <-done:
			if err != nil {
				t.Fatal(err)
			}
		case <-time.After(3 * time.Second):
			t.Fatal("submission did not finish")
		}
		return
	}
	if scenario != "delivered" {
		attemptCtx, cancel := context.WithCancel(ctx)
		defer cancel()
		if scenario == "gate denied" {
			_, err = managed.SubmitPromptAndEnqueue(ctx, prompt, delivery, "autoAcceptEdits", nil, 5, 5000, notify, func(func()) error { return errors.New("enqueue stopped") })
		} else {
			_, err = managed.SubmitPromptAndNotify(attemptCtx, prompt, delivery, "autoAcceptEdits", 5, 5000, func() { notify(); cancel() })
		}
		if err == nil || !notified || len(owner.actions) != 0 {
			t.Fatalf("cancelled attempt: notified=%v calls=%v err=%v", notified, owner.actions, err)
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
		if err != nil || intent == nil || intent.State != "attempting" || intent.Phase != "prepared" || intent.Receipt != nil {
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
		if scenario == "stop" || scenario == "gate denied" {
			if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_prepared_stop BEFORE UPDATE ON go_stable_submission_intents WHEN NEW.phase='cancelled' BEGIN SELECT RAISE(ABORT,'stop failure'); END`); err != nil {
				t.Fatal(err)
			}
			_, err = replacement.Stop(ctx, "", "", 6, StopLabels{Stopped: "stopped", BeforeStart: "not started"}, func() (string, error) { return "00000000-0000-4000-8000-000000000012", nil })
			if err == nil {
				t.Fatal("expected intent cancellation failure")
			}
			visible, getErr := replacementLive.Get(cols.ID)
			intent, loadErr := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
			if getErr != nil || loadErr != nil || intent == nil || intent.Phase != "prepared" || !strings.Contains(string(visible["turns"]), `"status":"running"`) {
				t.Fatalf("failed stop did not roll back: intent=%+v err=%v load=%v", intent, getErr, loadErr)
			}
			if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_prepared_stop`); err != nil {
				t.Fatal(err)
			}
			_, err = replacement.Stop(ctx, "", "", 6, StopLabels{Stopped: "stopped", BeforeStart: "not started"}, func() (string, error) { return "00000000-0000-4000-8000-000000000012", nil })
			if err != nil {
				t.Fatal(err)
			}
			intent, err = LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
			if err != nil || intent == nil || intent.Phase != "cancelled" || stableIntentAmbiguous(*intent) {
				t.Fatalf("prepared stop: %+v %v", intent, err)
			}
			if _, err = replacement.ResumePreparedPrompt(ctx, delivery.SubmitCommandID, func(SubmittedPrompt) { t.Fatal("cancelled prompt republished") }); err == nil || len(owner.actions) != 0 {
				t.Fatal("cancelled prompt dispatched")
			}
			return
		}
		if scenario == "mode changed" {
			snapshot, oldColumns, err := replacementLive.BeginSessionUpdate(ctx, cols.ID)
			if err != nil {
				t.Fatal(err)
			}
			changed := cloneSession(snapshot)
			changed["runtime_mode"] = json.RawMessage(`"ask"`)
			newColumns, err := TaskMetadataColumns(oldColumns, changed)
			if err != nil {
				t.Fatal(err)
			}
			if err = replacementLive.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: changed, Columns: newColumns}}); err != nil {
				t.Fatal(err)
			}
			if _, err = replacement.ResumePreparedPrompt(ctx, delivery.SubmitCommandID, func(SubmittedPrompt) { t.Fatal("mode-changed prompt republished") }); err == nil || len(owner.actions) != 0 {
				t.Fatal("mode-changed prompt dispatched")
			}
			return
		}
		if scenario == "uncertain" {
			owner.fail = true
		}
		republished := false
		receipt, err := replacement.ResumePreparedPrompt(ctx, delivery.SubmitCommandID, func(saved SubmittedPrompt) {
			if scenario == "stop during notification" {
				if err := replacementLive.RecordUserStop(ctx, cols.ID, 6, StopLabels{Stopped: "stopped", BeforeStart: "not started"}, func() (string, error) { return "00000000-0000-4000-8000-000000000012", nil }); err != nil {
					t.Fatal(err)
				}
			}
			if saved.Message != prompt.Message || saved.MessageID != prompt.MessageID || saved.TurnID != prompt.TurnID {
				t.Fatalf("wrong recovered event: %+v", saved)
			}
			republished = true
		})
		if !republished {
			t.Fatal("prepared prompt not republished")
		}
		intent, loadErr := LoadStableSubmissionIntent(ctx, conn, cols.ID, delivery.SubmitCommandID)
		if scenario == "stop during notification" {
			if err == nil || loadErr != nil || intent == nil || intent.Phase != "cancelled" || len(owner.actions) != 0 {
				t.Fatalf("concurrent stop dispatched: intent=%+v calls=%v err=%v load=%v", intent, owner.actions, err, loadErr)
			}
			return
		}
		if loadErr != nil || intent == nil || intent.Phase != "attempting" {
			t.Fatalf("attempt was not fenced: %+v %v", intent, loadErr)
		}
		if scenario == "uncertain" {
			if err == nil || len(owner.actions) != 1 || !stableIntentAmbiguous(*intent) {
				t.Fatalf("uncertain resume: actions=%v err=%v", owner.actions, err)
			}
			return
		}
		if err != nil || len(owner.actions) != 2 || string(receipt.Disposition) != `{"state":"providerAccepted"}` {
			t.Fatalf("prepared resume: actions=%v err=%v", owner.actions, err)
		}
		if _, err = replacement.ResumePreparedPrompt(ctx, delivery.SubmitCommandID, func(SubmittedPrompt) { t.Fatal("delivered prompt republished") }); err == nil {
			t.Fatal("delivered prompt resumed twice")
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

func TestPromptConfigurationRequiresExactCurrentOptions(t *testing.T) {
	snapshot := map[string]json.RawMessage{"provider": json.RawMessage(`"codex"`), "runtime_mode": json.RawMessage(`"ask"`), "model": json.RawMessage(`"chosen"`), "service_tier": json.RawMessage(`""`)}
	for _, tc := range []struct {
		name, raw string
		ok        bool
	}{
		{"same", `{"provider":"codex","options":{"mode":"ask","model":"chosen","serviceTier":""}}`, true},
		{"different provider", `{"provider":"devin","options":{"mode":"ask","model":"chosen","serviceTier":""}}`, false},
		{"different mode", `{"provider":"codex","options":{"mode":"fullAccess","model":"chosen","serviceTier":""}}`, false},
		{"empty differs from null", `{"provider":"codex","options":{"mode":"ask","model":"chosen"}}`, false},
		{"duplicate field", `{"provider":"codex","provider":"devin","options":{"mode":"ask"}}`, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			err := matchStablePromptConfiguration(snapshot, json.RawMessage(tc.raw), false)
			if (err == nil) != tc.ok {
				t.Fatalf("match=%v err=%v", tc.ok, err)
			}
		})
	}
}
