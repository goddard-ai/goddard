package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestAgentSteerIntentFencesDispatchAndRedactsDeletedTasks(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	intent := agentSteerIntent{
		Request: runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000001", Session: runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000002", Generation: 1}, GrantID: "10000000-0000-4000-8000-000000000003", Class: "cli", Subject: json.RawMessage(`{"type":"agentPrompt","taskId":"10000000-0000-4000-8000-000000000004","prompt":"private prompt","delivery":"steer"}`), DeadlineMS: 2000},
		Source:  "10000000-0000-4000-8000-000000000005", Target: "10000000-0000-4000-8000-000000000004", Namespace: "test", Instance: "10000000-0000-4000-8000-000000000006", TargetSession: runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000007", Generation: 2}, Command: "10000000-0000-4000-8000-000000000008", Delivery: "10000000-0000-4000-8000-000000000009", Turn: "10000000-0000-4000-8000-000000000010", Input: "sender envelope\n\nprivate prompt", Epoch: 7,
	}
	begin := func() {
		t.Helper()
		if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			t.Fatal(err)
		}
	}
	end := func(q string) {
		t.Helper()
		if _, err := conn.ExecContext(ctx, q); err != nil {
			t.Fatal(err)
		}
	}
	begin()
	if err := insertAgentSteerIntent(ctx, conn, intent); err != nil {
		t.Fatal(err)
	}
	end("ROLLBACK")
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_intents')`).Scan(&exists); err != nil || exists {
		t.Fatalf("rolled-back intent persisted: %v %v", exists, err)
	}
	begin()
	if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_config_intents(command_id TEXT PRIMARY KEY)`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_config_intents VALUES(?)`, intent.Command); err != nil {
		t.Fatal(err)
	}
	if err := insertAgentSteerIntent(ctx, conn, intent); err == nil {
		t.Fatal("a configuration command identity was reused")
	}
	end("ROLLBACK")
	begin()
	if err := insertAgentSteerIntent(ctx, conn, intent); err != nil {
		t.Fatal(err)
	}
	end("COMMIT")
	intent.ProductTurn = "10000000-0000-4000-8000-000000000014"
	checkSwitchFence := func() {
		t.Helper()
		for _, task := range []string{intent.Source, intent.Target} {
			if err := ensureSwitchCanRetireIntents(ctx, conn, task, nil); err == nil {
				t.Fatalf("provider switch accepted unresolved steer for %s", task)
			}
		}
		if err := ensureSwitchCanRetireIntents(ctx, conn, "10000000-0000-4000-8000-000000000099", nil); err != nil {
			t.Fatalf("unrelated provider switch was blocked: %v", err)
		}
	}
	checkSwitchFence()
	if err := validateDeferredCancelCommand(ctx, conn, StableSubmission{}, intent.Command); err == nil {
		t.Fatal("cancel reused a steer command identity")
	}
	begin()
	if err := insertStableSubmissionIntentPhase(ctx, conn, StableLink{}, StableSubmission{SubmitCommandID: intent.Command, PermitCommandID: "10000000-0000-4000-8000-000000000015"}, "prepared"); err == nil {
		t.Fatal("submission reused a steer command identity")
	}
	end("ROLLBACK")
	begin()
	if err := insertStableConfigIntent(ctx, conn, StableLink{}, intent.Command, 1, json.RawMessage(`{"op":"reconfigure","revision":1,"target":{}}`)); err == nil {
		t.Fatal("configuration reused a steer command identity")
	}
	end("ROLLBACK")
	if err := insertSwitchStop(ctx, conn, StableLink{}, intent.Command); err == nil {
		t.Fatal("provider stop reused a steer command identity")
	}
	for name, mutate := range map[string]func(*agentSteerIntent){
		"input": func(i *agentSteerIntent) { i.Input += " changed" },
		"turn":  func(i *agentSteerIntent) { i.Turn = "10000000-0000-4000-8000-000000000011" },
		"epoch": func(i *agentSteerIntent) { i.Epoch++ },
		"grant": func(i *agentSteerIntent) { i.Request.GrantID = "10000000-0000-4000-8000-000000000012" },
		"subject": func(i *agentSteerIntent) {
			i.Request.Subject = json.RawMessage(`{"type":"agentPrompt","prompt":"different"}`)
		},
	} {
		changed := intent
		mutate(&changed)
		begin()
		if err := beginAgentSteerAttempt(ctx, conn, changed); err == nil {
			t.Fatalf("%s change accepted", name)
		}
		end("ROLLBACK")
	}
	begin()
	if err := beginAgentSteerAttempt(ctx, conn, intent); err != nil {
		t.Fatal(err)
	}
	end("COMMIT")
	checkSwitchFence()
	begin()
	if err := beginAgentSteerAttempt(ctx, conn, intent); err == nil {
		t.Fatal("attempted steer could be sent twice")
	}
	end("ROLLBACK")
	wrong := runtimeipc.CommandReceipt{CommandID: "10000000-0000-4000-8000-000000000013", Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}
	begin()
	if err := recordAgentSteerReceipt(ctx, conn, intent, wrong); err == nil {
		t.Fatal("foreign receipt accepted")
	}
	end("ROLLBACK")
	for _, disposition := range []string{`{"state":"rejected"}`, `{"state":"uncertain","stage":"bad","detail":"lost"}`, `{"state":"terminal","outcome":{"kind":"completed"}}`, `{"state":"dispatchPending"}`} {
		begin()
		if err := recordAgentSteerReceipt(ctx, conn, intent, runtimeipc.CommandReceipt{CommandID: intent.Command, Disposition: json.RawMessage(disposition)}); err == nil {
			t.Fatalf("invalid receipt accepted: %s", disposition)
		}
		end("ROLLBACK")
	}
	changed := intent
	changed.Input += " changed"
	receipt := runtimeipc.CommandReceipt{CommandID: intent.Command, Disposition: json.RawMessage(`{"state":"uncertain","stage":"acceptanceUnknown","detail":"lost"}`)}
	begin()
	if err := recordAgentSteerReceipt(ctx, conn, changed, receipt); err == nil {
		t.Fatal("receipt accepted changed input")
	}
	end("ROLLBACK")
	begin()
	if err := recordAgentSteerReceipt(ctx, conn, intent, receipt); err != nil {
		t.Fatal(err)
	}
	end("COMMIT")
	checkSwitchFence()
	begin()
	if err := recordAgentSteerReceipt(ctx, conn, intent, receipt); err == nil {
		t.Fatal("receipt was overwritten")
	}
	if err := deleteStoredSessionRows(ctx, conn, intent.Target); err != nil {
		t.Fatal(err)
	}
	end("COMMIT")
	var phase, subject, action string
	var savedReceipt *string
	if err := conn.QueryRowContext(ctx, `SELECT phase,subject_json,action_json,receipt_json FROM go_stable_agent_steer_intents WHERE request_id=?`, intent.Request.RequestID).Scan(&phase, &subject, &action, &savedReceipt); err != nil {
		t.Fatal(err)
	}
	if phase != "redacted" || subject != "null" || action != "null" || savedReceipt != nil || strings.Contains(subject+action, "private prompt") {
		t.Fatal("deleted task retained steer content")
	}
	if collision, err := agentSteerCommandExists(ctx, conn, intent.Command, intent.Command); err != nil || !collision {
		t.Fatalf("redaction lost command tombstone: %v %v", collision, err)
	}
	if err := ensureSwitchCanRetireIntents(ctx, conn, intent.Source, nil); err != nil {
		t.Fatalf("redacted steer blocked provider switch: %v", err)
	}
}

