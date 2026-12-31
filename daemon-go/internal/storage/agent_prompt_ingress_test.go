package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestAgentPromptQueueAndReceiptCommitTogether(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	row, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(row, "detail_loaded")
	row["messages"] = []any{}
	raw, _ := json.Marshal(row)
	var fields sessionFields
	if err = json.Unmarshal(raw, &fields); err != nil {
		t.Fatal(err)
	}
	write, err := PrepareIndexedNewSessionWrite(columns, fields)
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
	const target = "10000000-0000-4000-8000-000000000009"
	targetColumns := columns
	targetColumns.ID = target
	targetFields := cloneSession(fields)
	targetFields["id"], _ = json.Marshal(target)
	targetWrite, err := PrepareIndexedNewSessionWrite(targetColumns, targetFields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = targetWrite.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	const instance = "10000000-0000-4000-8000-000000000003"
	const runtime = "10000000-0000-4000-8000-000000000004"
	const requestID = "10000000-0000-4000-8000-000000000005"
	link := StableLink{SessionID: liveTestID, Namespace: "test", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: instance, Generation: 1, Status: "live"}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, link, runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err = writeStableDaemonRoute(ctx, conn, link, runtime, 7, true); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	active, expiry := true, uint64(20000)
	request := runtimeipc.ForwardedRequest{RequestID: requestID, Session: runtimeipc.SessionRef{SessionID: link.RuntimeSessionID, Generation: 1}, GrantID: "10000000-0000-4000-8000-000000000006", Class: "cli", Subject: json.RawMessage(`{"type":"agentPrompt","taskId":"` + target + `","prompt":"private message","delivery":"queue"}`), DeadlineMS: 10000}
	observed := &runtimeipc.InspectedIngress{Request: request, Forwarded: true, Disposition: json.RawMessage(`{"state":"forwarded"}`), GrantAuthorized: &active, GrantExpiresAtMS: &expiry}
	authorize := func(context.Context, *sql.Conn) error { return nil }
	for _, tc := range []struct {
		name       string
		observed   *runtimeipc.InspectedIngress
		epoch, now uint64
	}{
		{"stale owner", observed, 6, 1000},
		{"expired request", observed, 7, 10000},
		{"missing grant proof", &runtimeipc.InspectedIngress{Request: request, Forwarded: true, Disposition: observed.Disposition}, 7, 1000},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := live.commitStableAgentPromptQueue(ctx, liveTestID, target, "test", instance, tc.epoch, func() uint64 { return tc.now }, tc.observed, authorize); err == nil {
				t.Fatal("invalid authority accepted")
			}
		})
	}
	for _, subject := range []string{
		`{"type":"agentPrompt","threadId":"other","prompt":"no","delivery":"queue"}`,
		`{"type":"agentPrompt","threadId":"other","taskId":"` + target + `","prompt":"no","delivery":"queue"}`,
		`{"type":"agentPrompt","threadId":" ","prompt":"no","delivery":"queue"}`,
	} {
		changed := *observed
		changed.Request.Subject = json.RawMessage(subject)
		if _, err := live.commitStableAgentPromptQueue(ctx, liveTestID, target, "test", instance, 7, func() uint64 { return 1000 }, &changed, authorize); err == nil {
			t.Fatalf("invalid target accepted: %s", subject)
		}
	}
	clockMS := uint64(1000)
	expiringAuthority := func(context.Context, *sql.Conn) error { clockMS = 10000; return nil }
	if _, err = live.commitStableAgentPromptQueue(ctx, liveTestID, target, "test", instance, 7, func() uint64 { return clockMS }, observed, expiringAuthority); err == nil {
		t.Fatal("request expiring during authorization was accepted")
	}
	ticks := 0
	if _, err = live.commitStableAgentPromptQueue(ctx, liveTestID, target, "test", instance, 7, func() uint64 {
		ticks++
		if ticks >= 3 {
			return 10000
		}
		return 1000
	}, observed, authorize); err == nil {
		t.Fatal("request expiring after receipt insertion was accepted")
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_agent_prompt_receipt BEFORE INSERT ON stable_runtime_receipts BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = live.commitStableAgentPromptQueue(ctx, liveTestID, target, "test", instance, 7, func() uint64 { return 1000 }, observed, authorize); err == nil {
		t.Fatal("receipt failure accepted")
	}
	if got, err := live.Get(target); err != nil || strings.Contains(string(got["queued_messages"]), requestID) {
		t.Fatalf("failed receipt published queue: %s %v", got["queued_messages"], err)
	}
	var exists bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_prompt_admissions')`).Scan(&exists); err != nil || exists {
		t.Fatalf("failed receipt retained admission: %v %v", exists, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_agent_prompt_receipt`); err != nil {
		t.Fatal(err)
	}
	entries, err := live.commitStableAgentPromptQueue(ctx, liveTestID, target, "test", instance, 7, func() uint64 { return 1000 }, observed, authorize)
	if err != nil || len(entries) != 1 {
		t.Fatalf("commit: %s %v", entries, err)
	}
	var receipt, subject string
	if err = conn.QueryRowContext(ctx, `SELECT r.outcome,a.subject_json FROM stable_runtime_receipts r JOIN go_stable_agent_prompt_admissions a ON a.request_id=r.request_id WHERE r.request_id=?`, requestID).Scan(&receipt, &subject); err != nil || !strings.Contains(receipt, `"outcome":"completed"`) || subject != string(request.Subject) {
		t.Fatalf("receipt or binding: %s %v", receipt, err)
	}
	reloaded, _, err := LoadSessionForUpdate(ctx, conn, targetFields)
	if err != nil || !strings.Contains(string(reloaded["queued_messages"]), requestID) {
		t.Fatalf("queued entry missing after reload: %s %v", reloaded["queued_messages"], err)
	}
	if _, err = live.commitStableAgentPromptQueue(ctx, liveTestID, target, "test", instance, 7, func() uint64 { return 1000 }, observed, authorize); err == nil {
		t.Fatal("request was applied twice")
	}
	if replay, found, err := readStableAgentPromptReceipt(ctx, conn, liveTestID, request.Session, request, "test", instance); err != nil || !found || string(replay) != receipt {
		t.Fatalf("committed receipt not replayed: %s %v", replay, err)
	}
	reported, err := reportStableAgentPromptReceipt(ctx, db, liveTestID, request.Session, request, "test", instance, func(outcome json.RawMessage) (bool, error) {
		other, err := db.Conn(ctx)
		if err != nil {
			return false, err
		}
		defer other.Close()
		if _, err = other.ExecContext(ctx, `PRAGMA busy_timeout=0`); err != nil {
			return false, err
		}
		if _, err = other.ExecContext(ctx, `BEGIN IMMEDIATE`); err == nil {
			_, _ = other.ExecContext(ctx, `ROLLBACK`)
			t.Fatal("task deletion could start while reporting a receipt")
		}
		return string(outcome) == receipt, nil
	})
	if err != nil || !reported {
		t.Fatalf("receipt report: %v %v", reported, err)
	}
	if _, err = conn.ExecContext(ctx, `ALTER TABLE go_stable_agent_prompt_admissions ADD COLUMN admission_kind TEXT NOT NULL DEFAULT 'ordinary'`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_prompt_admissions SET admission_kind='boss-ticket-v1' WHERE request_id=?`, requestID); err != nil {
		t.Fatal(err)
	}
	calledBossReport := false
	if _, err = reportStableAgentPromptReceipt(ctx, db, liveTestID, request.Session, request, "test", instance, func(json.RawMessage) (bool, error) {
		calledBossReport = true
		return true, nil
	}); !errors.Is(err, errAgentPromptBossRecovery) || calledBossReport {
		t.Fatalf("ordinary reporter accepted Boss receipt: called=%v, %v", calledBossReport, err)
	}
	controller := &promptTestController{instance: instance}
	inspector := &promptTestInspector{controller: controller, observed: observed}
	manager := NewStableRuntimeManager(live, nil)
	settingsRoot := t.TempDir()
	settings, err := OpenPartialSettingsOwner(ctx, filepath.Join(settingsRoot, "settings.json"), nil, PartialDaemonSettingsCodec{}, &SecretStore{dir: filepath.Join(settingsRoot, "secrets")}, nil)
	if err != nil {
		t.Fatal(err)
	}
	scheduled, sent := false, false
	err = controller.WithIngressControl(ctx, func() error {
		return manager.serveAgentPromptUnderControl(ctx, settings, controller, inspector, liveTestID, target, request, func() uint64 { return 1000 }, authorize, nil, func(string) error {
			scheduled = true
			return nil
		}, func(json.RawMessage) error {
			sent = true
			return nil
		})
	})
	if !errors.Is(err, errAgentPromptBossRecovery) || scheduled || sent {
		t.Fatalf("ordinary service accepted Boss receipt: scheduled=%v reported=%v, %v", scheduled, sent, err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_prompt_admissions SET admission_kind='ordinary' WHERE request_id=?`, requestID); err != nil {
		t.Fatal(err)
	}
	next := request
	next.RequestID = "10000000-0000-4000-8000-000000000012"
	nextObserved := *observed
	nextObserved.Request = next
	if _, err = live.commitStableAgentPromptQueue(ctx, liveTestID, target, "test", instance, 7, func() uint64 { return 1000 }, &nextObserved, authorize); err != nil {
		t.Fatalf("ordinary admission after Boss schema upgrade: %v", err)
	}
	var admissionKind string
	if err = conn.QueryRowContext(ctx, `SELECT admission_kind FROM go_stable_agent_prompt_admissions WHERE request_id=?`, next.RequestID).Scan(&admissionKind); err != nil || admissionKind != "ordinary" {
		t.Fatalf("ordinary admission kind after upgrade: %q, %v", admissionKind, err)
	}
	if _, err = live.CancelAgentQueuedPrompt(ctx, target, requestID, 2); err != nil {
		t.Fatal(err)
	}
	if replay, found, err := readStableAgentPromptReceipt(ctx, conn, liveTestID, request.Session, request, "test", instance); err != nil || !found || string(replay) != receipt {
		t.Fatalf("accepted receipt disappeared after queue cancellation: %s %v", replay, err)
	}
	for _, mutate := range []func(*runtimeipc.ForwardedRequest){
		func(r *runtimeipc.ForwardedRequest) { r.GrantID = "10000000-0000-4000-8000-000000000007" },
		func(r *runtimeipc.ForwardedRequest) {
			r.Subject = json.RawMessage(`{"type":"agentPrompt","taskId":"` + target + `","prompt":"other","delivery":"queue"}`)
		},
		func(r *runtimeipc.ForwardedRequest) { r.DeadlineMS++ },
	} {
		changed := request
		mutate(&changed)
		if replay, found, err := readStableAgentPromptReceipt(ctx, conn, liveTestID, request.Session, changed, "test", instance); err != nil || !found || !strings.Contains(string(replay), `"outcome":"failed"`) {
			t.Fatalf("changed request replayed: %s %v", replay, err)
		}
	}
	if replay, found, err := readStableAgentPromptReceipt(ctx, conn, liveTestID, request.Session, request, "test", "10000000-0000-4000-8000-000000000008"); err != nil || !found || !strings.Contains(string(replay), `"outcome":"failed"`) {
		t.Fatalf("foreign host replayed: %s %v", replay, err)
	}
	called := false
	reported, err = reportStableAgentPromptReceipt(ctx, db, liveTestID, request.Session, request, "test", "10000000-0000-4000-8000-000000000008", func(json.RawMessage) (bool, error) {
		called = true
		return true, nil
	})
	if err != nil || reported || called {
		t.Fatalf("foreign host report: %v %v %v", reported, called, err)
	}
	legacy := request
	legacy.RequestID = "10000000-0000-4000-8000-000000000010"
	if _, err = conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts VALUES (?,?,?,?,?,?)`, legacy.RequestID, liveTestID, 1, "cli", receipt, 1); err != nil {
		t.Fatal(err)
	}
	if replay, found, err := readStableAgentPromptReceipt(ctx, conn, liveTestID, request.Session, legacy, "test", instance); err != nil || !found || !strings.Contains(string(replay), `"outcome":"uncertain"`) {
		t.Fatalf("unbound legacy receipt was trusted: %s %v", replay, err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = deleteStoredSessionRows(ctx, conn, target); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT r.outcome,a.subject_json FROM stable_runtime_receipts r JOIN go_stable_agent_prompt_admissions a ON a.request_id=r.request_id WHERE r.request_id=?`, requestID).Scan(&receipt, &subject); err != nil || receipt != string(stableIngressPending) || subject != "null" {
		t.Fatalf("deleted task retained prompt evidence: %s %q %v", receipt, subject, err)
	}
	if replay, found, err := readStableAgentPromptReceipt(ctx, conn, liveTestID, request.Session, request, "test", instance); err != nil || !found || !strings.Contains(string(replay), `"outcome":"uncertain"`) {
		t.Fatalf("redacted admission replayed: %s %v", replay, err)
	}
	const sourceDeletionRequest = "10000000-0000-4000-8000-000000000011"
	if _, err = conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts VALUES (?,?,?,?,?,?)`, sourceDeletionRequest, liveTestID, 1, "cli", `{"outcome":"completed","result":{"type":"ack"}}`, 1); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_prompt_admissions(request_id,source_task,target_task,runtime_session_id,generation,grant_id,class,subject_json,deadline_ms,namespace,runtime_instance,epoch) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)`, sourceDeletionRequest, liveTestID, target, link.RuntimeSessionID, 1, request.GrantID, "cli", string(request.Subject), "10000", "test", instance, "7"); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = deleteStoredSessionRows(ctx, conn, liveTestID); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT r.outcome,a.subject_json FROM stable_runtime_receipts r JOIN go_stable_agent_prompt_admissions a ON a.request_id=r.request_id WHERE r.request_id=?`, sourceDeletionRequest).Scan(&receipt, &subject); err != nil || receipt != string(stableIngressPending) || subject != "null" {
		t.Fatalf("deleted sender retained prompt evidence: %s %q %v", receipt, subject, err)
	}
}
