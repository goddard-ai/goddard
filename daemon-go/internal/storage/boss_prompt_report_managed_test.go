package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type bossReportTestService struct {
	controller      *promptTestController
	manager         *StableRuntimeManager
	attachment      *ManagedStableAttachment
	db              *sql.DB
	request         runtimeipc.ForwardedRequest
	completed       bool
	loseReply       bool
	badConfirmation bool
	reports         int
}

func (s *bossReportTestService) ServiceIngressInspect(_ context.Context, epoch uint64, session runtimeipc.SessionRef, request string) (*runtimeipc.InspectedIngress, error) {
	if !s.controller.held || epoch != 7 || session != s.request.Session || request != s.request.RequestID {
		return nil, errors.New("inspection without controller gate")
	}
	disposition := json.RawMessage(`{"state":"forwarded"}`)
	if s.completed {
		disposition = json.RawMessage(`{"state":"completed","result":{"type":"ack"}}`)
	}
	return &runtimeipc.InspectedIngress{Request: s.request, Forwarded: !(s.completed && s.badConfirmation), Disposition: disposition}, nil
}

func (s *bossReportTestService) ServiceResult(ctx context.Context, epoch uint64, request string, outcome json.RawMessage) (json.RawMessage, error) {
	if !s.controller.held || epoch != 7 || request != s.request.RequestID || string(outcome) != `{"outcome":"completed","result":{"type":"ack"}}` {
		return nil, errors.New("wrong report")
	}
	if !s.manager.mu.TryLock() {
		return nil, errors.New("manager gate held across host call")
	}
	s.manager.mu.Unlock()
	if !s.attachment.mu.TryLock() {
		return nil, errors.New("owner gate held across host call")
	}
	s.attachment.mu.Unlock()
	if !s.attachment.attachment.mu.TryLock() {
		return nil, errors.New("attachment gate held across host call")
	}
	s.attachment.attachment.mu.Unlock()
	other, err := s.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer other.Close()
	if _, err = other.ExecContext(ctx, `PRAGMA busy_timeout=0`); err != nil {
		return nil, err
	}
	if _, err = other.ExecContext(ctx, `BEGIN IMMEDIATE`); err == nil {
		_, _ = other.ExecContext(ctx, `ROLLBACK`)
		return nil, errors.New("writer reservation was released before report")
	}
	s.reports++
	s.completed = true
	if s.loseReply {
		s.loseReply = false
		return nil, errors.New("lost report reply")
	}
	return json.RawMessage(`{"requestId":"` + request + `","disposition":{"state":"completed","result":{"type":"ack"}}}`), nil
}

func TestManagedBossPromptReportSelectsOwnerAndRecoversLostReply(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const source = "10000000-0000-4000-8000-000000000001"
	const target = "10000000-0000-4000-8000-000000000002"
	const instance = "10000000-0000-4000-8000-000000000003"
	const runtime = "10000000-0000-4000-8000-000000000004"
	const requestID = "10000000-0000-4000-8000-000000000005"
	link := StableLink{SessionID: source, Namespace: "test", RuntimeInstance: instance, RuntimeSessionID: "10000000-0000-4000-8000-000000000006", Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, link, runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, link, runtime, 7, true); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO boss_coordinator VALUES(1,1,1,'{}')`); err != nil {
		t.Fatal(err)
	}
	request := runtimeipc.ForwardedRequest{RequestID: requestID, Session: runtimeipc.SessionRef{SessionID: link.RuntimeSessionID, Generation: 1}, GrantID: "10000000-0000-4000-8000-000000000007", Class: "cli", Subject: json.RawMessage(`{"type":"agentPrompt","taskId":"` + target + `","prompt":"follow-up","delivery":"queue"}`), DeadlineMS: 10000}
	if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_agent_prompt_admissions (request_id TEXT PRIMARY KEY, source_task TEXT NOT NULL, target_task TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, grant_id TEXT NOT NULL, class TEXT NOT NULL, subject_json TEXT NOT NULL, deadline_ms TEXT NOT NULL, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, epoch TEXT NOT NULL, admission_kind TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_agent_prompt_admissions VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)`, requestID, source, target, link.RuntimeSessionID, 1, request.GrantID, request.Class, string(request.Subject), "10000", "test", instance, "7", "boss-ticket-v1"); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts VALUES(?,?,?,?,?,?)`, requestID, source, 1, "cli", `{"outcome":"completed","result":{"type":"ack"}}`, 1); err != nil {
		t.Fatal(err)
	}
	live := &LiveSessions{db: db}
	manager := NewStableRuntimeManager(live, nil)
	controller := &promptTestController{instance: instance}
	attachment := &ManagedStableAttachment{manager: manager, taskID: source, owner: controller, attachment: &StableAttachment{live: live, row: link, epoch: 7}, ingressRuntime: runtime, ingress: &stableIngressWorker{life: ctx, session: request.Session}}
	manager.attachments[source] = attachment
	service := &bossReportTestService{controller: controller, manager: manager, attachment: attachment, db: db, request: request}
	report := func() error {
		return controller.WithIngressControl(ctx, func() error {
			return manager.reportManagedBossPromptUnderControl(ctx, controller, service, source, target, request)
		})
	}
	attachment.mu.Lock()
	if err := report(); !errors.Is(err, errAgentPromptGateBusy) {
		t.Fatalf("busy source owner was accepted: %v", err)
	}
	attachment.mu.Unlock()
	attachment.ingress.session.Generation++
	if err := report(); err == nil {
		t.Fatal("changed ingress owner was accepted")
	}
	attachment.ingress.session = request.Session
	attachment.owner = &promptTestController{instance: instance}
	if err := report(); err == nil {
		t.Fatal("replaced controller was accepted")
	}
	attachment.owner = controller
	attachment.attachment.needsAck = true
	if err := report(); err == nil {
		t.Fatal("source awaiting acknowledgement was accepted")
	}
	attachment.attachment.needsAck = false
	service.loseReply = true
	if err := report(); err == nil || service.reports != 1 {
		t.Fatalf("lost host reply: reports=%d, %v", service.reports, err)
	}
	if err := report(); err != nil || service.reports != 1 {
		t.Fatalf("completed host result replay: reports=%d, %v", service.reports, err)
	}
	service.completed = false
	if err := report(); err != nil || service.reports != 2 {
		t.Fatalf("forwarded result report and confirmation: reports=%d, %v", service.reports, err)
	}
	service.completed = false
	service.badConfirmation = true
	if err := report(); err == nil || service.reports != 3 {
		t.Fatalf("changed host confirmation was accepted: reports=%d, %v", service.reports, err)
	}
	service.badConfirmation = false
	if err := report(); err != nil || service.reports != 3 {
		t.Fatalf("confirmation retry duplicated report: reports=%d, %v", service.reports, err)
	}
}
