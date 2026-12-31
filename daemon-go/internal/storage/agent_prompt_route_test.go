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

type promptTestController struct {
	instance string
	held     bool
	pending  runtimeipc.PendingRequestSet
}

func (c *promptTestController) PendingRequestSet(_ context.Context, _ uint64, _ runtimeipc.SessionRef) (runtimeipc.PendingRequestSet, error) {
	return c.pending, nil
}

func (c *promptTestController) Identity() (string, string) { return "test", c.instance }
func (c *promptTestController) Grant() runtimeipc.ControlGrant {
	return runtimeipc.ControlGrant{Epoch: 7}
}
func (c *promptTestController) Execute(context.Context, string, *runtimeipc.SessionRef, json.RawMessage) (runtimeipc.CommandReceipt, error) {
	return runtimeipc.CommandReceipt{}, errors.New("unexpected runtime command")
}
func (c *promptTestController) WithIngressControl(_ context.Context, run func() error) error {
	if c.held {
		return errors.New("controller already held")
	}
	c.held = true
	defer func() { c.held = false }()
	return run()
}

type promptTestInspector struct {
	controller *promptTestController
	observed   *runtimeipc.InspectedIngress
}

func (i *promptTestInspector) ServiceIngressInspect(_ context.Context, epoch uint64, session runtimeipc.SessionRef, request string) (*runtimeipc.InspectedIngress, error) {
	if !i.controller.held || epoch != 7 || session != i.observed.Request.Session || request != i.observed.Request.RequestID {
		return nil, errors.New("inspection without current controller")
	}
	return i.observed, nil
}