func TestAgentSteerSchemaKeepsLegacyAttemptUnresolved(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	legacy := strings.Replace(agentSteerIntentSchema, "product_turn_id TEXT, ", "", 1)
	if legacy == agentSteerIntentSchema {
		t.Fatal("legacy schema fixture did not change")
	}
	if _, err := conn.ExecContext(ctx, legacy); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_intents VALUES('r','c','d','s','t','n','i','ss',1,'g','cli','private', '9','ts',1,'turn','action','7','attempting',NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err := ensureAgentSteerIntentSchema(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	var phase, action string
	var product *string
	if err := conn.QueryRowContext(ctx, `SELECT phase,action_json,product_turn_id FROM go_stable_agent_steer_intents WHERE request_id='r'`).Scan(&phase, &action, &product); err != nil || phase != "attempting" || action != "action" || product != nil {
		t.Fatalf("legacy attempt changed: %s %s %v", phase, action, err)
	}
}

func TestSteerDeliveryState(t *testing.T) {
	for _, tc := range []struct{ raw, want string }{
		{`{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":42}`, "providerAccepted"},
		{`{"state":"terminal","outcome":{"kind":"cancelled"},"eventSequence":11}`, "providerAccepted"},
		{`{"state":"terminal","outcome":{"kind":"cancelled"},"eventSequence":null}`, ""},
		{`{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":0}`, ""},
		{`{"state":"terminal","outcome":{"kind":"interrupted"},"eventSequence":5}`, ""},
		{`{"state":"terminal","outcome":{"kind":"refused"},"eventSequence":4}`, ""},
		{`{"state":"rejected","code":"stale","detail":"retry window expired"}`, ""},
		{`{"state":"rejected","code":"invalidAction","detail":"turn closed"}`, "rejected"},
		{`{"state":"uncertain","stage":"acceptanceUnknown","detail":"lost reply"}`, ""},
	} {
		if got := steerDeliveryState(json.RawMessage(tc.raw)); got != tc.want {
			t.Errorf("%s: got %q want %q", tc.raw, got, tc.want)
		}
	}
}
