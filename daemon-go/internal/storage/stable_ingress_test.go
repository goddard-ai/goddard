package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestStableIngressReceiptsProtectEffects(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const task = "10000000-0000-4000-8000-000000000001"
	session := runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000002", Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000003", Session: session, Class: "cli", Subject: json.RawMessage(`{"type":"fixture"}`)}
	var calls atomic.Int32
	execute := func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
		calls.Add(1)
		return json.RawMessage(`{"outcome":"completed","result":{"ok":true}}`)
	}
	var wg sync.WaitGroup
	for range 12 {
		wg.Add(1)
		go func() { defer wg.Done(); ServeStableIngress(ctx, db, task, session, request, 42, execute) }()
	}
	wg.Wait()
	if calls.Load() != 1 {
		t.Fatalf("executed %d times", calls.Load())
	}
	got := ServeStableIngress(ctx, db, task, session, request, 43, execute)
	if !strings.Contains(string(got), `"outcome":"completed"`) || calls.Load() != 1 {
		t.Fatalf("receipt replay: %s, calls %d", got, calls.Load())
	}
	foreign := request
	foreign.Session.Generation++
	if got := ServeStableIngress(ctx, db, task, session, foreign, 43, execute); !strings.Contains(string(got), `"outcome":"failed"`) {
		t.Fatalf("foreign session: %s", got)
	}
	if got := ServeStableIngress(ctx, db, "10000000-0000-4000-8000-000000000004", session, request, 43, execute); !strings.Contains(string(got), `"outcome":"failed"`) {
		t.Fatalf("foreign receipt owner: %s", got)
	}
	// The same table and outcome shape are used by the Rust daemon. A receipt
	// written before takeover must suppress a new execution in Go.
	rustID := "10000000-0000-4000-8000-000000000006"
	if _, err := db.ExecContext(ctx, `INSERT INTO stable_runtime_receipts VALUES (?, ?, ?, ?, ?, ?)`, rustID, task, 1, "cli", `{"detail":"daemon execution accepted; outcome requires reconciliation","outcome":"uncertain"}`, 40); err != nil {
		t.Fatal(err)
	}
	rustRequest := request
	rustRequest.RequestID = rustID
	if got := ServeStableIngress(ctx, db, task, session, rustRequest, 43, execute); !strings.Contains(string(got), `"outcome":"uncertain"`) || calls.Load() != 1 {
		t.Fatalf("existing Rust-format receipt reexecuted: %s", got)
	}
	rustRequest.Class = "mcp"
	if got := ServeStableIngress(ctx, db, task, session, rustRequest, 43, execute); !strings.Contains(string(got), `"outcome":"failed"`) || calls.Load() != 1 {
		t.Fatalf("existing Rust-format receipt accepted for another class: %s", got)
	}

	request.RequestID = "10000000-0000-4000-8000-000000000005"
	if _, err := db.ExecContext(ctx, `CREATE TRIGGER fail_ingress_result BEFORE UPDATE ON stable_runtime_receipts BEGIN SELECT RAISE(FAIL, 'injected failure'); END`); err != nil {
		t.Fatal(err)
	}
	got = ServeStableIngress(ctx, db, task, session, request, 44, execute)
	if !strings.Contains(string(got), `"outcome":"uncertain"`) || calls.Load() != 2 {
		t.Fatalf("lost result: %s, calls %d", got, calls.Load())
	}
	got = ServeStableIngress(ctx, db, task, session, request, 45, execute)
	if !strings.Contains(string(got), `"outcome":"uncertain"`) || calls.Load() != 2 {
		t.Fatalf("lost result reexecuted: %s, calls %d", got, calls.Load())
	}
}

