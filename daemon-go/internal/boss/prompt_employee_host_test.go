//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	osexec "os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// This exercises host evidence and atomic storage, not the unfinished Boss
// service, production authorization, route certification, or scheduling.
func TestQueuedBossPromptReceiptAgainstRustHost(t *testing.T) {
	binaryPath := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binaryPath == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	hostRoot := filepath.Join(t.TempDir(), "host")
	if err := os.Mkdir(hostRoot, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := osexec.Command(binaryPath, "--root", hostRoot, "--namespace", "go-boss-queue", "--enable-fake-devin")
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	type socketIdentity struct {
		path string
		info os.FileInfo
	}
	var sockets []socketIdentity
	defer func() {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
		for _, socket := range sockets {
			if current, err := os.Lstat(socket.path); err == nil && current.Mode()&os.ModeSocket != 0 && os.SameFile(socket.info, current) {
				_ = os.Remove(socket.path)
			}
		}
	}()
	var endpoint runtimeipc.Endpoint
	for {
		var err error
		endpoint, err = runtimeipc.ReadEndpoint(hostRoot)
		if err == nil {
			for _, path := range []string{endpoint.Socket} {
				if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, socketIdentity{path, info})
				}
			}
			if endpoint.EmergencySocket != nil {
				if info, err := os.Lstat(*endpoint.EmergencySocket); err == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, socketIdentity{*endpoint.EmergencySocket, info})
				}
			}
			break
		}
		if ctx.Err() != nil {
			t.Fatal("runtime fixture did not start")
		}
		time.Sleep(10 * time.Millisecond)
	}
	identityData, err := os.ReadFile(filepath.Join(hostRoot, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct{ Controller string }
	if json.Unmarshal(identityData, &identity) != nil || identity.Controller == "" {
		t.Fatal("runtime fixture identity unavailable")
	}
	registry := &runtimeipc.ControllerRegistry{}
	controller, err := registry.Get(ctx, hostRoot, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	defer controller.Stop()
	const source = "10000000-0000-4000-8000-000000000001"
	const target = "10000000-0000-4000-8000-000000000002"
	const hostSession = "10000000-0000-4000-8000-000000000003"
	const requestID = "10000000-0000-4000-8000-000000000004"
	const project = "10000000-0000-4000-8000-000000000005"
	ref := runtimeipc.SessionRef{SessionID: hostSession, Generation: 1}
	if _, err = controller.Execute(ctx, "10000000-0000-4000-8000-000000000006", nil, json.RawMessage(`{"op":"admitSession","sessionId":"`+hostSession+`","adapter":"devin","launch":{"binary":"/fixture/devin","cwd":"/tmp","approvalPolicy":"untrusted","sandbox":"read-only"},"requested":{"options":null}}`)); err != nil {
		t.Fatal(err)
	}
	root := t.TempDir()
	directoryOwner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer directoryOwner.Close()
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_journal_mode=WAL&_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	migrations, err := storage.LoadMigrations(os.DirFS("../../../db"), "migrations")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = storage.ApplyMigrations(ctx, conn, migrations); err != nil {
		t.Fatal(err)
	}
	state := fmt.Sprintf(`{"identity":{"id":%q},"sessionId":%q,"revision":10,"employees":[{"sessionId":%q,"supervisorId":%q,"state":"queued","ticket":{"pendingPrompts":[]}}]}`, project, source, target, source)
	if _, err = SaveSnapshot(ctx, db, nil, []byte(state)); err != nil {
		t.Fatal(err)
	}
	namespace, instance := controller.Identity()
	link := storage.StableLink{SessionID: source, Namespace: namespace, RuntimeSessionID: hostSession, RuntimeInstance: instance, Generation: 1, Status: "live"}
	if err = storage.SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	columns := storage.SessionColumns{ID: source, ProjectID: project, Title: "Boss", Provider: "devin", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	session, err := storage.ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(session, "detail_loaded")
	session["messages"] = []any{}
	sessionRaw, err := json.Marshal(session)
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if err = json.Unmarshal(sessionRaw, &fields); err != nil {
		t.Fatal(err)
	}
	write, err := storage.PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err = write.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	manager := storage.NewStableRuntimeManager(live, registry)
	attachment, err := manager.Reattach(ctx, source, hostRoot, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	defer attachment.Close()
	const sourceRuntime = "10000000-0000-4000-8000-000000000007"
	if err = attachment.PrepareDaemonRoute(ctx, sourceRuntime); err != nil {
		t.Fatal(err)
	}
	if err = attachment.ActivateDaemonRoute(ctx, sourceRuntime); err != nil {
		t.Fatal(err)
	}
	stream, err := controller.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	grant, err := stream.IssueGrant(ctx, controller.Grant().Epoch, ref, 60000)
	_ = stream.Close()
	if err != nil {
		t.Fatal(err)
	}
	agent, err := net.Dial("unix", endpoint.Socket)
	if err != nil {
		t.Fatal(err)
	}
	defer agent.Close()
	call := func(value any) json.RawMessage {
		t.Helper()
		raw, err := json.Marshal(value)
		if err != nil {
			t.Fatal(err)
		}
		var size [4]byte
		binary.BigEndian.PutUint32(size[:], uint32(len(raw)))
		if _, err = agent.Write(append(size[:], raw...)); err != nil {
			t.Fatal(err)
		}
		if _, err = io.ReadFull(agent, size[:]); err != nil {
			t.Fatal(err)
		}
		raw = make([]byte, binary.BigEndian.Uint32(size[:]))
		if _, err = io.ReadFull(agent, raw); err != nil {
			t.Fatal(err)
		}
		return raw
	}
	if reply := call(map[string]any{"namespace": endpoint.Namespace, "auth": map[string]any{"role": "agent", "grant": grant}}); !strings.Contains(string(reply), `"response":"ok"`) {
		t.Fatal("fixture agent authentication failed")
	}
	if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": requestID, "class": "cli", "subject": map[string]any{"type": "agentPrompt", "taskId": target, "prompt": "follow-up", "delivery": "queue"}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
		t.Fatal("fixture request was not forwarded")
	}
	gate, err := NewPromptAuthorityGate(directoryOwner)
	if err != nil {
		t.Fatal(err)
	}
	service, err := controller.OpenServiceStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer service.Close()
	requests, err := service.ServiceDrain(ctx, controller.Grant().Epoch, 1000)
	if err != nil || len(requests) != 1 || requests[0].RequestID != requestID {
		t.Fatalf("fixture did not drain one request: %v", err)
	}
	request := requests[0]
	if _, err = conn.ExecContext(ctx, `PRAGMA synchronous=FULL`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_boss_receipt BEFORE INSERT ON stable_runtime_receipts BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	mutations := 0
	sourceEffect, mutationEffect := "", ""
	admit := func(report, tamper bool, expireAt int) (json.RawMessage, bool, error) {
		var outcome json.RawMessage
		var found bool
		err := controller.WithIngressControl(ctx, func() error {
			observed, err := service.ServiceIngressInspect(ctx, controller.Grant().Epoch, ref, requestID)
			if err != nil {
				return err
			}
			lease, err := gate.TryObserve()
			if err != nil {
				return err
			}
			defer lease.Close()
			if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
				return err
			}
			defer conn.ExecContext(context.Background(), `ROLLBACK`)
			candidate := request
			if tamper {
				candidate.GrantID = "10000000-0000-4000-8000-000000000099"
			}
			ticks := 0
			clock := func() uint64 {
				ticks++
				if expireAt > 0 && ticks >= expireAt {
					return request.DeadlineMS
				}
				return uint64(time.Now().UnixMilli())
			}
			outcome, found, err = storage.ExperimentalBossPromptReceipt(ctx, conn, source, target, namespace, instance, controller.Grant().Epoch, candidate, observed, clock, func(ctx context.Context, conn *sql.Conn) error {
				if sourceEffect != "" {
					if _, err := conn.ExecContext(ctx, sourceEffect); err != nil {
						return err
					}
				}
				current, err := storage.LoadStableLink(ctx, conn, source)
				if err != nil || current == nil || *current != link {
					return fmt.Errorf("fixture source link changed: %w", err)
				}
				return nil
			}, func(ctx context.Context, conn *sql.Conn, prompt string) (bool, error) {
				mutations++
				if mutationEffect != "" {
					if _, err := conn.ExecContext(ctx, mutationEffect); err != nil {
						return false, err
					}
				}
				return lease.AppendQueuedEmployeePromptInTransaction(ctx, conn, source, target, prompt, func(context.Context, *sql.Conn, PromptRoute) error { return nil })
			})
			if err != nil || !found {
				return err
			}
			if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
				return err
			}
			if report {
				// Never tell the host before the durable receipt commits. Reserve
				// the writer again and verify the fixture evidence before reporting.
				if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
					return err
				}
				stored, err := storage.ExperimentalBossPromptReceiptForReport(ctx, conn, link, sourceRuntime, controller.Grant().Epoch, request, observed, func(ctx context.Context, conn *sql.Conn) error {
					current, err := storage.LoadStableLink(ctx, conn, source)
					if err != nil || current == nil || *current != link {
						return fmt.Errorf("fixture source link changed before report: %v", err)
					}
					return nil
				})
				if err != nil || string(stored) != string(outcome) {
					return fmt.Errorf("fixture committed receipt changed: %v", err)
				}
				if _, err = service.ServiceResult(ctx, controller.Grant().Epoch, requestID, outcome); err != nil {
					return err
				}
				confirmed, err := service.ServiceIngressInspect(ctx, controller.Grant().Epoch, ref, requestID)
				if err != nil || confirmed == nil {
					return fmt.Errorf("fixture host completion unavailable: %v", err)
				}
				var disposition struct {
					State  string `json:"state"`
					Result struct {
						Type string `json:"type"`
					} `json:"result"`
				}
				if json.Unmarshal(confirmed.Disposition, &disposition) != nil || disposition.State != "completed" || disposition.Result.Type != "ack" {
					return errors.New("fixture host did not retain the completed result")
				}
				if _, err = storage.ExperimentalBossPromptReceiptForReport(ctx, conn, link, sourceRuntime, controller.Grant().Epoch, request, confirmed, func(context.Context, *sql.Conn) error { return nil }); err != nil {
					return fmt.Errorf("fixture completed-result recovery: %w", err)
				}
				_, err = conn.ExecContext(ctx, `COMMIT`)
				return err
			}
			return nil
		})
		return outcome, found, err
	}
	if _, _, err = admit(false, false, 0); err == nil {
		t.Fatal("injected receipt failure was accepted")
	}
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil || strings.Contains(string(raw), "follow-up") {
		t.Fatalf("failed receipt changed the ticket: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_boss_receipt`); err != nil {
		t.Fatal(err)
	}
	sourceEffect = `UPDATE sessions SET title=title`
	if _, _, err = admit(false, false, 0); err == nil {
		t.Fatal("source validation write was accepted")
	}
	sourceEffect = ""
	for _, effect := range []string{`UPDATE sessions SET title=title`, `CREATE TABLE injected_boss_effect(value TEXT)`} {
		mutationEffect = effect
		if _, _, err = admit(false, false, 0); err == nil {
			t.Fatal("uncertified Boss mutation effect was accepted")
		}
	}
	mutationEffect = ""
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER ignore_boss_receipt BEFORE INSERT ON stable_runtime_receipts BEGIN SELECT RAISE(IGNORE); END`); err != nil {
		t.Fatal(err)
	}
	if _, _, err = admit(false, false, 0); err == nil {
		t.Fatal("ignored Boss receipt was accepted")
	}
	raw, _, err = ReadSnapshot(ctx, db)
	if err != nil || strings.Contains(string(raw), "follow-up") {
		t.Fatalf("ignored receipt changed the ticket: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER ignore_boss_receipt`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TABLE go_stable_agent_prompt_admissions (request_id TEXT PRIMARY KEY, source_task TEXT NOT NULL, target_task TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, grant_id TEXT NOT NULL, class TEXT NOT NULL, subject_json TEXT NOT NULL, deadline_ms TEXT NOT NULL, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, epoch TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER ignore_boss_marker BEFORE INSERT ON go_stable_agent_prompt_admissions BEGIN SELECT RAISE(IGNORE); END`); err != nil {
		t.Fatal(err)
	}
	if _, _, err = admit(false, false, 0); err == nil {
		t.Fatal("ignored Boss receipt marker was accepted")
	}
	raw, _, err = ReadSnapshot(ctx, db)
	if err != nil || strings.Contains(string(raw), "follow-up") {
		t.Fatalf("ignored marker changed the ticket: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER ignore_boss_marker`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER extra_boss_receipt_effect AFTER INSERT ON go_stable_agent_prompt_admissions BEGIN UPDATE sessions SET title=title; END`); err != nil {
		t.Fatal(err)
	}
	if _, _, err = admit(false, false, 0); err == nil {
		t.Fatal("unexpected receipt side effect was accepted")
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER extra_boss_receipt_effect`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `ALTER TABLE go_stable_agent_prompt_admissions ADD COLUMN admission_kind TEXT NOT NULL DEFAULT 'ordinary'`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_prompt_admissions VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)`, requestID, source, target, hostSession, 1, request.GrantID, request.Class, string(request.Subject), fmt.Sprint(request.DeadlineMS), namespace, instance, fmt.Sprint(controller.Grant().Epoch), "boss-ticket-v1"); err != nil {
		t.Fatal(err)
	}
	if _, _, err = admit(false, false, 0); err == nil {
		t.Fatal("orphaned Boss receipt marker was accepted")
	}
	if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_agent_prompt_admissions WHERE request_id=?`, requestID); err != nil {
		t.Fatal(err)
	}
	if _, _, err = admit(false, false, 2); err == nil {
		t.Fatal("expired request committed its ticket")
	}
	raw, _, err = ReadSnapshot(ctx, db)
	if err != nil || strings.Contains(string(raw), "follow-up") {
		t.Fatalf("expired request changed the ticket: %v", err)
	}
	if _, _, err = admit(false, false, 3); err == nil {
		t.Fatal("request expiring after receipt insertion was committed")
	}
	var receiptCount int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_receipts WHERE request_id=?`, requestID).Scan(&receiptCount); err != nil || receiptCount != 0 {
		t.Fatalf("expired receipt survived rollback: %d, %v", receiptCount, err)
	}
	var routeState string
	if err = conn.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, source).Scan(&routeState); err != nil || routeState != "active" {
		t.Fatalf("failed admission changed route: %q, %v", routeState, err)
	}
	outcome, found, err := admit(false, false, 0)
	if err != nil || !found || !strings.Contains(string(outcome), `"outcome":"completed"`) {
		t.Fatalf("receipt admission failed: %v", err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, source).Scan(&routeState); err != nil || routeState != "invalid" {
		t.Fatalf("Boss admission did not invalidate the managed route: %q, %v", routeState, err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_prompt_admissions SET admission_kind='ordinary' WHERE request_id=?`, requestID); err != nil {
		t.Fatal(err)
	}
	if _, _, err = admit(false, false, 0); err == nil {
		t.Fatal("ordinary or unmarked receipt was accepted as a Boss ticket")
	}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_prompt_admissions SET admission_kind='boss-ticket-v1' WHERE request_id=?`, requestID); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		name   string
		change func(*storage.StableLink, *string, *uint64, *runtimeipc.InspectedIngress) error
		write  bool
	}{
		{"changed runtime", func(_ *storage.StableLink, runtime *string, _ *uint64, _ *runtimeipc.InspectedIngress) error {
			*runtime = "10000000-0000-4000-8000-000000000099"
			return nil
		}, false},
		{"changed epoch", func(_ *storage.StableLink, _ *string, epoch *uint64, _ *runtimeipc.InspectedIngress) error {
			*epoch++
			return nil
		}, false},
		{"changed source link", func(link *storage.StableLink, _ *string, _ *uint64, _ *runtimeipc.InspectedIngress) error {
			link.AppliedSeq++
			return nil
		}, false},
		{"changed host grant", func(_ *storage.StableLink, _ *string, _ *uint64, observed *runtimeipc.InspectedIngress) error {
			observed.Request.GrantID = "10000000-0000-4000-8000-000000000099"
			return nil
		}, false},
		{"missing route fence", func(_ *storage.StableLink, _ *string, _ *uint64, _ *runtimeipc.InspectedIngress) error {
			_, err := conn.ExecContext(ctx, `DROP TRIGGER go_route_fence_boss_records_update`)
			return err
		}, false},
		{"redacted admission", func(_ *storage.StableLink, _ *string, _ *uint64, _ *runtimeipc.InspectedIngress) error {
			_, err := conn.ExecContext(ctx, `UPDATE go_stable_agent_prompt_admissions SET subject_json='null' WHERE request_id=?`, requestID)
			return err
		}, false},
		{"owner callback writes", nil, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			err := controller.WithIngressControl(ctx, func() error {
				observed, err := service.ServiceIngressInspect(ctx, controller.Grant().Epoch, ref, requestID)
				if err != nil {
					return err
				}
				if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
					return err
				}
				defer conn.ExecContext(context.Background(), `ROLLBACK`)
				candidate, runtime, epoch := link, sourceRuntime, controller.Grant().Epoch
				if tc.change != nil {
					if err = tc.change(&candidate, &runtime, &epoch, observed); err != nil {
						return err
					}
				}
				_, err = storage.ExperimentalBossPromptReceiptForReport(ctx, conn, candidate, runtime, epoch, request, observed, func(ctx context.Context, conn *sql.Conn) error {
					if tc.write {
						_, err := conn.ExecContext(ctx, `UPDATE sessions SET title=title WHERE id=?`, source)
						return err
					}
					return nil
				})
				if err == nil {
					return errors.New("changed report evidence was accepted")
				}
				return nil
			})
			if err != nil {
				t.Fatal(err)
			}
		})
	}
	if _, _, err := admit(false, true, 0); err == nil {
		t.Fatal("changed host grant was accepted")
	}
	// Simulate losing the host report after commit: replay must use the saved
	// request-bound result without appending the prompt a second time.
	replay, found, err := admit(true, false, 0)
	if err != nil || !found || string(replay) != string(outcome) || mutations != 9 {
		t.Fatalf("receipt replay failed: mutations=%d, %v", mutations, err)
	}
	raw, _, err = ReadSnapshot(ctx, db)
	if err != nil || strings.Count(string(raw), "follow-up") != 1 {
		t.Fatalf("queued prompt was duplicated or lost: %v", err)
	}
	var revision struct {
		Value uint64 `json:"revision"`
	}
	if json.Unmarshal(raw, &revision) != nil || revision.Value != 11 {
		t.Fatalf("Boss revision after receipt replay: %d", revision.Value)
	}
	// Re-establish a route in this isolated fixture after the earlier test's
	// global invalidation. Production recovery requires its own full replay.
	if err = attachment.PrepareDaemonRoute(ctx, sourceRuntime); err != nil {
		t.Fatal(err)
	}
	if err = attachment.ActivateDaemonRoute(ctx, sourceRuntime); err != nil {
		t.Fatal(err)
	}
	const managedRequest = "10000000-0000-4000-8000-000000000008"
	workerCtx, stopWorker := context.WithCancel(ctx)
	defer stopWorker()
	var workerDone <-chan error
	err = controller.WithIngressControl(ctx, func() error {
		var err error
		workerDone, err = attachment.StartIngressService(workerCtx, sourceRuntime, func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage {
			return json.RawMessage(`{"outcome":"failed","detail":"unexpected generic executor"}`)
		})
		if err != nil {
			return err
		}
		if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": managedRequest, "class": "cli", "subject": map[string]any{"type": "agentPrompt", "taskId": target, "prompt": "managed ticket prompt", "delivery": "queue"}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
			return errors.New("managed fixture request was not forwarded")
		}
		requests, err := service.ServiceDrain(ctx, controller.Grant().Epoch, 1000)
		if err != nil {
			return err
		}
		var candidate *runtimeipc.ForwardedRequest
		for i := range requests {
			if requests[i].RequestID == managedRequest {
				candidate = &requests[i]
				break
			}
		}
		if candidate == nil {
			return errors.New("managed fixture request was not drained")
		}
		lease, err := gate.TryObserve()
		if err != nil {
			return err
		}
		defer lease.Close()
		_, accepted, err := manager.ExperimentalCommitManagedBossPromptUnderControl(ctx, controller, service, source, target, *candidate, func() uint64 { return uint64(time.Now().UnixMilli()) }, func(ctx context.Context, conn *sql.Conn, prompt string) (bool, error) {
			return lease.AppendQueuedEmployeePromptInTransaction(ctx, conn, source, target, prompt, func(_ context.Context, _ *sql.Conn, route PromptRoute) error {
				if route.Kind != PromptRouteControl || !route.Sender.Boss || !route.ResolvedTarget.Employee {
					return errors.New("managed fixture authority changed")
				}
				return nil
			})
		})
		if err != nil || !accepted {
			return fmt.Errorf("managed fixture admission: %v", err)
		}
		if err = manager.ExperimentalReportManagedBossPromptUnderControl(ctx, controller, service, source, target, *candidate); err != nil {
			return err
		}
		if err = manager.ExperimentalReportManagedBossPromptUnderControl(ctx, controller, service, source, target, *candidate); err != nil {
			return fmt.Errorf("managed completed-result replay: %w", err)
		}
		stopWorker()
		return nil
	})
	stopWorker()
	if workerDone != nil {
		<-workerDone
	}
	if err != nil {
		t.Fatal(err)
	}
	raw, _, err = ReadSnapshot(ctx, db)
	if err != nil || strings.Count(string(raw), "managed ticket prompt") != 1 {
		t.Fatalf("managed ticket prompt was duplicated or lost: %v", err)
	}
	if json.Unmarshal(raw, &revision) != nil || revision.Value != 12 {
		t.Fatalf("Boss revision after managed replay: %d", revision.Value)
	}
}
