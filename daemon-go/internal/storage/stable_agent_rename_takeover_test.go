package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"sync"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/renamecard"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestPreparedAgentRenameTakeoverRequiresExactEvidence(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const task = "10000000-0000-4000-8000-000000000001"
	const sessionID = "10000000-0000-4000-8000-000000000002"
	const requestID = "10000000-0000-4000-8000-000000000003"
	const grant = "10000000-0000-4000-8000-000000000004"
	const instance = "10000000-0000-4000-8000-000000000005"
	const runtime = "10000000-0000-4000-8000-000000000006"
	const card = "agent-rename-10000000-0000-4000-8000-000000000007"
	row := StableLink{SessionID: task, Namespace: "test", RuntimeSessionID: sessionID, RuntimeInstance: instance, Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
		t.Fatal(err)
	}
	session := runtimeipc.SessionRef{SessionID: sessionID, Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: requestID, Session: session, GrantID: grant, Class: "cli", Subject: json.RawMessage(`{"type":"agentRenameSelf","title":"new"}`), DeadlineMS: 10000}
	if ok, out := reserveStableIngress(ctx, db, task, session, request, 1, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, "test", instance, "7"); !ok {
		t.Fatalf("reserve: %s", out)
	}
	payload, err := renamecard.Encode(card, "new", "old")
	if err != nil {
		t.Fatal(err)
	}
	request.DeferredExecution, request.DeferredOwnerEpoch = true, 7
	authority := runtimeipc.IngressAuthority{Request: request, Namespace: "test", Instance: instance, Epoch: 7}
	if err = prepareStableAgentRenameCard(ctx, db, row, authority, card, payload); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_rename_route_claim BEFORE UPDATE ON go_stable_daemon_routes WHEN NEW.controller_epoch='8' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = claimStableDaemonRouteEpoch(ctx, conn, "test", instance, 8); err == nil {
		t.Fatal("failed route claim was accepted")
	}
	var markerTable bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_rename_route_claims')`).Scan(&markerTable); err != nil || markerTable {
		t.Fatalf("failed route claim left evidence: %v %v", markerTable, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_rename_route_claim`); err != nil {
		t.Fatal(err)
	}
	if count, err := claimStableDaemonRouteEpoch(ctx, conn, "test", instance, 8); err != nil || count != 1 {
		t.Fatalf("route claim: %d %v", count, err)
	}
	grantActive, expiry := true, uint64(20000)
	observed := &runtimeipc.InspectedIngress{Request: request, Forwarded: true, Disposition: json.RawMessage(`{"state":"forwarded"}`), GrantAuthorized: &grantActive, GrantExpiresAtMS: &expiry}
	for _, tc := range []struct{ change, restore string }{
		{`UPDATE go_stable_rename_route_claims SET prior_epoch='6'`, `UPDATE go_stable_rename_route_claims SET prior_epoch='7'`},
		{`UPDATE go_stable_rename_route_claims SET claimed_epoch='9'`, `UPDATE go_stable_rename_route_claims SET claimed_epoch='8'`},
		{`UPDATE go_stable_rename_route_claims SET prior_runtime_id='invalid'`, `UPDATE go_stable_rename_route_claims SET prior_runtime_id='` + runtime + `'`},
	} {
		if _, err = conn.ExecContext(ctx, tc.change); err != nil {
			t.Fatal(err)
		}
		if got, err := takeoverPreparedAgentRename(ctx, db, task, "test", instance, runtime, observed, 8, 1); err != nil || got != nil {
			t.Fatalf("invalid route claim accepted: %+v %v", got, err)
		}
		if _, err = conn.ExecContext(ctx, tc.restore); err != nil {
			t.Fatal(err)
		}
	}
	for _, tc := range []struct {
		namespace, instance, runtime string
		epoch, now                   uint64
	}{
		{"foreign", instance, runtime, 8, 1},
		{"test", "10000000-0000-4000-8000-000000000009", runtime, 8, 1},
		{"test", instance, "10000000-0000-4000-8000-000000000009", 8, 1},
		{"test", instance, runtime, 7, 1},
		{"test", instance, runtime, 9, 1},
		{"test", instance, runtime, 8, 10000},
	} {
		if got, err := takeoverPreparedAgentRename(ctx, db, task, tc.namespace, tc.instance, tc.runtime, observed, tc.epoch, tc.now); err != nil || got != nil {
			t.Fatalf("foreign or expired owner claimed: %+v %v", got, err)
		}
	}
	for _, mutate := range []func(*runtimeipc.InspectedIngress){
		func(i *runtimeipc.InspectedIngress) { i.GrantAuthorized = nil },
		func(i *runtimeipc.InspectedIngress) { active := false; i.GrantAuthorized = &active },
		func(i *runtimeipc.InspectedIngress) { expired := uint64(1); i.GrantExpiresAtMS = &expired },
		func(i *runtimeipc.InspectedIngress) { i.Request.GrantID = "10000000-0000-4000-8000-000000000008" },
		func(i *runtimeipc.InspectedIngress) {
			i.Request.Subject = json.RawMessage(`{"type":"agentRenameSelf","title":"other"}`)
		},
		func(i *runtimeipc.InspectedIngress) { i.Disposition = json.RawMessage(`{"state":"uncertain"}`) },
	} {
		candidate := *observed
		mutate(&candidate)
		if got, err := takeoverPreparedAgentRename(ctx, db, task, "test", instance, runtime, &candidate, 8, 1); err != nil || got != nil {
			t.Fatalf("invalid host evidence claimed: %+v %v", got, err)
		}
	}
	tampered := strings.Replace(string(payload), `"allow":false`, `"allow":true`, 1)
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_rename_cards SET payload_json=? WHERE request_id=?`, tampered, requestID); err != nil {
		t.Fatal(err)
	}
	if got, err := takeoverPreparedAgentRename(ctx, db, task, "test", instance, runtime, observed, 8, 1); err != nil || got != nil {
		t.Fatalf("tampered card claimed: %+v %v", got, err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_rename_cards SET payload_json=? WHERE request_id=?`, string(payload), requestID); err != nil {
		t.Fatal(err)
	}
	if err = ensureStableRenameIntentSchema(ctx, conn); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		option  string
		applied int
		valid   bool
	}{{"once", 0, true}, {"always", 0, true}, {"deny", 0, true}, {"once", 1, true}, {"deny", 1, false}, {"unexpected", 0, false}, {"once", 2, false}} {
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_rename_intents(request_id,task_id,card_id,option_id,applied) VALUES(?,?,?,?,?)`, requestID, task, card, tc.option, tc.applied); err != nil {
			t.Fatal(err)
		}
		got, err := takeoverPreparedAgentRename(ctx, db, task, "test", instance, runtime, observed, 8, 1)
		if err != nil || (got != nil) != tc.valid {
			t.Fatalf("intent %s/%d: %+v %v", tc.option, tc.applied, got, err)
		}
		if got != nil && (got.option != tc.option || got.applied != (tc.applied == 1)) {
			t.Fatalf("intent changed: %+v", got)
		}
		if _, err = conn.ExecContext(ctx, `UPDATE go_stable_ask_owners SET epoch='7' WHERE request_id=?`, requestID); err != nil {
			t.Fatal(err)
		}
		if got != nil {
			if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_rename_route_claims VALUES (?,?,?,?,?,?,?,?,?)`, requestID, task, "test", instance, sessionID, 1, runtime, "7", "8"); err != nil {
				t.Fatal(err)
			}
		}
		if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_rename_intents WHERE request_id=?`, requestID); err != nil {
			t.Fatal(err)
		}
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER rename_claim_side_effect AFTER UPDATE ON go_stable_ask_owners BEGIN UPDATE go_stable_rename_cards SET payload_json=payload_json WHERE request_id=NEW.request_id; END`); err != nil {
		t.Fatal(err)
	}
	if got, err := takeoverPreparedAgentRename(ctx, db, task, "test", instance, runtime, observed, 8, 1); err == nil || got != nil {
		t.Fatalf("claim side effect accepted: %+v %v", got, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER rename_claim_side_effect`); err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	claims := make(chan *recoveredAgentRename, 2)
	for range 2 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			got, err := takeoverPreparedAgentRename(ctx, db, task, "test", instance, runtime, observed, 8, 1)
			if err != nil {
				t.Error(err)
			}
			claims <- got
		}()
	}
	wg.Wait()
	close(claims)
	winners := 0
	for got := range claims {
		if got != nil {
			winners++
			if got.card != card || string(got.payload) != string(payload) || got.option != "" {
				t.Fatalf("recovered card: %+v", got)
			}
		}
	}
	if winners != 1 {
		t.Fatalf("takeover winners: %d", winners)
	}
	authority.Epoch = 8
	authority.Request.DeferredOwnerEpoch = 8
	for _, tc := range []struct {
		option  string
		applied int
		attempt string
		valid   bool
	}{
		{"once", 0, `{"outcome":"completed","result":{"type":"ack"}}`, false},
		{"once", 1, `{"outcome":"completed","result":{"type":"ack"}}`, true},
		{"always", 1, `{"outcome":"completed","result":{"type":"ack"}}`, true},
		{"deny", 0, `{"outcome":"failed","error":"untrusted"}`, true},
		{"deny", 1, `{"outcome":"failed","error":"untrusted"}`, false},
		{"once", 1, `{"outcome":"failed","error":"untrusted"}`, false},
		{"deny", 0, `{"outcome":"completed","result":{"type":"ack"}}`, false},
	} {
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_rename_intents(request_id,task_id,card_id,option_id,applied) VALUES(?,?,?,?,?)`, requestID, task, card, tc.option, tc.applied); err != nil {
			t.Fatal(err)
		}
		outcome, err := validateRecoveredRenameOutcome(ctx, conn, task, authority, json.RawMessage(tc.attempt))
		if (err == nil) != tc.valid {
			t.Fatalf("receipt for %s/%d: %s, %v", tc.option, tc.applied, outcome, err)
		}
		if tc.valid && tc.option == "deny" && (strings.Contains(string(outcome), "untrusted") || !strings.Contains(string(outcome), "declined")) {
			t.Fatalf("denial was not reconstructed from authenticated intent: %s", outcome)
		}
		if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_rename_intents WHERE request_id=?`, requestID); err != nil {
			t.Fatal(err)
		}
	}
	for _, tc := range []struct {
		option  string
		applied int
		outcome string
		settled bool
	}{
		{"once", 0, string(stableIngressPending), false},
		{"once", 1, string(stableIngressPending), false},
		{"once", 0, `{"outcome":"completed","result":{"type":"ack"}}`, false},
		{"once", 1, `{"outcome":"completed","result":{"type":"ack"}}`, true},
		{"deny", 0, string(ingressOutcome("failed", `the rename to "new" was declined`)), true},
		{"deny", 0, string(ingressOutcome("failed", "other error")), false},
	} {
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_rename_intents(request_id,task_id,card_id,option_id,applied) VALUES(?,?,?,?,?)`, requestID, task, card, tc.option, tc.applied); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome=? WHERE request_id=?`, tc.outcome, requestID); err != nil {
			t.Fatal(err)
		}
		got, err := completedStableAgentRename(ctx, conn, row, card)
		if err != nil || got != tc.settled {
			t.Fatalf("reconnect settlement %s/%d/%s: %v, %v", tc.option, tc.applied, tc.outcome, got, err)
		}
		if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_rename_intents WHERE request_id=?`, requestID); err != nil {
			t.Fatal(err)
		}
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_rename_intents(request_id,task_id,card_id,option_id,applied) VALUES(?,?,?,?,1)`, requestID, task, card, "once"); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome=? WHERE request_id=?`, `{"outcome":"completed","result":{"type":"ack"}}`, requestID); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct{ change, restore string }{
		{`UPDATE go_stable_rename_cards SET payload_json='null'`, `UPDATE go_stable_rename_cards SET payload_json=?`},
		{`UPDATE go_stable_ask_admissions SET subject_json='null'`, `UPDATE go_stable_ask_admissions SET subject_json=?`},
	} {
		if _, err = conn.ExecContext(ctx, tc.change); err != nil {
			t.Fatal(err)
		}
		if settled, err := completedStableAgentRename(ctx, conn, row, card); err != nil || settled {
			t.Fatalf("redacted evidence settled a card: %v %v", settled, err)
		}
		restore := string(payload)
		if strings.Contains(tc.restore, "subject_json") {
			restore = string(request.Subject)
		}
		if _, err = conn.ExecContext(ctx, tc.restore, restore); err != nil {
			t.Fatal(err)
		}
	}
}
