package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestStableConfigurationLegacyAcceptanceReopens(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_config_intents (command_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, revision INTEGER NOT NULL, action_json TEXT NOT NULL, receipt_json TEXT, resolved INTEGER NOT NULL DEFAULT 0, UNIQUE(runtime_instance,runtime_session_id,generation,revision))`); err != nil {
		t.Fatal(err)
	}
	const task = "00000000-0000-4000-8000-000000000001"
	accepted := `{"commandId":"accepted","disposition":{"state":"providerAccepted"}}`
	rejected := `{"commandId":"rejected","disposition":{"state":"rejected","code":"unsupported","detail":"no"}}`
	for i, row := range []struct{ command, receipt string }{{"accepted", accepted}, {"rejected", rejected}} {
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_config_intents VALUES (?,?,'instance','session',1,?,'{}',?,1)`, row.command, task, i+1, row.receipt); err != nil {
			t.Fatal(err)
		}
	}
	if err := ensureStableConfigIntentSchema(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if err := reopenUnverifiedStableConfigs(ctx, conn, task); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		command  string
		resolved int
	}{{"accepted", 0}, {"rejected", 1}} {
		var got int
		if err := conn.QueryRowContext(ctx, `SELECT resolved FROM go_stable_config_intents WHERE command_id=?`, tc.command).Scan(&got); err != nil || got != tc.resolved {
			t.Fatalf("%s resolved=%d err=%v", tc.command, got, err)
		}
	}
}

func TestStableConfigurationIntentsFenceUncertainDelivery(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeInstance: "00000000-0000-4000-8000-000000000002", RuntimeSessionID: "00000000-0000-4000-8000-000000000003", Generation: 1}
	command := "00000000-0000-4000-8000-000000000004"
	action := json.RawMessage(`{"op":"reconfigure","revision":1,"target":{"provider":"codex","model":"new","options":null}}`)
	if err := insertStableConfigIntent(ctx, conn, row, command, 1, action); err != nil {
		t.Fatal(err)
	}
	if err := ensureNoAmbiguousStableIntents(ctx, conn, row.SessionID, &row); err == nil {
		t.Fatal("unrecorded reconfiguration did not fence prompts")
	}
	if err := insertStableConfigIntent(ctx, conn, row, "00000000-0000-4000-8000-000000000005", 1, action); err == nil {
		t.Fatal("configuration revision was reused")
	}
	for _, payload := range []string{`{"state":"rejected"}`, `{"state":"rejected","code":"unsupported","detail":null}`, `{"state":"terminal"}`, `{"state":"providerAccepted","state":"terminal"}`} {
		if _, err := recordStableConfigReceipt(ctx, conn, row.SessionID, runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(payload)}); err == nil {
			t.Fatalf("malformed receipt accepted: %s", payload)
		}
	}
	resolved, err := recordStableConfigReceipt(ctx, conn, row.SessionID, runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(`{"state":"uncertain","reason":"acceptanceUnknown"}`)})
	if err != nil || resolved {
		t.Fatalf("uncertain receipt: resolved=%v err=%v", resolved, err)
	}
	if err = ensureNoAmbiguousStableIntents(ctx, conn, row.SessionID, &row); err == nil {
		t.Fatal("uncertain configuration did not fence prompts")
	}
	model := "new"
	pending, err := stablePendingConfiguration(ctx, conn, row, "codex", StableSessionOptions{Model: &model})
	if err != nil || pending == nil || pending.commandID != command || pending.revision != 1 {
		t.Fatalf("matching pending intent: %+v %v", pending, err)
	}
	otherModel := "other"
	if _, err = stablePendingConfiguration(ctx, conn, row, "codex", StableSessionOptions{Model: &otherModel}); err == nil {
		t.Fatal("different target bypassed pending intent")
	}
	foreign := row
	foreign.RuntimeSessionID = "00000000-0000-4000-8000-000000000099"
	if _, err = stablePendingConfiguration(ctx, conn, foreign, "codex", StableSessionOptions{Model: &model}); err == nil {
		t.Fatal("foreign owner reused pending intent")
	}
	resolved, err = recordStableConfigReceipt(ctx, conn, row.SessionID, runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(`{"state":"providerAccepted"}`)})
	if err != nil || resolved {
		t.Fatalf("accepted receipt: resolved=%v err=%v", resolved, err)
	}
	if err = ensureNoAmbiguousStableIntents(ctx, conn, row.SessionID, &row); err != nil {
		t.Fatalf("same owner could not continue after acceptance: %v", err)
	}
	if err = ensureNoAmbiguousStableIntents(ctx, conn, row.SessionID, nil); err == nil {
		t.Fatal("accepted configuration permitted a replacement owner")
	}
	if err = ensureNoUnresolvedStableConfig(ctx, conn, row.SessionID); err == nil {
		t.Fatal("accepted configuration was resolved before activation")
	}
	submission := StableSubmission{MessageID: "00000000-0000-4000-8000-000000000010", ProductTurnID: "00000000-0000-4000-8000-000000000011", DeliveryID: "00000000-0000-4000-8000-000000000012", RuntimeTurnID: "00000000-0000-4000-8000-000000000013", PermitCommandID: "00000000-0000-4000-8000-000000000014", SubmitCommandID: command, Input: "test"}
	if err = insertStableSubmissionIntent(ctx, conn, row, submission); err == nil {
		t.Fatal("submission reused configuration command identity")
	}
	submission.SubmitCommandID = "00000000-0000-4000-8000-000000000015"
	if err = insertStableSubmissionIntent(ctx, conn, row, submission); err != nil {
		t.Fatal(err)
	}
	secondAction := json.RawMessage(`{"op":"reconfigure","revision":2,"target":{"provider":"codex","model":"new","options":null}}`)
	if err = insertStableConfigIntent(ctx, conn, row, submission.PermitCommandID, 2, secondAction); err == nil {
		t.Fatal("configuration reused submission command identity")
	}
}

