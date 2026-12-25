package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestAgentRenameAdmissionBindsRequestAndOwner(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const task = "10000000-0000-4000-8000-000000000001"
	const instance = "10000000-0000-4000-8000-000000000009"
	session := runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000002", Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000003", Session: session, GrantID: "10000000-0000-4000-8000-000000000004", Class: "cli", Subject: json.RawMessage(`{"type":"agentRenameSelf","title":"first"}`), DeadlineMS: 12345}
	execute := func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
		return json.RawMessage(`{"outcome":"completed","result":{"type":"ack"}}`)
	}
	if claimed, outcome := reserveStableIngress(ctx, db, task, session, request, 1, execute, "test", instance, "7"); !claimed {
		t.Fatalf("reserve: %s", outcome)
	}
	for _, mutate := range []func(*runtimeipc.ForwardedRequest){
		func(r *runtimeipc.ForwardedRequest) { r.GrantID = "10000000-0000-4000-8000-000000000006" },
		func(r *runtimeipc.ForwardedRequest) {
			r.Subject = json.RawMessage(`{"type":"agentRenameSelf","title":"second"}`)
		},
		func(r *runtimeipc.ForwardedRequest) { r.Subject = json.RawMessage(`{"type":"agentScratch"}`) },
		func(r *runtimeipc.ForwardedRequest) { r.DeadlineMS++ },
	} {
		changed := request
		mutate(&changed)
		outcome, found, err := readStableIngressReceipt(ctx, db, task, session, changed, 2, "test", instance)
		if err != nil || !found || !strings.Contains(string(outcome), `"outcome":"failed"`) {
			t.Fatalf("changed identity accepted: %s %v", outcome, err)
		}
	}
	if outcome, found, err := readStableIngressReceipt(ctx, db, task, session, request, 2, "test", "10000000-0000-4000-8000-000000000010"); err != nil || !found || !strings.Contains(string(outcome), `"outcome":"failed"`) {
		t.Fatalf("foreign host: %s %v", outcome, err)
	}
	if outcome, found, err := readStableIngressReceipt(ctx, db, task, session, request, 2); err != nil || !found || !strings.Contains(string(outcome), `"outcome":"uncertain"`) {
		t.Fatalf("missing host: %s %v", outcome, err)
	}
	if _, err := db.ExecContext(ctx, `UPDATE go_stable_ask_owners SET epoch='8' WHERE request_id=?`, request.RequestID); err != nil {
		t.Fatal(err)
	}
	request.DeferredExecution, request.DeferredOwnerEpoch = true, 7
	if outcome := completeStableIngress(ctx, db, task, session, request, execute); string(outcome) != string(stableIngressPending) {
		t.Fatalf("stale owner completed receipt: %s", outcome)
	}
	var stored string
	if err := db.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, request.RequestID).Scan(&stored); err != nil || stored != string(stableIngressPending) {
		t.Fatalf("receipt changed: %s %v", stored, err)
	}
	if _, err := db.ExecContext(ctx, `CREATE TRIGGER reject_rename_admission BEFORE INSERT ON go_stable_ask_admissions BEGIN SELECT RAISE(FAIL,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	request.RequestID = "10000000-0000-4000-8000-000000000011"
	if claimed, outcome := reserveStableIngress(ctx, db, task, session, request, 1, execute, "test", instance, "7"); claimed || !strings.Contains(string(outcome), `"outcome":"uncertain"`) {
		t.Fatalf("failed admission: %s", outcome)
	}
	var count int
	if err := db.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?`, request.RequestID).Scan(&count); err != nil || count != 0 {
		t.Fatalf("partial receipt: %d %v", count, err)
	}
	if _, err := db.ExecContext(ctx, `DROP TRIGGER reject_rename_admission`); err != nil {
		t.Fatal(err)
	}
	// A legacy receipt cannot prove which rename or host produced its result.
	legacy := request
	legacy.RequestID = "10000000-0000-4000-8000-000000000012"
	if _, err := db.ExecContext(ctx, `INSERT INTO stable_runtime_receipts VALUES (?, ?, ?, ?, ?, ?)`, legacy.RequestID, task, 1, "cli", `{"outcome":"completed","result":{"type":"ack"}}`, 1); err != nil {
		t.Fatal(err)
	}
	if outcome, found, err := readStableIngressReceipt(ctx, db, task, session, legacy, 2, "test", instance); err != nil || !found || !strings.Contains(string(outcome), `"outcome":"uncertain"`) {
		t.Fatalf("unbound legacy receipt: %s %v", outcome, err)
	}
	unbound := request
	unbound.RequestID = "10000000-0000-4000-8000-000000000013"
	if claimed, outcome := reserveStableIngress(ctx, db, task, session, unbound, 1, execute); !claimed {
		t.Fatalf("unbound admission: %s", outcome)
	}
	if outcome, found, err := readStableIngressReceipt(ctx, db, task, session, unbound, 2, "test", instance); err != nil || !found || !strings.Contains(string(outcome), `"outcome":"uncertain"`) || !strings.Contains(string(outcome), "host identity") {
		t.Fatalf("unbound host: %s %v", outcome, err)
	}
	if _, err := db.ExecContext(ctx, `CREATE TABLE go_stable_rename_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, card_id TEXT NOT NULL UNIQUE, payload_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err := db.ExecContext(ctx, `INSERT INTO go_stable_rename_cards VALUES (?,?,?,?,?,?,?)`, unbound.RequestID, task, instance, session.SessionID, session.Generation, "agent-rename-card", `{"title":"private"}`); err != nil {
		t.Fatal(err)
	}
	if err := ensureStableRenameIntentSchema(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err := db.ExecContext(ctx, `INSERT INTO go_stable_rename_intents (request_id,task_id,card_id,option_id) VALUES (?,?,?,?)`, unbound.RequestID, task, "agent-rename-card", "once"); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err := deleteStoredSessionRows(ctx, conn, task); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	var subject string
	if err := db.QueryRowContext(ctx, `SELECT subject_json FROM go_stable_ask_admissions WHERE request_id=?`, unbound.RequestID).Scan(&subject); err != nil || subject != "null" {
		t.Fatalf("deleted task retained rename title: %q %v", subject, err)
	}
	if err := db.QueryRowContext(ctx, `SELECT payload_json FROM go_stable_rename_cards WHERE request_id=?`, unbound.RequestID).Scan(&subject); err != nil || subject != "null" {
		t.Fatalf("deleted task retained rename card: %q %v", subject, err)
	}
	if err := db.QueryRowContext(ctx, `SELECT option_id FROM go_stable_rename_intents WHERE request_id=?`, unbound.RequestID).Scan(&subject); err != nil || subject != "redacted" {
		t.Fatalf("deleted task retained rename answer: %q %v", subject, err)
	}
}

func TestConcurrentRenameAdmissionUsesOneReceipt(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	if err := conn.Close(); err != nil {
		t.Fatal(err)
	}
	db.SetMaxOpenConns(1)
	const task = "10000000-0000-4000-8000-000000000001"
	const instance = "10000000-0000-4000-8000-000000000009"
	session := runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000002", Generation: 1}
	request := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000003", Session: session, GrantID: "10000000-0000-4000-8000-000000000004", Class: "cli", Subject: json.RawMessage(`{"type":"agentRenameSelf","title":"first"}`), DeadlineMS: 12345}
	var winners atomic.Int32
	var wg sync.WaitGroup
	for range 12 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			claimed, _ := reserveStableIngress(ctx, db, task, session, request, 1, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, "test", instance, "7")
			if claimed {
				winners.Add(1)
			}
		}()
	}
	wg.Wait()
	if ctx.Err() != nil || winners.Load() != 1 {
		t.Fatalf("concurrent admissions: %d, %v", winners.Load(), ctx.Err())
	}
}