func TestAgentAskAdmissionAndReceiptAreAtomic(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const task = "10000000-0000-4000-8000-000000000001"
	session := runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000002", Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000003", Session: session, GrantID: "10000000-0000-4000-8000-000000000004", Class: "cli", Subject: json.RawMessage(`{"type":"agentAsk","questions":[]}`), DeadlineMS: 12345}
	execute := func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
		return json.RawMessage(`{"outcome":"completed","result":{}}`)
	}
	if claimed, out := reserveStableIngress(ctx, db, task, session, request, 1, execute); !claimed {
		t.Fatalf("reserve: %s", out)
	}
	var owner, sid, grant, subject, deadline string
	if err := db.QueryRowContext(ctx, `SELECT task_id,runtime_session_id,grant_id,subject_json,deadline_ms FROM go_stable_ask_admissions WHERE request_id=?`, request.RequestID).Scan(&owner, &sid, &grant, &subject, &deadline); err != nil || owner != task || sid != session.SessionID || grant != request.GrantID || subject != string(request.Subject) || deadline != "12345" {
		t.Fatalf("admission identity: %v", err)
	}
	for _, change := range []func(*runtimeipc.ForwardedRequest){
		func(r *runtimeipc.ForwardedRequest) { r.GrantID = "10000000-0000-4000-8000-000000000006" },
		func(r *runtimeipc.ForwardedRequest) { r.Class = "mcp" },
		func(r *runtimeipc.ForwardedRequest) {
			r.Subject = json.RawMessage(`{"type":"agentAsk","questions":[1]}`)
		},
		func(r *runtimeipc.ForwardedRequest) { r.DeadlineMS++ },
	} {
		changed := request
		change(&changed)
		if got := ServeStableIngress(ctx, db, task, session, changed, 2, execute); !strings.Contains(string(got), `"outcome":"failed"`) {
			t.Fatalf("changed admission accepted: %s", got)
		}
	}
	otherSession := session
	otherSession.SessionID = "10000000-0000-4000-8000-000000000007"
	changed := request
	changed.Session = otherSession
	if got := ServeStableIngress(ctx, db, task, otherSession, changed, 2, execute); !strings.Contains(string(got), `"outcome":"failed"`) {
		t.Fatalf("changed runtime session accepted: %s", got)
	}
	if got := ServeStableIngress(ctx, db, task, session, request, 2, execute); !strings.Contains(string(got), `"outcome":"uncertain"`) {
		t.Fatalf("matching pending admission changed: %s", got)
	}
	hostRequest := request
	hostRequest.RequestID = "10000000-0000-4000-8000-000000000008"
	const hostInstance = "10000000-0000-4000-8000-000000000009"
	if claimed, out := reserveStableIngress(ctx, db, task, session, hostRequest, 1, execute, "test", hostInstance, "7"); !claimed {
		t.Fatalf("host-bound reserve: %s", out)
	}
	if out, found, err := readStableIngressReceipt(ctx, db, task, session, hostRequest, 2, "test", hostInstance); err != nil || !found || !strings.Contains(string(out), `"outcome":"uncertain"`) {
		t.Fatalf("matching host: %s %v", out, err)
	}
	if out, found, err := readStableIngressReceipt(ctx, db, task, session, hostRequest, 2, "test", "10000000-0000-4000-8000-000000000010"); err != nil || !found || !strings.Contains(string(out), `"outcome":"failed"`) {
		t.Fatalf("replacement host: %s %v", out, err)
	}
	if out, found, err := readStableIngressReceipt(ctx, db, task, session, hostRequest, 2); err != nil || !found || !strings.Contains(string(out), `"outcome":"uncertain"`) {
		t.Fatalf("missing host: %s %v", out, err)
	}
	if _, err := db.ExecContext(ctx, `CREATE TABLE go_stable_ask_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, runtime_instance TEXT NOT NULL, turn_id TEXT NOT NULL, card_id TEXT NOT NULL, questions_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err := db.ExecContext(ctx, `INSERT INTO go_stable_ask_cards VALUES (?,?,?,?,?,?,?,?)`, hostRequest.RequestID, task, session.SessionID, session.Generation, hostInstance, "turn", "card", `[]`); err != nil {
		t.Fatal(err)
	}
	if _, err := db.ExecContext(ctx, `CREATE TABLE go_stable_ask_answers (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, outcome_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err := db.ExecContext(ctx, `CREATE TRIGGER reject_ask_receipt BEFORE UPDATE ON stable_runtime_receipts BEGIN SELECT RAISE(FAIL,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	answer := json.RawMessage(`{"outcome":"completed","result":{"type":"agentAskResult","outcome":{"type":"cancelled"}}}`)
	if err := recordStableAgentAskAnswerIntent(ctx, db, task, session, "test", hostInstance, "turn", "card", answer, 7); err != nil {
		t.Fatal(err)
	}
	if err := recordStableAgentAskAnswerIntent(ctx, db, task, session, "test", hostInstance, "turn", "card", answer, 7); err != nil {
		t.Fatalf("identical retry: %v", err)
	}
	different := json.RawMessage(`{"outcome":"completed","result":{"type":"agentAskResult","outcome":{"type":"answers"}}}`)
	if err := recordStableAgentAskAnswerIntent(ctx, db, task, session, "test", hostInstance, "turn", "card", different, 7); err == nil {
		t.Fatal("conflicting intent accepted")
	}
	if err := recordStableAgentAskAnswerIntent(ctx, db, task, session, "test", hostInstance, "other-turn", "card", answer, 7); err == nil {
		t.Fatal("foreign turn accepted")
	}
	if _, err := db.ExecContext(ctx, `UPDATE go_stable_ask_owners SET epoch='8' WHERE request_id=?`, hostRequest.RequestID); err != nil {
		t.Fatal(err)
	}
	if err := recordStableAgentAskAnswerIntent(ctx, db, task, session, "test", hostInstance, "turn", "card", answer, 7); err == nil {
		t.Fatal("stale owner recorded answer")
	}
	if err := completeStableAgentAsk(ctx, db, task, session, hostRequest.RequestID, hostRequest.Class, answer, 7); err == nil {
		t.Fatal("stale owner completed answer")
	}
	if _, err := db.ExecContext(ctx, `UPDATE go_stable_ask_owners SET epoch='7' WHERE request_id=?`, hostRequest.RequestID); err != nil {
		t.Fatal(err)
	}
	if err := completeStableAgentAsk(ctx, db, task, session, hostRequest.RequestID, hostRequest.Class, different, 7); err == nil {
		t.Fatal("completion ignored intent")
	}
	if err := completeStableAgentAsk(ctx, db, task, session, hostRequest.RequestID, hostRequest.Class, answer, 7); err == nil {
		t.Fatal("receipt failure accepted")
	}
	var answerCount int
	if err := db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_ask_answers WHERE request_id=?`, hostRequest.RequestID).Scan(&answerCount); err != nil || answerCount != 0 {
		t.Fatalf("answer survived failed receipt: %d %v", answerCount, err)
	}
	if _, err := db.ExecContext(ctx, `DROP TRIGGER reject_ask_receipt`); err != nil {
		t.Fatal(err)
	}
	if err := completeStableAgentAsk(ctx, db, task, session, hostRequest.RequestID, hostRequest.Class, answer, 7); err != nil {
		t.Fatal(err)
	}
	if _, err := db.ExecContext(ctx, `CREATE TRIGGER reject_ask_owner BEFORE INSERT ON go_stable_ask_owners BEGIN SELECT RAISE(FAIL,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	ownerFailure := hostRequest
	ownerFailure.RequestID = "10000000-0000-4000-8000-000000000012"
	if claimed, out := reserveStableIngress(ctx, db, task, session, ownerFailure, 1, execute, "test", hostInstance, "7"); claimed || !strings.Contains(string(out), `"outcome":"uncertain"`) {
		t.Fatalf("failed epoch binding: %s", out)
	}
	var ownerFailureRows int
	if err := db.QueryRowContext(ctx, `SELECT (SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?) + (SELECT count(*) FROM go_stable_ask_admissions WHERE request_id=?) + (SELECT count(*) FROM go_stable_ask_hosts WHERE request_id=?)`, ownerFailure.RequestID, ownerFailure.RequestID, ownerFailure.RequestID).Scan(&ownerFailureRows); err != nil || ownerFailureRows != 0 {
		t.Fatalf("failed epoch binding left partial state: %d %v", ownerFailureRows, err)
	}
	if _, err := db.ExecContext(ctx, `DROP TRIGGER reject_ask_owner`); err != nil {
		t.Fatal(err)
	}
	stale := hostRequest
	stale.RequestID = "10000000-0000-4000-8000-000000000013"
	if claimed, out := reserveStableIngress(ctx, db, task, session, stale, 1, execute, "test", hostInstance, "7"); !claimed {
		t.Fatalf("stale worker admission: %s", out)
	}
	if _, err := db.ExecContext(ctx, `UPDATE go_stable_ask_owners SET epoch='8' WHERE request_id=?`, stale.RequestID); err != nil {
		t.Fatal(err)
	}
	stale.DeferredExecution, stale.DeferredOwnerEpoch = true, 7
	result := completeStableIngress(ctx, db, task, session, stale, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
		return ingressOutcome("uncertain", "old worker stopped")
	})
	if string(result) != string(stableIngressPending) {
		t.Fatalf("stale worker outcome: %s", result)
	}
	var staleReceipt string
	if err := db.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, stale.RequestID).Scan(&staleReceipt); err != nil || staleReceipt != string(stableIngressPending) {
		t.Fatalf("stale worker changed receipt: %s %v", staleReceipt, err)
	}
	if _, err := db.ExecContext(ctx, `CREATE TRIGGER reject_ask_host BEFORE INSERT ON go_stable_ask_hosts BEGIN SELECT RAISE(FAIL,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	hostRequest.RequestID = "10000000-0000-4000-8000-000000000011"
	if claimed, out := reserveStableIngress(ctx, db, task, session, hostRequest, 1, execute, "test", hostInstance); claimed || !strings.Contains(string(out), `"outcome":"uncertain"`) {
		t.Fatalf("failed host binding: %s", out)
	}
	var hostFailureRows int
	if err := db.QueryRowContext(ctx, `SELECT (SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?) + (SELECT count(*) FROM go_stable_ask_admissions WHERE request_id=?)`, hostRequest.RequestID, hostRequest.RequestID).Scan(&hostFailureRows); err != nil || hostFailureRows != 0 {
		t.Fatalf("failed host binding left partial state: %d %v", hostFailureRows, err)
	}
	if _, err := db.ExecContext(ctx, `DROP TRIGGER reject_ask_host`); err != nil {
		t.Fatal(err)
	}
	if _, err := db.ExecContext(ctx, `CREATE TRIGGER reject_ask_admission BEFORE INSERT ON go_stable_ask_admissions BEGIN SELECT RAISE(FAIL,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	request.RequestID = "10000000-0000-4000-8000-000000000005"
	if claimed, out := reserveStableIngress(ctx, db, task, session, request, 1, execute); claimed || !strings.Contains(string(out), `"outcome":"uncertain"`) {
		t.Fatalf("failed admission: %s", out)
	}
	var count int
	if err := db.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?`, request.RequestID).Scan(&count); err != nil || count != 0 {
		t.Fatalf("failed admission retained receipt: %d %v", count, err)
	}
}

func TestDeferredComputerUseDoesNotReplayActions(t *testing.T) {
	ctx := t.Context()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	session := runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000002", Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000003", Session: session, GrantID: "10000000-0000-4000-8000-000000000004", Class: "cli", Subject: json.RawMessage(`{"type":"agentComputerUse","code":"fixture"}`), DeadlineMS: 12345}
	calls := 0
	execute := func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
		calls++
		return json.RawMessage(`{"outcome":"completed","result":{"type":"agentComputerUseResult","result":1}}`)
	}
	host := []string{"host", "10000000-0000-4000-8000-000000000005", "7"}
	reserve := func() (bool, json.RawMessage) {
		return reserveStableIngress(ctx, db, liveTestID, session, request, 1, execute, host...)
	}
	if !isDeferredComputerUse(request) {
		t.Fatal("synchronous computer request")
	}
	if claimed, out := reserve(); !claimed {
		t.Fatalf("admission %s", out)
	}
	var stored string
	if err := db.QueryRowContext(ctx, `SELECT subject_json FROM go_stable_ask_admissions WHERE request_id=?`, request.RequestID).Scan(&stored); err != nil || !json.Valid([]byte(stored)) || strings.Contains(stored, "fixture") || !matchesAdmissionSubject(stored, request) || !matchesAdmissionSubject(string(request.Subject), request) {
		t.Fatal("computer request identity not protected")
	}
	altered := request
	altered.Subject = json.RawMessage(`{"type":"agentComputerUse","code":"changed"}`)
	if matchesAdmissionSubject(stored, altered) {
		t.Fatal("altered computer request matched receipt")
	}
	altered.Subject = json.RawMessage(stored)
	if matchesAdmissionSubject(stored, altered) {
		t.Fatal("receipt identity accepted as request")
	}
	if claimed, out := reserve(); claimed || string(out) != string(stableIngressPending) {
		t.Fatalf("duplicate %s", out)
	}
	request.DeferredExecution = true
	request.DeferredOwnerEpoch = 7
	result := completeStableIngress(ctx, db, liveTestID, session, request, execute)
	if claimed, out := reserve(); claimed || string(out) != string(result) || !strings.Contains(string(out), "agentComputerUseResult") || calls != 1 {
		t.Fatalf("replay %s (%d calls)", out, calls)
	}
	request.Subject = json.RawMessage(`{"type":"agentComputerUseReset"}`)
	if claimed, out := reserve(); claimed || !strings.Contains(string(out), "does not match") {
		t.Fatalf("changed command %s", out)
	}
}
