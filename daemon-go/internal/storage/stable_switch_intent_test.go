package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestPendingSwitchStopFencesReplacementAndKeepsOriginalIdentity(t *testing.T) {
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
	const command = "00000000-0000-4000-8000-000000000004"
	if err := insertSwitchStop(ctx, conn, row, command); err != nil {
		t.Fatal(err)
	}
	if err := insertSwitchStop(ctx, conn, row, "00000000-0000-4000-8000-000000000005"); err == nil {
		t.Fatal("replacement stop identity was accepted")
	}
	if err := ensureNoAmbiguousStableIntents(ctx, conn, row.SessionID, &row); err == nil {
		t.Fatal("pending stop did not fence provider work")
	}
	var stored string
	if err := conn.QueryRowContext(ctx, `SELECT command_id FROM go_stable_switch_stops WHERE task_id=?`, row.SessionID).Scan(&stored); err != nil || stored != command {
		t.Fatalf("stop identity changed: %q %v", stored, err)
	}
	wrong := row
	wrong.Generation++
	if err := deleteSwitchStop(ctx, conn, wrong, command); err == nil {
		t.Fatal("foreign owner cleared stop identity")
	}
	if err := ensureNoPendingSwitchStop(ctx, conn, row.SessionID); err == nil {
		t.Fatal("foreign clear released fence")
	}
	other := row
	other.SessionID = "00000000-0000-4000-8000-000000000011"
	submission := StableSubmission{SubmitCommandID: command, PermitCommandID: "00000000-0000-4000-8000-000000000012", MessageID: "00000000-0000-4000-8000-000000000013"}
	if err := insertStableSubmissionIntent(ctx, conn, other, submission); err == nil {
		t.Fatal("another task reused the stop command identity")
	}
	if err := insertStableConfigIntent(ctx, conn, other, command, 1, json.RawMessage(`{"op":"reconfigure","revision":1,"target":{"provider":"devin"}}`)); err == nil {
		t.Fatal("configuration reused the stop command identity")
	}
}

func TestAgentStopEvidenceIsAtomicWithStopIntent(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	proof := &agentRetirementEvidence{Root: "/private/runtime", Descriptor: "/private/agent/ingress.json", Evidence: runtimeipc.AgentIngressEvidence{Session: runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: 1}, ClaimID: "00000000-0000-4000-8000-000000000006", GrantID: "00000000-0000-4000-8000-000000000007"}}
	if _, err := conn.ExecContext(ctx, agentRetirementSchema); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TRIGGER fail_agent_proof BEFORE INSERT ON go_stable_agent_retirements BEGIN SELECT RAISE(FAIL,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	const command = "00000000-0000-4000-8000-000000000004"
	if err := insertSwitchStop(ctx, conn, row, command, proof); err == nil {
		t.Fatal("failed evidence insert accepted")
	}
	if err := ensureNoPendingSwitchStop(ctx, conn, row.SessionID); err != nil {
		t.Fatal("failed transaction retained stop")
	}
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER fail_agent_proof`); err != nil {
		t.Fatal(err)
	}
	if err := insertSwitchStop(ctx, conn, row, command, proof); err != nil {
		t.Fatal(err)
	}
	if _, err := loadAgentRetirement(ctx, conn, row.SessionID, "00000000-0000-4000-8000-000000000005"); err == nil {
		t.Fatal("foreign stop identity accepted")
	}
	if restored, err := loadAgentRetirement(ctx, conn, row.SessionID, command); err != nil || restored == nil || *restored != *proof {
		t.Fatal("stop evidence did not survive")
	}
}

func TestCompletedStopRequiresMatchingValidReceipt(t *testing.T) {
	const id = "00000000-0000-4000-8000-000000000004"
	for _, tc := range []struct {
		body  string
		valid bool
	}{
		{`{"state":"terminal","outcome":{"kind":"completed"}}`, true},
		{`{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":3}`, true},
		{`{"state":"terminal","outcome":{"kind":"completed"},"eventSequence":false}`, false},
		{`{"state":"terminal","outcome":{"kind":"refused"}}`, false},
		{`{"state":"uncertain","outcome":{"kind":"completed"}}`, false},
		{`{"state":"terminal","state":"rejected","outcome":{"kind":"completed"}}`, false},
	} {
		r := &runtimeipc.CommandReceipt{CommandID: id, Disposition: json.RawMessage(tc.body)}
		if switchStopCompleted(r, id) != tc.valid {
			t.Fatalf("receipt %s", tc.body)
		}
		r.CommandID = "00000000-0000-4000-8000-000000000005"
		if switchStopCompleted(r, id) {
			t.Fatal("accepted foreign command")
		}
	}
}

func TestSwitchStopRecoveryRequiresDefinitiveRefusalAndOriginalOwner(t *testing.T) {
	const command = "00000000-0000-4000-8000-000000000004"
	for _, tc := range []struct {
		body     string
		accepted bool
	}{
		{`{"state":"rejected","code":"invalidAction","detail":"no"}`, true},
		{`{"state":"terminal","outcome":{"kind":"refused"}}`, false},
		{`{"state":"terminal","outcome":{"kind":"completed"}}`, false},
		{`{"state":"uncertain","stage":"outcomeUnknown"}`, false},
		{`{"state":"rejected","code":"invalidAction"}`, false},
		{`{"state":"terminal","outcome":{"kind":"refused"},"eventSequence":false}`, false},
	} {
		receipt := &runtimeipc.CommandReceipt{CommandID: command, Disposition: json.RawMessage(tc.body)}
		if got := switchStopDefinitivelyRefused(receipt, command); got != tc.accepted {
			t.Fatalf("%s: %v", tc.body, got)
		}
		receipt.CommandID = "00000000-0000-4000-8000-000000000099"
		if switchStopDefinitivelyRefused(receipt, command) {
			t.Fatal("foreign receipt accepted")
		}
	}
	if switchStopDefinitivelyRefused(nil, command) {
		t.Fatal("missing receipt accepted")
	}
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
	if err := insertSwitchStop(ctx, conn, row, command); err != nil {
		t.Fatal(err)
	}
	intent, err := loadSwitchStop(ctx, conn, row.SessionID)
	if err != nil || intent == nil || intent.Command != command {
		t.Fatalf("intent=%+v err=%v", intent, err)
	}
	replacement := row
	replacement.Generation++
	if err = SaveStableLink(ctx, conn, replacement); err != nil {
		t.Fatal(err)
	}
	if err = clearRefusedSwitchStop(ctx, conn, row, *intent); err == nil {
		t.Fatal("stale owner cleared stop")
	}
	if err = ensureNoPendingSwitchStop(ctx, conn, row.SessionID); err == nil {
		t.Fatal("stale owner removed stop fence")
	}
	if err = SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err = clearRefusedSwitchStop(ctx, conn, row, *intent); err != nil {
		t.Fatal(err)
	}
	if err = ensureNoPendingSwitchStop(ctx, conn, row.SessionID); err != nil {
		t.Fatal(err)
	}
}
