package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"sync"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestPreparedAgentAskTakeoverFencesOldOwner(t *testing.T) {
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
	const turn = "10000000-0000-4000-8000-000000000006"
	const card = "agent-ask-10000000-0000-4000-8000-000000000007"
	session := runtimeipc.SessionRef{SessionID: sessionID, Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: requestID, Session: session, GrantID: grant, Class: "cli", Subject: json.RawMessage(`{"type":"agentAsk","questions":[]}`), DeadlineMS: 10000}
	if err := SaveStableLink(ctx, conn, StableLink{SessionID: task, Namespace: "test", RuntimeSessionID: sessionID, RuntimeInstance: instance, Generation: 1, Status: "live"}); err != nil {
		t.Fatal(err)
	}
	if ok, out := reserveStableIngress(ctx, db, task, session, request, 1, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, "test", instance, "7"); !ok {
		t.Fatalf("reserve: %s", out)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_ask_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, turn_id TEXT NOT NULL, card_id TEXT NOT NULL UNIQUE, questions_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_ask_cards VALUES(?,?,?,?,?,?,?,?)`, requestID, task, instance, sessionID, 1, turn, card, `[{"question":"hello"}]`); err != nil {
		t.Fatal(err)
	}
	grantActive, grantExpiry := true, uint64(20000)
	observed := &runtimeipc.InspectedIngress{Request: request, Forwarded: true, Disposition: json.RawMessage(`{"state":"forwarded"}`), GrantAuthorized: &grantActive, GrantExpiresAtMS: &grantExpiry}
	for _, tc := range []struct {
		name       string
		alter      func(*runtimeipc.InspectedIngress)
		targetTurn string
		epoch, now uint64
	}{
		{"same epoch", func(*runtimeipc.InspectedIngress) {}, turn, 7, 1},
		{"expired", func(*runtimeipc.InspectedIngress) {}, turn, 8, 10000},
		{"expired grant", func(i *runtimeipc.InspectedIngress) { expiry := uint64(1); i.GrantExpiresAtMS = &expiry }, turn, 8, 1},
		{"revoked grant", func(i *runtimeipc.InspectedIngress) { active := false; i.GrantAuthorized = &active }, turn, 8, 1},
		{"legacy grant evidence", func(i *runtimeipc.InspectedIngress) { i.GrantAuthorized = nil }, turn, 8, 1},
		{"wrong turn", func(*runtimeipc.InspectedIngress) {}, "10000000-0000-4000-8000-000000000008", 8, 1},
		{"wrong grant", func(i *runtimeipc.InspectedIngress) { i.Request.GrantID = "10000000-0000-4000-8000-000000000009" }, turn, 8, 1},
		{"uncertain host", func(i *runtimeipc.InspectedIngress) {
			i.Disposition = json.RawMessage(`{"state":"uncertain","detail":"lost"}`)
		}, turn, 8, 1},
	} {
		t.Run(tc.name, func(t *testing.T) {
			candidate := *observed
			tc.alter(&candidate)
			got, err := takeoverPreparedAgentAsk(ctx, db, task, "test", instance, tc.targetTurn, &candidate, tc.epoch, tc.now)
			if err != nil || got != nil {
				t.Fatalf("unauthorized takeover: %+v %v", got, err)
			}
		})
	}
	// A malformed persisted intent must not transfer ownership.
	answer := json.RawMessage(`{"outcome":"completed","result":{"outcome":{"type":"cancelled"},"type":"agentAskResult"}}`)
	if err := recordStableAgentAskAnswerIntent(ctx, db, task, session, "test", instance, turn, card, answer, 7); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `UPDATE go_stable_ask_answer_intents SET outcome_json='null' WHERE request_id=?`, requestID); err != nil {
		t.Fatal(err)
	}
	if got, err := takeoverPreparedAgentAsk(ctx, db, task, "test", instance, turn, observed, 8, 1); err != nil || got != nil {
		t.Fatalf("malformed intent allowed takeover: %+v %v", got, err)
	}
	if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_ask_answer_intents WHERE request_id=?`, requestID); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_takeover BEFORE UPDATE ON go_stable_ask_owners BEGIN SELECT RAISE(FAIL,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if got, err := takeoverPreparedAgentAsk(ctx, db, task, "test", instance, turn, observed, 8, 1); err == nil || got != nil {
		t.Fatalf("failed takeover accepted: %+v %v", got, err)
	}
	var storedEpoch string
	if err := conn.QueryRowContext(ctx, `SELECT epoch FROM go_stable_ask_owners WHERE request_id=?`, requestID).Scan(&storedEpoch); err != nil || storedEpoch != "7" {
		t.Fatalf("failed takeover changed owner: %s %v", storedEpoch, err)
	}
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER reject_takeover`); err != nil {
		t.Fatal(err)
	}
	type claimResult struct {
		ask *recoveredAgentAsk
		err error
	}
	claims := make(chan claimResult, 2)
	var wg sync.WaitGroup
	for range 2 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			ask, err := takeoverPreparedAgentAsk(ctx, db, task, "test", instance, turn, observed, 8, 1)
			claims <- claimResult{ask, err}
		}()
	}
	wg.Wait()
	close(claims)
	winners := 0
	for result := range claims {
		if result.err != nil {
			t.Fatal(result.err)
		}
		if result.ask != nil {
			winners++
			if result.ask.card != card || string(result.ask.questions) != `[{"question":"hello"}]` {
				t.Fatalf("takeover: %+v", result.ask)
			}
		}
	}
	if winners != 1 {
		t.Fatalf("takeover winners: %d", winners)
	}
	if err := recordStableAgentAskAnswerIntent(ctx, db, task, session, "test", instance, turn, card, answer, 7); err == nil {
		t.Fatal("old owner wrote after takeover")
	}
	if err := recordStableAgentAskAnswerIntent(ctx, db, task, session, "test", instance, turn, card, answer, 8); err != nil {
		t.Fatalf("new owner could not answer: %v", err)
	}
	got, err := takeoverPreparedAgentAsk(ctx, db, task, "test", instance, turn, observed, 9, 1)
	if err != nil || got == nil || string(got.intent) != string(answer) || got.card != card {
		t.Fatalf("answer intent takeover: %+v %v", got, err)
	}
	if err := completeStableAgentAsk(ctx, db, task, session, requestID, "cli", answer, 8); err == nil {
		t.Fatal("old owner completed answer after takeover")
	}
	if err := completeStableAgentAsk(ctx, db, task, session, requestID, "cli", answer, 9); err != nil {
		t.Fatalf("recovered answer could not be completed: %v", err)
	}
	row, err := LoadStableLink(ctx, conn, task)
	if err != nil || row == nil {
		t.Fatalf("load link: %v", err)
	}
	if ok, err := completedStableAgentAsk(ctx, conn, *row, card); err != nil || !ok {
		t.Fatalf("committed card: %v %v", ok, err)
	}
	for _, tc := range []struct{ set, restore string }{
		{`UPDATE go_stable_ask_cards SET questions_json='null'`, `UPDATE go_stable_ask_cards SET questions_json='[{"question":"hello"}]'`},
		{`UPDATE go_stable_ask_admissions SET subject_json='null'`, `UPDATE go_stable_ask_admissions SET subject_json='{"type":"agentAsk","questions":[]}'`},
		{`UPDATE go_stable_ask_answer_intents SET outcome_json='null'`, `UPDATE go_stable_ask_answer_intents SET outcome_json='` + string(answer) + `'`},
		{`UPDATE stable_runtime_links SET status='stopped'`, `UPDATE stable_runtime_links SET status='live'`},
	} {
		if _, err := conn.ExecContext(ctx, tc.set); err != nil {
			t.Fatal(err)
		}
		if ok, err := completedStableAgentAsk(ctx, conn, *row, card); err != nil || ok {
			t.Fatalf("mismatched evidence settled: %v %v", ok, err)
		}
		if _, err := conn.ExecContext(ctx, tc.restore); err != nil {
			t.Fatal(err)
		}
	}
	foreign := *row
	foreign.Namespace = "foreign"
	if ok, err := completedStableAgentAsk(ctx, conn, foreign, card); err != nil || ok {
		t.Fatalf("foreign host settled: %v %v", ok, err)
	}
	if ok, err := completedStableAgentAsk(ctx, conn, *row, "agent-ask-10000000-0000-4000-8000-000000000008"); err != nil || ok {
		t.Fatalf("foreign card settled: %v %v", ok, err)
	}
}

func TestRecoveredAgentAskIntentRequiresCanonicalAnswer(t *testing.T) {
	for _, tc := range []struct {
		name, value string
		valid       bool
	}{
		{"cancelled", `{"outcome":"completed","result":{"outcome":{"type":"cancelled"},"type":"agentAskResult"}}`, true},
		{"clarified", `{"outcome":"completed","result":{"outcome":{"content":"yes <&>","type":"clarified"},"type":"agentAskResult"}}`, false},
		{"clarified canonical", `{"outcome":"completed","result":{"outcome":{"content":"yes \u003c\u0026\u003e","type":"clarified"},"type":"agentAskResult"}}`, true},
		{"answers", `{"outcome":"completed","result":{"outcome":{"answers":[{"answers":["one","two"],"questionId":"q"}],"type":"answers"},"type":"agentAskResult"}}`, true},
		{"redacted", `null`, false},
		{"extra field", `{"outcome":"completed","result":{"outcome":{"extra":true,"type":"cancelled"},"type":"agentAskResult"}}`, false},
		{"duplicate field", `{"outcome":"completed","outcome":"completed","result":{"outcome":{"type":"cancelled"},"type":"agentAskResult"}}`, false},
		{"invalid answer", `{"outcome":"completed","result":{"outcome":{"answers":[{"answers":[null],"questionId":"q"}],"type":"answers"},"type":"agentAskResult"}}`, false},
		{"invalid type", `{"outcome":"completed","result":{"outcome":{"type":[]},"type":"agentAskResult"}}`, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := validRecoveredAgentAskIntent([]byte(tc.value)); got != tc.valid {
				t.Fatalf("valid = %v, want %v", got, tc.valid)
			}
		})
	}
}