func TestStableConfigurationActivationResolvesOnlyMatchingOwnerAndTarget(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", Namespace: "test", RuntimeInstance: "00000000-0000-4000-8000-000000000002", RuntimeSessionID: "00000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	command := "00000000-0000-4000-8000-000000000004"
	action := json.RawMessage(`{"op":"reconfigure","revision":2,"target":{"provider":"codex","model":"expected","options":null}}`)
	if err := insertStableConfigIntent(ctx, conn, row, command, 2, action); err != nil {
		t.Fatal(err)
	}
	if _, err := recordStableConfigReceipt(ctx, conn, row.SessionID, runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}); err != nil {
		t.Fatal(err)
	}
	if resolved, err := recordStableConfigReceipt(ctx, conn, row.SessionID, runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(`{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":7}`)}); err != nil || resolved {
		t.Fatalf("terminal receipt cleared fence before activation: resolved=%v err=%v", resolved, err)
	}
	for _, effective := range []string{`{"revision":1,"config":{"provider":"codex","model":"expected"}}`, `{"revision":2,"config":{"provider":"codex","model":"other"}}`} {
		if err := resolveActivatedStableConfigs(ctx, conn, row, "codex", stableInventoryRequests{Effective: json.RawMessage(effective)}); err != nil {
			t.Fatal(err)
		}
		if err := ensureNoUnresolvedStableConfig(ctx, conn, row.SessionID); err == nil {
			t.Fatal("unrelated activation cleared the configuration fence")
		}
	}
	changed := row
	changed.RuntimeSessionID = "00000000-0000-4000-8000-000000000005"
	if err := SaveStableLink(ctx, conn, changed); err != nil {
		t.Fatal(err)
	}
	opts := StableSessionOptions{Model: func() *string { v := "expected"; return &v }()}
	if err := resolveStableConfigActivation(ctx, conn, row, command, 2, "codex", opts); err == nil {
		t.Fatal("replaced owner resolved configuration")
	}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err := resolveActivatedStableConfigs(ctx, conn, row, "codex", stableInventoryRequests{Effective: json.RawMessage(`{"revision":2,"config":{"provider":"codex","model":"expected"}}`)}); err != nil {
		t.Fatal(err)
	}
	if err := ensureNoUnresolvedStableConfig(ctx, conn, row.SessionID); err == nil {
		t.Fatal("host activation cleared the fence before its event was replayed")
	}
	row.AppliedSeq = 7
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err := resolveActivatedStableConfigs(ctx, conn, row, "codex", stableInventoryRequests{Effective: json.RawMessage(`{"revision":2,"config":{"provider":"codex","model":"expected"}}`)}); err != nil {
		t.Fatal(err)
	}
	if err := ensureNoUnresolvedStableConfig(ctx, conn, row.SessionID); err != nil {
		t.Fatalf("matching activation did not clear fence: %v", err)
	}
	var verified int
	if err := conn.QueryRowContext(ctx, `SELECT activation_verified FROM go_stable_config_intents WHERE command_id=?`, command).Scan(&verified); err != nil || verified != 1 {
		t.Fatalf("checkpoint proof: verified=%d err=%v", verified, err)
	}
	if err := reopenUnverifiedStableConfigs(ctx, conn, row.SessionID); err != nil {
		t.Fatal(err)
	}
	if err := ensureNoUnresolvedStableConfig(ctx, conn, row.SessionID); err != nil {
		t.Fatalf("verified historical configuration was reopened: %v", err)
	}
}