func TestAgentPromptRouteCertification(t *testing.T) {
	for _, tc := range []struct {
		name                                                                                                                                                                      string
		same, dirty, dirtySource, dirtyTarget, missingTarget, staleTarget, targetNoLink, targetLinkOnly, queueSideEffect, receiptSideEffect, authSideEffect, finishSideEffect, ok bool
	}{
		{name: "two routes", ok: true},
		{name: "same route", same: true, ok: true},
		{name: "already dirty", dirty: true, ok: true},
		{name: "dirty source", dirtySource: true, ok: true},
		{name: "dirty target", dirtyTarget: true, ok: true},
		{name: "idle target", targetNoLink: true, ok: true},
		{name: "target link without route", targetLinkOnly: true},
		{name: "missing target proof", missingTarget: true},
		{name: "stale target epoch", staleTarget: true},
		{name: "queue side effect", queueSideEffect: true},
		{name: "receipt side effect", receiptSideEffect: true},
		{name: "authority side effect", authSideEffect: true},
		{name: "certification side effect", finishSideEffect: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			if tc.name == "two routes" {
				// Exercise ordinary queue and steer admission after a Boss
				// admission has upgraded the shared binding table.
				if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_agent_prompt_admissions (request_id TEXT PRIMARY KEY, source_task TEXT NOT NULL, target_task TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, grant_id TEXT NOT NULL, class TEXT NOT NULL, subject_json TEXT NOT NULL, deadline_ms TEXT NOT NULL, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, epoch TEXT NOT NULL, admission_kind TEXT NOT NULL DEFAULT 'ordinary')`); err != nil {
					t.Fatal(err)
				}
			}
			const source = "10000000-0000-4000-8000-000000000001"
			const other = "10000000-0000-4000-8000-000000000002"
			target := other
			if tc.same {
				target = source
			}
			for _, task := range []string{source, other} {
				columns := SessionColumns{ID: task, ProjectID: "10000000-0000-4000-8000-000000000003", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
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
			}
			const instance = "10000000-0000-4000-8000-000000000004"
			const sourceRuntime = "10000000-0000-4000-8000-000000000005"
			const targetRuntime = "10000000-0000-4000-8000-000000000006"
			sourceLink := StableLink{SessionID: source, Namespace: "test", RuntimeSessionID: "10000000-0000-4000-8000-000000000007", RuntimeInstance: instance, Generation: 1, Status: "live"}
			targetLink := StableLink{SessionID: other, Namespace: "test", RuntimeSessionID: "10000000-0000-4000-8000-000000000008", RuntimeInstance: instance, Generation: 1, Status: "live"}
			for _, pair := range []struct {
				link    StableLink
				runtime string
			}{{sourceLink, sourceRuntime}, {targetLink, targetRuntime}} {
				if pair.link.SessionID == other && tc.targetNoLink {
					continue
				}
				if err := SaveStableLink(ctx, conn, pair.link); err != nil {
					t.Fatal(err)
				}
				if pair.link.SessionID == other && tc.targetLinkOnly {
					continue
				}
				if err := writeStableDaemonRoute(ctx, conn, pair.link, pair.runtime, 7, false); err != nil {
					t.Fatal(err)
				}
				if err := writeStableDaemonRoute(ctx, conn, pair.link, pair.runtime, 7, true); err != nil {
					t.Fatal(err)
				}
			}
			if tc.dirty {
				if _, err := conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='dirty' WHERE task_id IN (?,?)`, source, target); err != nil {
					t.Fatal(err)
				}
			}
			if tc.dirtySource || tc.dirtyTarget {
				task := source
				if tc.dirtyTarget {
					task = target
				}
				if _, err := conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='dirty' WHERE task_id=?`, task); err != nil {
					t.Fatal(err)
				}
			}
			if tc.queueSideEffect {
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER extra_queue AFTER UPDATE ON session_details BEGIN UPDATE sessions SET title=title WHERE id=NEW.session_id; END`); err != nil {
					t.Fatal(err)
				}
			}
			if tc.receiptSideEffect {
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER extra_receipt AFTER INSERT ON stable_runtime_receipts BEGIN UPDATE sessions SET title=title; END`); err != nil {
					t.Fatal(err)
				}
			}
			if tc.finishSideEffect {
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER extra_finish AFTER UPDATE ON go_stable_daemon_routes WHEN NEW.state='active' BEGIN UPDATE sessions SET title=title WHERE id=NEW.task_id; END`); err != nil {
					t.Fatal(err)
				}
			}
			live, err := LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			manager := NewStableRuntimeManager(live, nil)
			manager.attachments[source] = &ManagedStableAttachment{manager: manager, taskID: source, owner: &orderedPromptOwner{}, attachment: &StableAttachment{live: live, row: sourceLink, epoch: 7}}
			if !tc.targetNoLink && !tc.targetLinkOnly {
				manager.attachments[other] = &ManagedStableAttachment{manager: manager, taskID: other, owner: &orderedPromptOwner{}, attachment: &StableAttachment{live: live, row: targetLink, epoch: 7}}
			}
			active, expiry := true, uint64(20000)
			const requestID = "10000000-0000-4000-8000-000000000009"
			request := runtimeipc.ForwardedRequest{RequestID: requestID, Session: runtimeipc.SessionRef{SessionID: sourceLink.RuntimeSessionID, Generation: 1}, GrantID: "10000000-0000-4000-8000-000000000010", Class: "cli", Subject: json.RawMessage(`{"type":"agentPrompt","taskId":"` + target + `","prompt":"hello","delivery":"queue"}`), DeadlineMS: 10000}
			observed := &runtimeipc.InspectedIngress{Request: request, Forwarded: true, Disposition: json.RawMessage(`{"state":"forwarded"}`), GrantAuthorized: &active, GrantExpiresAtMS: &expiry}
			cert := &agentPromptRouteCertification{source: agentPromptRouteProof{link: sourceLink, runtime: sourceRuntime, epoch: 7}}
			if !tc.same && !tc.missingTarget && !tc.targetNoLink && !tc.targetLinkOnly {
				targetProof := agentPromptRouteProof{link: targetLink, runtime: targetRuntime, epoch: 7}
				if tc.staleTarget {
					targetProof.epoch = 6
				}
				cert.target = &targetProof
			}
			authorize := func(ctx context.Context, conn *sql.Conn) error {
				if tc.authSideEffect {
					_, err := conn.ExecContext(ctx, `UPDATE sessions SET title=title WHERE id=?`, source)
					return err
				}
				return nil
			}
			err = manager.withAgentPromptOwners(ctx, source, target, func(sender, recipient *ManagedStableAttachment) error {
				if sender.attachment.row != cert.source.link || (cert.target != nil && (recipient == nil || recipient.attachment.row != cert.target.link)) {
					return errors.New("test route proof did not match locked owner")
				}
				_, err := live.commitCertifiedAgentPromptQueue(ctx, source, target, "test", instance, 7, func() uint64 { return 1000 }, observed, authorize, cert)
				return err
			})
			if (err == nil) != tc.ok {
				t.Fatalf("commit: %v", err)
			}
			if tc.queueSideEffect || tc.receiptSideEffect || tc.authSideEffect || tc.finishSideEffect {
				if err == nil || !strings.Contains(err.Error(), "unexpected write effects") {
					t.Fatalf("side effect was not rejected by write accounting: %v", err)
				}
			}
			var count int
			if e := conn.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?`, requestID).Scan(&count); e != nil {
				t.Fatal(e)
			}
			if (count == 1) != tc.ok {
				t.Fatalf("receipt count: %d", count)
			}
			for _, task := range []string{source, target} {
				if task == target && (tc.targetNoLink || tc.targetLinkOnly) {
					continue
				}
				var state string
				if e := conn.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, task).Scan(&state); e != nil {
					t.Fatal(e)
				}
				want := "active"
				if tc.dirty || (tc.dirtySource && task == source) || (tc.dirtyTarget && task == target) {
					want = "dirty"
				}
				if state != want {
					t.Fatalf("route state: %s want %s (commit %v)", state, want, err)
				}
			}
			if tc.ok && !tc.targetNoLink {
				steerRequest := request
				steerRequest.RequestID = "10000000-0000-4000-8000-000000000016"
				steerRequest.Subject = json.RawMessage(`{"type":"agentPrompt","taskId":"` + target + `","prompt":"private steer","delivery":"steer"}`)
				steerObserved := *observed
				steerObserved.Request = steerRequest
				steerLink := targetLink
				if tc.same {
					steerLink = sourceLink
				}
				intent := agentSteerIntent{Request: steerRequest, Source: source, Target: target, Namespace: "test", Instance: instance, TargetSession: runtimeipc.SessionRef{SessionID: steerLink.RuntimeSessionID, Generation: steerLink.Generation}, Command: "10000000-0000-4000-8000-000000000017", Delivery: "10000000-0000-4000-8000-000000000018", Turn: "10000000-0000-4000-8000-000000000019", Input: "sender envelope\n\nprivate steer", Epoch: 7}
				prepare := func(authority func(context.Context, *sql.Conn) error) error {
					return prepareCertifiedAgentSteer(ctx, db, intent, &steerObserved, func() uint64 { return 1000 }, authority, cert)
				}
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_steer_receipt BEFORE INSERT ON stable_runtime_receipts WHEN NEW.request_id='10000000-0000-4000-8000-000000000016' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
					t.Fatal(err)
				}
				if err := prepare(authorize); err == nil {
					t.Fatal("failed receipt left a prepared steer")
				}
				if _, err := conn.ExecContext(ctx, `DROP TRIGGER reject_steer_receipt`); err != nil {
					t.Fatal(err)
				}
				var steerTable bool
				if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_intents')`).Scan(&steerTable); err != nil || steerTable {
					t.Fatalf("failed admission persisted intent: %v %v", steerTable, err)
				}
				deniedSteer := false
				steerObserved.GrantAuthorized = &deniedSteer
				if err := prepare(authorize); !errors.Is(err, errAgentPromptIngressUncertain) {
					t.Fatalf("revoked steer grant: %v", err)
				}
				steerObserved.GrantAuthorized = &active
				steerObserved.Request.GrantID = "10000000-0000-4000-8000-000000000020"
				if err := prepare(authorize); !errors.Is(err, errAgentPromptIngressUncertain) {
					t.Fatalf("changed steer request: %v", err)
				}
				steerObserved.Request = steerRequest
				proof := cert.target
				if tc.same {
					proof = &cert.source
				}
				proof.epoch = 6
				if err := prepare(authorize); err == nil {
					t.Fatal("stale steer target was accepted")
				}
				proof.epoch = 7
				ticks := 0
				if err := prepareCertifiedAgentSteer(ctx, db, intent, &steerObserved, func() uint64 {
					ticks++
					if ticks == 1 {
						return 1000
					}
					return 10000
				}, authorize, cert); !errors.Is(err, errAgentPromptIngressUncertain) {
					t.Fatalf("expired steer admission: %v", err)
				}
				if err := prepare(func(ctx context.Context, conn *sql.Conn) error {
					_, err := conn.ExecContext(ctx, `UPDATE sessions SET title=title WHERE id=?`, target)
					return err
				}); err == nil || !strings.Contains(err.Error(), "unexpected write effects") {
					t.Fatalf("authority write was not rejected: %v", err)
				}
				if err := prepare(authorize); err != nil {
					t.Fatalf("steer admission: %v", err)
				}
				var phase, ingressOutcome string
				if err := conn.QueryRowContext(ctx, `SELECT i.phase,r.outcome FROM go_stable_agent_steer_intents i JOIN stable_runtime_receipts r ON r.request_id=i.request_id WHERE i.request_id=?`, steerRequest.RequestID).Scan(&phase, &ingressOutcome); err != nil || phase != "prepared" || ingressOutcome != string(stableIngressPending) {
					t.Fatalf("steer admission pair: %s %s %v", phase, ingressOutcome, err)
				}
				for _, task := range []string{source, target} {
					var state string
					want := "active"
					if tc.dirty || (tc.dirtySource && task == source) || (tc.dirtyTarget && task == target) {
						want = "dirty"
					}
					if err := conn.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, task).Scan(&state); err != nil || state != want {
						t.Fatalf("steer route %s: %s want %s: %v", task, state, want, err)
					}
				}
				// The other branch below keeps using the live snapshots. Exercise
				// persisted turn projection on the independent route cases.
				if tc.name != "two routes" {
					intent.ProductTurn = "10000000-0000-4000-8000-000000000025"
					attempt := func() error {
						return beginCertifiedAgentSteerAttempt(ctx, db, intent, &steerObserved, func() uint64 { return 1000 }, authorize, cert)
					}
					if err := attempt(); err == nil {
						t.Fatal("missing product mapping allowed steer attempt")
					}
					setTurn := func(status string) {
						t.Helper()
						if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
							t.Fatal(err)
						}
						turns, _ := json.Marshal([]map[string]any{{"id": intent.ProductTurn, "status": status}})
						if _, err := conn.ExecContext(ctx, `UPDATE session_details SET data=json_set(data,'$.turns',json(?)) WHERE session_id=?`, string(turns), target); err != nil {
							t.Fatal(err)
						}
						if err := recordStableRuntimeTurnProducts(ctx, conn, steerLink, map[string]string{intent.Turn: intent.ProductTurn}); err != nil {
							t.Fatal(err)
						}
						if !tc.dirty && !(tc.dirtySource && target == source) && !tc.dirtyTarget {
							if err := finishDaemonRouteWrite(ctx, conn, steerLink, 7, false); err != nil {
								t.Fatal(err)
							}
						}
						if _, err := conn.ExecContext(ctx, `COMMIT`); err != nil {
							t.Fatal(err)
						}
					}
					setTurn("completed")
					if err := attempt(); err == nil {
						t.Fatal("settled product turn allowed steer attempt")
					}
					setTurn("running")
					if _, err := conn.ExecContext(ctx, stableSettledTurnsSchema); err != nil {
						t.Fatal(err)
					}
					if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_settled_turns VALUES(?,?,?,?,?,?)`, target, instance, steerLink.RuntimeSessionID, steerLink.Generation, intent.Turn, 1); err != nil {
						t.Fatal(err)
					}
					if err := attempt(); err == nil {
						t.Fatal("settled runtime turn allowed steer attempt")
					}
					if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_settled_turns WHERE task_id=? AND turn_id=?`, target, intent.Turn); err != nil {
						t.Fatal(err)
					}
					wrongProduct := intent
					wrongProduct.ProductTurn = "10000000-0000-4000-8000-000000000026"
					if err := beginCertifiedAgentSteerAttempt(ctx, db, wrongProduct, &steerObserved, func() uint64 { return 1000 }, authorize, cert); err == nil {
						t.Fatal("wrong product turn allowed steer attempt")
					}
					if err := beginCertifiedAgentSteerAttempt(ctx, db, intent, &steerObserved, func() uint64 { return 1000 }, func(ctx context.Context, conn *sql.Conn) error {
						_, err := conn.ExecContext(ctx, `UPDATE sessions SET title=title WHERE id=?`, target)
						return err
					}, cert); err == nil || !strings.Contains(err.Error(), "unexpected write effects") {
						t.Fatalf("attempt authority mutation was not rejected: %v", err)
					}
					attemptTicks := 0
					if err := beginCertifiedAgentSteerAttempt(ctx, db, intent, &steerObserved, func() uint64 {
						attemptTicks++
						if attemptTicks == 1 {
							return 1000
						}
						return 10000
					}, authorize, cert); !errors.Is(err, errAgentPromptIngressUncertain) {
						t.Fatalf("expired steer attempt: %v", err)
					}
					if err := attempt(); err != nil {
						t.Fatalf("certified steer attempt: %v", err)
					}
					if err := attempt(); err == nil {
						t.Fatal("steer attempt was repeated")
					}
					var phase, product string
					if err := conn.QueryRowContext(ctx, `SELECT phase,product_turn_id FROM go_stable_agent_steer_intents WHERE request_id=?`, steerRequest.RequestID).Scan(&phase, &product); err != nil || phase != "attempting" || product != intent.ProductTurn {
						t.Fatalf("steer attempt binding: %s %s %v", phase, product, err)
					}
				}
			}
			if tc.name == "two routes" {
				controller := &promptTestController{instance: instance}
				sender, recipient := manager.attachments[source], manager.attachments[target]
				sender.owner, recipient.owner = controller, controller
				sender.ingress, sender.ingressRuntime = &stableIngressWorker{session: request.Session, life: context.Background()}, sourceRuntime
				secondRequest := request
				secondRequest.RequestID = "10000000-0000-4000-8000-000000000011"
				secondObserved := *observed
				secondObserved.Request = secondRequest
				inspector := &promptTestInspector{controller: controller, observed: &secondObserved}
				wrong := secondRequest
				wrong.GrantID = "10000000-0000-4000-8000-000000000012"
				if _, err := manager.commitManagedAgentPromptQueueWithInspector(ctx, controller, inspector, source, target, wrong, func() uint64 { return 1000 }, authorize); err == nil {
					t.Fatal("changed host request was accepted")
				}
				denied := false
				secondObserved.GrantAuthorized = &denied
				if _, err := manager.commitManagedAgentPromptQueueWithInspector(ctx, controller, inspector, source, target, secondRequest, func() uint64 { return 1000 }, authorize); err == nil {
					t.Fatal("revoked grant was accepted")
				}
				secondObserved.GrantAuthorized = &active
				if _, err := manager.commitManagedAgentPromptQueueWithInspector(ctx, controller, inspector, source, target, secondRequest, func() uint64 { return 20000 }, authorize); err == nil {
					t.Fatal("expired grant was accepted")
				}
				sender.attachment.needsAck = true
				if _, err := manager.commitManagedAgentPromptQueueWithInspector(ctx, controller, inspector, source, target, secondRequest, func() uint64 { return 1000 }, authorize); err == nil {
					t.Fatal("unreconciled source was accepted")
				}
				sender.attachment.needsAck = false
				sender.ingress.session.Generation++
				if _, err := manager.commitManagedAgentPromptQueueWithInspector(ctx, controller, inspector, source, target, secondRequest, func() uint64 { return 1000 }, authorize); err == nil {
					t.Fatal("stale ingress worker was accepted")
				}
				sender.ingress.session.Generation--
				closedLife, stopLife := context.WithCancel(context.Background())
				stopLife()
				sender.ingress.life = closedLife
				if _, err := manager.commitManagedAgentPromptQueueWithInspector(ctx, controller, inspector, source, target, secondRequest, func() uint64 { return 1000 }, authorize); err == nil {
					t.Fatal("retired ingress worker was accepted")
				}
				sender.ingress.life = context.Background()
				recipient.mu.Lock()
				_, busyErr := manager.commitManagedAgentPromptQueueWithInspector(ctx, controller, inspector, source, target, secondRequest, func() uint64 { return 1000 }, authorize)
				recipient.mu.Unlock()
				if !errors.Is(busyErr, errAgentPromptGateBusy) {
					t.Fatalf("busy target did not request retry: %v", busyErr)
				}
				recipient.attachment.epoch = 6
				if _, err := manager.commitManagedAgentPromptQueueWithInspector(ctx, controller, inspector, source, target, secondRequest, func() uint64 { return 1000 }, authorize); err == nil {
					t.Fatal("stale target owner was accepted")
				}
				recipient.attachment.epoch = 7
				recipient.owner = &promptTestController{instance: instance}
				if _, err := manager.commitManagedAgentPromptQueueWithInspector(ctx, controller, inspector, source, target, secondRequest, func() uint64 { return 1000 }, authorize); err == nil {
					t.Fatal("unfenced target controller was accepted")
				}
				recipient.owner = controller
				controller.pending = runtimeipc.PendingRequestSet{RuntimeInstance: instance, Session: runtimeipc.SessionRef{SessionID: targetLink.RuntimeSessionID, Generation: targetLink.Generation}, Status: "live", HighWater: targetLink.AppliedSeq, OpenTurns: []string{}}
				interrupt := secondRequest
				interrupt.RequestID = "10000000-0000-4000-8000-000000000014"
				interrupt.Subject = json.RawMessage(`{"type":"agentPrompt","taskId":"` + target + `","prompt":"interrupt"}`)
				interruptObserved := secondObserved
				interruptObserved.Request = interrupt
				inspector.observed = &interruptObserved
				commitInterrupt := func() error {
					_, err := manager.commitManagedAgentPromptQueueWithInspector(ctx, controller, inspector, source, target, interrupt, func() uint64 { return 1000 }, authorize)
					return err
				}
				recipient.attachment.gate.active = "10000000-0000-4000-8000-000000000015"
				if err = commitInterrupt(); !errors.Is(err, errAgentPromptSteerRequired) {
					t.Fatalf("active turn queued an interrupt: %v", err)
				}
				recipient.attachment.gate.active = ""
				recipient.attachment.gate.inherited = map[string]struct{}{"10000000-0000-4000-8000-000000000015": {}}
				if err = commitInterrupt(); !errors.Is(err, errAgentPromptSteerRequired) {
					t.Fatalf("inherited turn queued an interrupt: %v", err)
				}
				clear(recipient.attachment.gate.inherited)
				controller.pending.HighWater++
				if err = commitInterrupt(); !errors.Is(err, errAgentPromptGateBusy) {
					t.Fatalf("host-ahead target queued an interrupt: %v", err)
				}
				controller.pending.HighWater--
				controller.pending.OpenTurns = []string{"10000000-0000-4000-8000-000000000015"}
				if err = commitInterrupt(); !errors.Is(err, errAgentPromptSteerRequired) {
					t.Fatalf("host open turn queued an interrupt: %v", err)
				}
				controller.pending.OpenTurns = []string{}
				if e := conn.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?`, interrupt.RequestID).Scan(&count); e != nil || count != 0 {
					t.Fatalf("active interrupt left a receipt: %d: %v", count, e)
				}
				if err = commitInterrupt(); err != nil {
					t.Fatalf("idle interrupt did not queue: %v", err)
				}
				inspector.observed = &secondObserved
				settingsRoot := t.TempDir()
				settings, err := OpenPartialSettingsOwner(ctx, filepath.Join(settingsRoot, "settings.json"), nil, PartialDaemonSettingsCodec{}, &SecretStore{dir: filepath.Join(settingsRoot, "secrets")}, nil)
				if err != nil {
					t.Fatal(err)
				}
				commitAuthorized := func() error {
					return controller.WithIngressControl(ctx, func() error {
						_, err := manager.commitAuthorizedAgentPromptQueueUnderControl(ctx, settings, controller, inspector, source, target, secondRequest, func() uint64 { return 1000 }, func(ctx context.Context, conn *sql.Conn) error {
							if settings.mu.TryLock() {
								settings.mu.Unlock()
								return errors.New("settings authority was not fenced")
							}
							return authorize(ctx, conn)
						})
						return err
					})
				}
				if err = commitAuthorized(); err == nil {
					t.Fatal("disabled agent tools allowed prompt admission")
				}
				if err = settings.Replace(ctx, []byte(`{"agent_tools_enabled":true}`), nil); err != nil {
					t.Fatal(err)
				}
				senderSnapshot, senderColumns, err := live.BeginSessionUpdate(ctx, source)
				if err != nil {
					t.Fatal(err)
				}
				steerRequest := request
				steerRequest.RequestID = "10000000-0000-4000-8000-000000000021"
				steerRequest.Subject = json.RawMessage(`{"type":"agentPrompt","taskId":"` + target + `","prompt":"managed steer","delivery":"steer"}`)
				steerObserved := *observed
				steerObserved.Request = steerRequest
				inspector.observed = &steerObserved
				const turn = "10000000-0000-4000-8000-000000000022"
				controller.pending.OpenTurns = []string{turn}
				recipient.attachment.gate.active = turn
				managedSteer := func(authority func(context.Context, *sql.Conn) error) (*agentSteerIntent, error) {
					var prepared *agentSteerIntent
					err := controller.WithIngressControl(ctx, func() error {
						var err error
						prepared, err = manager.prepareManagedAgentSteerUnderControl(ctx, settings, controller, inspector, source, target, steerRequest, "10000000-0000-4000-8000-000000000023", "10000000-0000-4000-8000-000000000024", func() uint64 { return 1000 }, authority)
						return err
					})
					return prepared, err
				}
				controller.pending.HighWater++
				if _, err = managedSteer(authorize); !errors.Is(err, errAgentPromptGateBusy) {
					t.Fatalf("host-ahead steer: %v", err)
				}
				controller.pending.HighWater--
				controller.pending.OpenTurns = []string{}
				if _, err = managedSteer(authorize); !errors.Is(err, errAgentPromptSteerRequired) {
					t.Fatalf("missing open turn: %v", err)
				}
				controller.pending.OpenTurns = []string{turn}
				prepared, err := managedSteer(func(ctx context.Context, conn *sql.Conn) error {
					if settings.mu.TryLock() {
						settings.mu.Unlock()
						return errors.New("settings gate is not held")
					}
					changed := cloneSession(senderSnapshot)
					changed["title"] = json.RawMessage(`"changed"`)
					if err := live.StageSessionUpdate(senderSnapshot, changed, senderColumns); !errors.Is(err, ErrSessionWriteConflict) {
						return errors.New("sender metadata was not reserved")
					}
					return authorize(ctx, conn)
				})
				if err != nil || prepared == nil || prepared.Turn != turn || !strings.Contains(prepared.Input, `"task"`) || !strings.HasSuffix(prepared.Input, "\n\nmanaged steer") {
					t.Fatalf("managed steer preparation: %+v %v", prepared, err)
				}
				recipient.attachment.gate.active = ""
				controller.pending.OpenTurns = []string{}
				inspector.observed = &secondObserved
				settings.mu.Lock()
				err = commitAuthorized()
				settings.mu.Unlock()
				if !errors.Is(err, errAgentPromptGateBusy) {
					t.Fatalf("busy settings did not request retry: %v", err)
				}
				if err = commitAuthorized(); err != nil {
					t.Fatalf("managed prompt commit: %v", err)
				}
				if e := conn.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?`, secondRequest.RequestID).Scan(&count); e != nil || count != 1 {
					t.Fatalf("managed receipt count %d: %v", count, e)
				}
				thirdRequest := request
				thirdRequest.RequestID = "10000000-0000-4000-8000-000000000013"
				thirdObserved := *observed
				thirdObserved.Request = thirdRequest
				inspector.observed = &thirdObserved
				wakes, reports := 0, 0
				wakeFailure := errors.New("target pump unavailable")
				reportFailure := errors.New("host report lost")
				failReport := false
				serve := func(failWake bool, selected string) error {
					return controller.WithIngressControl(ctx, func() error {
						return manager.serveAgentPromptUnderControl(ctx, settings, controller, inspector, source, selected, thirdRequest, func() uint64 { return 1000 }, authorize, nil, func(got string) error {
							if got != target {
								return errors.New("wrong target wake")
							}
							wakes++
							if failWake {
								return wakeFailure
							}
							other, err := db.Conn(ctx)
							if err != nil {
								return err
							}
							defer other.Close()
							if _, err = other.ExecContext(ctx, `PRAGMA busy_timeout=0`); err != nil {
								return err
							}
							if _, err = other.ExecContext(ctx, `BEGIN IMMEDIATE`); err == nil {
								_, _ = other.ExecContext(ctx, `ROLLBACK`)
								return errors.New("deletion was not fenced during wake")
							}
							return nil
						}, func(outcome json.RawMessage) error {
							if string(outcome) != `{"outcome":"completed","result":{"type":"ack"}}` {
								return errors.New("wrong agent prompt receipt")
							}
							if failReport {
								return reportFailure
							}
							reports++
							return nil
						})
					})
				}
				if err = serve(true, target); !errors.Is(err, wakeFailure) || reports != 0 || wakes != 1 {
					t.Fatalf("unavailable target was acknowledged: %v", err)
				}
				if err = settings.Replace(ctx, []byte(`{"agent_tools_enabled":false}`), nil); err != nil {
					t.Fatal(err)
				}
				if err = serve(false, source); err == nil || wakes != 1 || reports != 0 {
					t.Fatal("receipt replay woke a different target")
				}
				if err = serve(false, target); err != nil || wakes != 2 || reports != 1 {
					t.Fatalf("committed prompt was not recovered: %v", err)
				}
				failReport = true
				if err = serve(false, target); !errors.Is(err, reportFailure) || wakes != 3 || reports != 1 {
					t.Fatalf("lost host report was not retained: %v", err)
				}
				failReport = false
				if err = serve(false, target); err != nil || wakes != 4 || reports != 2 {
					t.Fatalf("lost host report was not retried: %v", err)
				}
				current, err := live.Get(target)
				if err != nil || strings.Count(string(current["queued_messages"]), thirdRequest.RequestID) != 1 {
					t.Fatalf("receipt replay duplicated queued prompt: %v", err)
				}
				claimed, err := claimStableDaemonRouteEpoch(ctx, conn, "test", instance, 8)
				if err != nil || claimed != 2 {
					t.Fatalf("recover routes at next epoch: claimed %d: %v", claimed, err)
				}
			}
		})
	}
}
