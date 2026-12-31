//go:build darwin || linux

package storage

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/mattn/go-sqlite3"
)

func TestManagedAgentSteerPreparationAgainstRustHost(t *testing.T) {
	t.Run("open", func(t *testing.T) { testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "") })
	t.Run("turn_closes", func(t *testing.T) { testManagedAgentSteerPreparationAgainstRustHost(t, true, false, false, "") })
	t.Run("dispatch", func(t *testing.T) { testManagedAgentSteerPreparationAgainstRustHost(t, false, true, false, "") })
	t.Run("thread", func(t *testing.T) { testManagedAgentSteerPreparationAgainstRustHost(t, false, true, true, "thread") })
	t.Run("lost_report", func(t *testing.T) { testManagedAgentSteerPreparationAgainstRustHost(t, false, true, true, "") })
	t.Run("worker_core", func(t *testing.T) { testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "core") })
	t.Run("worker_retry", func(t *testing.T) { testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "retry") })
	t.Run("worker_report_write", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "report_write")
	})
	t.Run("fence_lifecycle", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "fence_lifecycle")
	})
	t.Run("fence_orphan", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "fence_orphan")
	})
	t.Run("fence_advance_failure", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "fence_advance_failure")
	})
	t.Run("fence_unbound", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "fence_unbound")
	})
	t.Run("fence_scan", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "fence_scan")
	})
	t.Run("report_replacement", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "report_replacement")
	})
	t.Run("report_forwarded_replacement", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "report_forwarded_replacement")
	})
	t.Run("report_invalid_replacement", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "report_invalid_replacement")
	})
	t.Run("report_uncertain", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "report_uncertain")
	})
	t.Run("report_uncertain_replacement", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "report_uncertain_replacement")
	})
	t.Run("controller_claim", func(t *testing.T) { testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "claim") })
	t.Run("dirty_route_claim", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "claim_dirty")
	})
	t.Run("changed_claim_chain", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "claim_changed")
	})
	t.Run("takeover_prepared", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "takeover_prepared")
	})
	t.Run("takeover_attempting", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "takeover_attempting")
	})
	t.Run("takeover_uncertain_unsettled", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "takeover_uncertain_unsettled")
	})
	t.Run("takeover_uncertain_accepted", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "takeover_uncertain_accepted")
	})
	t.Run("takeover_uncertain_terminal", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "takeover_uncertain_terminal")
	})
	t.Run("takeover_uncertain_rejected", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "takeover_uncertain_rejected")
	})
	t.Run("takeover_uncertain_same", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "takeover_uncertain_same")
	})
	t.Run("takeover_accepted", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "takeover_accepted")
	})
	t.Run("takeover_chain", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "takeover_chain")
	})
	t.Run("expire_prepared", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "expire_prepared")
	})
	t.Run("expire_prepared_replacement", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "expire_prepared_replacement")
	})
	t.Run("expire_prepared_command_present", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "expire_prepared_command_present")
	})
	t.Run("rejected", func(t *testing.T) { testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "reject") })
	t.Run("negotiated", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "negotiated")
	})
	t.Run("unsupported_host", func(t *testing.T) {
		testManagedAgentSteerPreparationAgainstRustHost(t, false, false, false, "unsupported")
	})
}

func testManagedAgentSteerPreparationAgainstRustHost(t *testing.T, closeTurn, dispatch, lostReport bool, worker string) {
	byThread := worker == "thread"
	if byThread {
		worker = ""
	}
	fixture := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if fixture == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "host")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(fixture, "--root", root, "--namespace", "go-steer-preparation", "--enable-fake-adapter", "--event-stdin")
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	type socket struct {
		path string
		info os.FileInfo
	}
	var sockets []socket
	defer func() {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
		for _, s := range sockets {
			if info, e := os.Lstat(s.path); e == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(info, s.info) {
				_ = os.Remove(s.path)
			}
		}
	}()
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	var endpoint runtimeipc.Endpoint
	for {
		endpoint, err = runtimeipc.ReadEndpoint(root)
		if err == nil {
			paths := []string{endpoint.Socket}
			if endpoint.EmergencySocket != nil {
				paths = append(paths, *endpoint.EmergencySocket)
			}
			for _, path := range paths {
				if info, e := os.Lstat(path); e == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, socket{path, info})
				}
			}
			break
		}
		if ctx.Err() != nil {
			t.Fatal("runtime fixture did not start")
		}
		time.Sleep(10 * time.Millisecond)
	}
	data, err := os.ReadFile(filepath.Join(root, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct {
		Controller string `json:"controller"`
	}
	if json.Unmarshal(data, &identity) != nil || identity.Controller == "" {
		t.Fatal("invalid runtime identity")
	}
	registry := &runtimeipc.ControllerRegistry{}
	hello := runtimeipc.CurrentHello()
	if strings.HasPrefix(worker, "fence_") {
		hello = runtimeipc.AgentSteerGuardedHello()
	}
	if worker == "negotiated" {
		probe, host, e := runtimeipc.DialController(ctx, root, identity.Controller, hello)
		if e != nil {
			t.Fatal(e)
		}
		_ = probe.Close()
		hello = runtimeipc.AgentPromptHello(host)
	}
	owner, err := registry.Get(ctx, root, identity.Controller, hello)
	if err != nil {
		t.Fatal(err)
	}
	const source = "10000000-0000-4000-8000-000000000001"
	const target = "10000000-0000-4000-8000-000000000002"
	const sourceHost = "10000000-0000-4000-8000-000000000003"
	const targetHost = "10000000-0000-4000-8000-000000000004"
	const sourceRuntime = "10000000-0000-4000-8000-000000000005"
	const targetRuntime = "10000000-0000-4000-8000-000000000006"
	const turn = "10000000-0000-4000-8000-000000000007"
	const productTurn = "10000000-0000-4000-8000-000000000013"
	for i, id := range []string{sourceHost, targetHost} {
		action := json.RawMessage(fmt.Sprintf(`{"op":"admitSession","sessionId":%q,"adapter":"fake","launch":null,"requested":{"options":null}}`, id))
		command := fmt.Sprintf("20000000-0000-4000-8000-%012d", i+1)
		if receipt, e := owner.Execute(ctx, command, nil, action); e != nil || !strings.Contains(string(receipt.Disposition), `"state":"terminal"`) {
			t.Fatalf("admit host: %s %v", receipt.Disposition, e)
		}
	}
	event, _ := json.Marshal(map[string]any{"sessionId": targetHost, "event": map[string]any{"kind": "turnStarted", "turnId": turn, "deliveryId": "10000000-0000-4000-8000-000000000008"}})
	if _, err = fmt.Fprintln(stdin, string(event)); err != nil {
		t.Fatal(err)
	}
	if line, e := bufio.NewReader(stdout).ReadString('\n'); e != nil || strings.TrimSpace(line) != `{"accepted":true}` {
		t.Fatalf("fixture event: %q %v", line, e)
	}
	stream, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Close()
	targetRef := runtimeipc.SessionRef{SessionID: targetHost, Generation: 1}
	pending, err := stream.PendingRequestSet(ctx, owner.Grant().Epoch, targetRef)
	if err != nil || len(pending.OpenTurns) != 1 || pending.OpenTurns[0] != turn {
		t.Fatalf("host turn: %+v %v", pending, err)
	}
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err = ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	for _, task := range []string{source, target} {
		columns := SessionColumns{ID: task, ProjectID: "10000000-0000-4000-8000-000000000009", Title: "Sender task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
		value, e := ProjectSession(columns)
		if e != nil {
			t.Fatal(e)
		}
		delete(value, "detail_loaded")
		if task == target {
			if byThread {
				value["provider_cursor"] = map[string]string{"provider": "codex", "threadId": "steer-thread"}
			}
			value["turns"] = []any{map[string]any{"id": productTurn, "turn_count": 1, "status": "running", "started_at": 1, "provider_turn_started": true}}
		}
		raw, _ := json.Marshal(value)
		var fields sessionFields
		if e = json.Unmarshal(raw, &fields); e != nil {
			t.Fatal(e)
		}
		write, e := PrepareIndexedNewSessionWrite(columns, fields)
		if e != nil {
			t.Fatal(e)
		}
		if _, e = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); e != nil {
			t.Fatal(e)
		}
		if e = write.Write(ctx, conn); e != nil {
			t.Fatal(e)
		}
		if _, e = conn.ExecContext(ctx, `COMMIT`); e != nil {
			t.Fatal(e)
		}
	}
	namespace, instance := owner.Identity()
	sourceLink := StableLink{SessionID: source, Namespace: namespace, RuntimeSessionID: sourceHost, RuntimeInstance: instance, Generation: 1, Status: "live"}
	targetLink := StableLink{SessionID: target, Namespace: namespace, RuntimeSessionID: targetHost, RuntimeInstance: instance, Generation: 1, AppliedSeq: pending.HighWater, Status: "live"}
	for _, pair := range []struct {
		link    StableLink
		runtime string
	}{{sourceLink, sourceRuntime}, {targetLink, targetRuntime}} {
		if err = SaveStableLink(ctx, conn, pair.link); err != nil {
			t.Fatal(err)
		}
		if err = writeStableDaemonRoute(ctx, conn, pair.link, pair.runtime, owner.Grant().Epoch, false); err != nil {
			t.Fatal(err)
		}
		if err = writeStableDaemonRoute(ctx, conn, pair.link, pair.runtime, owner.Grant().Epoch, true); err != nil {
			t.Fatal(err)
		}
	}
	if err = recordStableRuntimeTurnProducts(ctx, conn, targetLink, map[string]string{turn: productTurn}); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	for _, task := range []string{source, target} {
		if _, _, err = live.BeginSessionUpdate(ctx, task); err != nil {
			t.Fatal(err)
		}
	}
	m := NewStableRuntimeManager(live, registry)
	sourceRef := runtimeipc.SessionRef{SessionID: sourceHost, Generation: 1}
	sender := &ManagedStableAttachment{manager: m, taskID: source, owner: owner, attachment: &StableAttachment{live: live, row: sourceLink, epoch: owner.Grant().Epoch}, ingress: &stableIngressWorker{session: sourceRef, life: ctx}, ingressRuntime: sourceRuntime}
	recipient := &ManagedStableAttachment{manager: m, taskID: target, owner: owner, attachment: &StableAttachment{live: live, row: targetLink, epoch: owner.Grant().Epoch, gate: stableDispatchGate{active: turn}}}
	m.attachments[source], m.attachments[target] = sender, recipient
	settingsRoot := t.TempDir()
	settings, err := OpenPartialSettingsOwner(ctx, filepath.Join(settingsRoot, "settings.json"), nil, PartialDaemonSettingsCodec{}, NewFileOnlySecretStore(settingsRoot), nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = settings.Replace(ctx, []byte(`{"agent_tools_enabled":true}`), nil); err != nil {
		t.Fatal(err)
	}
	grant, err := stream.IssueGrant(ctx, owner.Grant().Epoch, sourceRef, 60000)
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
		raw, e := json.Marshal(value)
		if e != nil {
			t.Fatal(e)
		}
		var size [4]byte
		binary.BigEndian.PutUint32(size[:], uint32(len(raw)))
		if _, e = agent.Write(append(size[:], raw...)); e != nil {
			t.Fatal(e)
		}
		if _, e = io.ReadFull(agent, size[:]); e != nil {
			t.Fatal(e)
		}
		raw = make([]byte, binary.BigEndian.Uint32(size[:]))
		if _, e = io.ReadFull(agent, raw); e != nil {
			t.Fatal(e)
		}
		return raw
	}
	if reply := call(map[string]any{"namespace": namespace, "auth": map[string]any{"role": "agent", "grant": grant}}); !strings.Contains(string(reply), `"response":"ok"`) {
		t.Fatal("agent authentication failed")
	}
	const requestID = "10000000-0000-4000-8000-000000000010"
	subject := map[string]any{"type": "agentPrompt", "taskId": target, "prompt": "host steer", "delivery": "steer"}
	if byThread {
		delete(subject, "taskId")
		subject["threadId"] = "steer-thread"
	}
	deadline := time.Now().Add(time.Minute)
	if strings.HasPrefix(worker, "expire_") {
		deadline = time.Now().Add(3 * time.Second)
	}
	if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": requestID, "class": "cli", "subject": subject, "deadlineMs": deadline.UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
		t.Fatal("agent request was not forwarded")
	}
	service, err := owner.OpenServiceStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer service.Close()
	requests, err := service.ServiceDrain(ctx, owner.Grant().Epoch, 0)
	if err != nil || len(requests) != 1 || requests[0].RequestID != requestID {
		t.Fatalf("service drain: %d %v", len(requests), err)
	}
	if worker == "fence_scan" {
		var attempted *agentSteerIntent
		sentinel := errors.New("simulated loss after dispatch")
		e := owner.WithIngressControl(ctx, func() error {
			return m.withAgentSteerCompatibilityFenceUnderControl(ctx, owner, func(advance agentSteerFenceAdvance) error {
				prepared, e := m.prepareManagedAgentSteerUnderControl(ctx, settings, owner, service, source, target, requests[0], "10000000-0000-4000-8000-000000000021", "10000000-0000-4000-8000-000000000022", func() uint64 { return uint64(time.Now().UnixMilli()) }, func(context.Context, *sql.Conn) error { return nil }, advance)
				if e != nil {
					return e
				}
				var receipt *runtimeipc.CommandReceipt
				attempted, receipt, e = m.beginAndDispatchManagedAgentSteerUnderControl(ctx, settings, owner, service, *prepared, func() uint64 { return uint64(time.Now().UnixMilli()) }, func(context.Context, *sql.Conn) error { return nil })
				if e != nil || receipt == nil || !strings.Contains(string(receipt.Disposition), `"state":"providerAccepted"`) {
					return fmt.Errorf("host attempt not accepted: %v", e)
				}
				return sentinel
			})
		})
		if !errors.Is(e, sentinel) || attempted == nil {
			t.Fatalf("prepare guarded uncertain attempt: %v", e)
		}
		if _, e = service.ServiceResult(ctx, owner.Grant().Epoch, requestID, json.RawMessage(`{"outcome":"uncertain","detail":"deadline passed"}`)); e != nil {
			t.Fatal(e)
		}
		next, e := (&runtimeipc.ControllerRegistry{}).Get(ctx, root, identity.Controller, hello)
		if e != nil {
			t.Fatal(e)
		}
		if count, e := claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, next.Grant().Epoch); e != nil || count != 2 {
			t.Fatalf("claim guarded recovery routes: %d %v", count, e)
		}
		sender.owner, recipient.owner = next, next
		sender.attachment.epoch, recipient.attachment.epoch = next.Grant().Epoch, next.Grant().Epoch
		nextService, e := next.OpenServiceStream(ctx)
		if e != nil {
			t.Fatal(e)
		}
		defer nextService.Close()
		var bindingOwner, bindingRevision string
		if e = conn.QueryRowContext(ctx, `SELECT owner,revision FROM go_stable_agent_steer_compatibility_intents WHERE request_id=?`, requestID).Scan(&bindingOwner, &bindingRevision); e != nil {
			t.Fatal(e)
		}
		if _, e = conn.ExecContext(ctx, `DELETE FROM go_stable_agent_steer_compatibility_intents WHERE request_id=?`, requestID); e != nil {
			t.Fatal(e)
		}
		publications, cursor := 0, ""
		publish := func(string, string, string, string, json.RawMessage) error { publications++; return nil }
		if e = m.recoverSettledAgentSteerReports(ctx, next, nextService, publish, nil, &cursor, true); e != nil || publications != 0 {
			t.Fatalf("missing binding was recovered: %d %v", publications, e)
		}
		if _, e = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_compatibility_intents(request_id,namespace,runtime_instance,owner,revision) VALUES(?,?,?,?,?)`, requestID, namespace, instance, bindingOwner, bindingRevision); e != nil {
			t.Fatal(e)
		}
		cursor = ""
		if e = m.recoverSettledAgentSteerReports(ctx, next, nextService, publish, nil, &cursor, true); e != nil || publications != 1 {
			t.Fatalf("guarded scan did not recover: %d %v", publications, e)
		}
		if e = next.WithIngressControl(ctx, func() error { return m.releaseAgentSteerCompatibilityFenceUnderControl(ctx, next) }); e != nil {
			t.Fatalf("release after guarded scan: %v", e)
		}
		legacy, _, e := runtimeipc.DialController(ctx, root, identity.Controller, runtimeipc.CurrentHello())
		if e != nil {
			t.Fatal(e)
		}
		defer legacy.Close()
		if _, e = legacy.AcquireControl(ctx, runtimeipc.CurrentHello()); e != nil {
			t.Fatalf("guarded scan retained completed fence: %v", e)
		}
		return
	}
	if worker == "fence_unbound" {
		const command = "10000000-0000-4000-8000-000000000021"
		if e := owner.WithIngressControl(ctx, func() error {
			_, e := m.prepareManagedAgentSteerUnderControl(ctx, settings, owner, service, source, target, requests[0], command, "10000000-0000-4000-8000-000000000022", func() uint64 { return uint64(time.Now().UnixMilli()) }, func(context.Context, *sql.Conn) error { return nil })
			return e
		}); e != nil {
			t.Fatal(e)
		}
		config := &ExperimentalAgentPromptIngressConfig{Settings: settings, Authorize: func(context.Context, *sql.Conn, string, string, runtimeipc.ForwardedRequest) error { return nil }, PublishSteer: func(string, string, string, string, json.RawMessage) error {
			t.Fatal("unbound steer was published")
			return nil
		}}
		e := owner.WithIngressControl(ctx, func() error {
			return m.withAgentSteerCompatibilityFenceUnderControl(ctx, owner, func(advance agentSteerFenceAdvance) error {
				return m.serveAgentSteerUnderControl(ctx, config, owner, service, source, target, requests[0], advance)
			})
		})
		if e == nil {
			t.Fatal("unbound steer was accepted")
		}
		check, e := owner.OpenStream(ctx)
		if e != nil {
			t.Fatal(e)
		}
		defer check.Close()
		if receipt, e := check.Command(ctx, command); e != nil || receipt != nil {
			t.Fatalf("unbound steer was sent: %+v %v", receipt, e)
		}
		legacy, _, e := runtimeipc.DialController(ctx, root, identity.Controller, runtimeipc.CurrentHello())
		if e != nil {
			t.Fatal(e)
		}
		defer legacy.Close()
		if _, e = legacy.AcquireControl(ctx, runtimeipc.CurrentHello()); e == nil {
			t.Fatal("unbound steer released the fence")
		}
		return
	}
	if worker == "fence_advance_failure" {
		if _, e := conn.ExecContext(ctx, `CREATE TABLE go_stable_agent_steer_compatibility_intents (request_id TEXT PRIMARY KEY, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, owner TEXT NOT NULL, revision TEXT NOT NULL, UNIQUE(namespace,runtime_instance,owner,revision))`); e != nil {
			t.Fatal(e)
		}
		if _, e := conn.ExecContext(ctx, `CREATE TRIGGER fail_guarded_steer BEFORE INSERT ON go_stable_agent_steer_compatibility_intents BEGIN SELECT RAISE(ABORT,'injected'); END`); e != nil {
			t.Fatal(e)
		}
		e := owner.WithIngressControl(ctx, func() error {
			return m.withAgentSteerCompatibilityFenceUnderControl(ctx, owner, func(advance agentSteerFenceAdvance) error {
				_, e := m.prepareManagedAgentSteerUnderControl(ctx, settings, owner, service, source, target, requests[0], "10000000-0000-4000-8000-000000000021", "10000000-0000-4000-8000-000000000022", func() uint64 { return uint64(time.Now().UnixMilli()) }, func(context.Context, *sql.Conn) error { return nil }, advance)
				return e
			})
		})
		if e == nil {
			t.Fatal("failed intent insert was accepted")
		}
		var revision string
		var count int
		if e = conn.QueryRowContext(ctx, `SELECT revision FROM go_stable_agent_steer_compatibility WHERE namespace=? AND runtime_instance=?`, namespace, instance).Scan(&revision); e != nil || revision != "0" {
			t.Fatalf("failed preparation changed local revision: %q %v", revision, e)
		}
		if e = conn.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_intents'`).Scan(&count); e != nil || count != 0 {
			t.Fatalf("failed preparation retained intent: %d %v", count, e)
		}
		if e = ensureAgentSteerIntentSchema(ctx, conn); e != nil {
			t.Fatal(e)
		}
		if e = owner.WithIngressControl(ctx, func() error { return m.releaseAgentSteerCompatibilityFenceUnderControl(ctx, owner) }); e == nil {
			t.Fatal("host-ahead revision was released")
		}
		legacy, _, e := runtimeipc.DialController(ctx, root, identity.Controller, runtimeipc.CurrentHello())
		if e != nil {
			t.Fatal(e)
		}
		defer legacy.Close()
		if _, e = legacy.AcquireControl(ctx, runtimeipc.CurrentHello()); e == nil {
			t.Fatal("failed intent commit released the legacy fence")
		}
		return
	}
	if worker == "fence_orphan" {
		var fenceOwner agentSteerCompatibilityOwner
		if e := owner.WithIngressControl(ctx, func() error {
			var e error
			fenceOwner, e = m.reserveAgentSteerCompatibilityOwner(ctx, owner)
			if e != nil {
				return e
			}
			return owner.SetCompatibilityFenceUnderControl(ctx, true, fenceOwner.id, fenceOwner.revision)
		}); e != nil {
			t.Fatal(e)
		}
		next, e := (&runtimeipc.ControllerRegistry{}).Get(ctx, root, identity.Controller, hello)
		if e != nil || next.Grant().Epoch != owner.Grant().Epoch+1 {
			t.Fatalf("orphan fence replacement: %v", e)
		}
		legacy, _, e := runtimeipc.DialController(ctx, root, identity.Controller, runtimeipc.CurrentHello())
		if e != nil {
			t.Fatal(e)
		}
		defer legacy.Close()
		if _, e = conn.ExecContext(ctx, `DELETE FROM go_stable_agent_steer_compatibility WHERE namespace=? AND runtime_instance=?`, namespace, instance); e != nil {
			t.Fatal(e)
		}
		if e = next.WithIngressControl(ctx, func() error { return m.releaseAgentSteerCompatibilityFenceUnderControl(ctx, next) }); e == nil {
			t.Fatal("missing owner released orphan fence")
		}
		if _, e = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_compatibility(namespace,runtime_instance,owner) VALUES (?,?,?)`, namespace, instance, "10000000-0000-4000-8000-000000000099"); e != nil {
			t.Fatal(e)
		}
		if e = next.WithIngressControl(ctx, func() error { return m.releaseAgentSteerCompatibilityFenceUnderControl(ctx, next) }); e == nil {
			t.Fatal("foreign owner released orphan fence")
		}
		if _, e = legacy.AcquireControl(ctx, runtimeipc.CurrentHello()); e == nil {
			t.Fatal("orphan fence did not block legacy controller")
		}
		if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_compatibility SET owner=? WHERE namespace=? AND runtime_instance=?`, fenceOwner.id, namespace, instance); e != nil {
			t.Fatal(e)
		}
		if e = next.WithIngressControl(ctx, func() error { return m.releaseAgentSteerCompatibilityFenceUnderControl(ctx, next) }); e != nil {
			t.Fatalf("release orphan fence: %v", e)
		}
		if _, e = legacy.AcquireControl(ctx, runtimeipc.CurrentHello()); e != nil {
			t.Fatalf("orphan fence remained armed: %v", e)
		}
		return
	}
	if worker == "fence_lifecycle" {
		stalePath := filepath.Join(t.TempDir(), "stale.db")
		const secondID = "10000000-0000-4000-8000-000000000014"
		if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": secondID, "class": "cli", "subject": map[string]any{"type": "agentPrompt", "taskId": target, "prompt": "second steer", "delivery": "steer"}, "deadlineMs": deadline.UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
			t.Fatal("second request was not forwarded")
		}
		all, e := service.ServiceDrain(ctx, owner.Grant().Epoch, 0)
		if e != nil || len(all) != 2 {
			t.Fatalf("drain two requests: %d %v", len(all), e)
		}
		var second runtimeipc.ForwardedRequest
		for _, item := range all {
			if item.RequestID == secondID {
				second = item
			}
		}
		if second.RequestID == "" {
			t.Fatal("second request was missing")
		}
		legacy, _, e := runtimeipc.DialController(ctx, root, identity.Controller, runtimeipc.CurrentHello())
		if e != nil {
			t.Fatal(e)
		}
		defer legacy.Close()
		assertFenced := func() {
			t.Helper()
			_, e := legacy.AcquireControl(ctx, runtimeipc.CurrentHello())
			var host *runtimeipc.HostError
			if !errors.As(e, &host) || host.Code != "incompatible" {
				t.Fatalf("legacy controller acquired guarded host: %v", e)
			}
		}
		sentinel := errors.New("injected interruption after preparation")
		e = owner.WithIngressControl(ctx, func() error {
			return m.withAgentSteerCompatibilityFenceUnderControl(ctx, owner, func(agentSteerFenceAdvance) error { return sentinel })
		})
		if !errors.Is(e, sentinel) || owner.CompatibilityFenceMayBeArmed() {
			t.Fatalf("empty failed preparation retained the fence: %v", e)
		}
		prepare := func(request runtimeipc.ForwardedRequest, command, delivery string, advance agentSteerFenceAdvance) error {
			_, e := m.prepareManagedAgentSteerUnderControl(ctx, settings, owner, service, source, target, request, command, delivery, func() uint64 { return uint64(time.Now().UnixMilli()) }, func(context.Context, *sql.Conn) error { return nil }, advance)
			return e
		}
		e = owner.WithIngressControl(ctx, func() error {
			return m.withAgentSteerCompatibilityFenceUnderControl(ctx, owner, func(advance agentSteerFenceAdvance) error {
				assertFenced()
				if _, e := conn.ExecContext(ctx, `VACUUM INTO ?`, stalePath); e != nil {
					return e
				}
				if e := prepare(requests[0], "10000000-0000-4000-8000-000000000021", "10000000-0000-4000-8000-000000000022", advance); e != nil {
					return e
				}
				if e := prepare(second, "10000000-0000-4000-8000-000000000023", "10000000-0000-4000-8000-000000000024", advance); e != nil {
					return e
				}
				return sentinel
			})
		})
		if !errors.Is(e, sentinel) {
			t.Fatalf("interrupted preparation: %v", e)
		}
		assertFenced()
		staleDB, _ := sqliteConn(t, stalePath)
		staleManager := NewStableRuntimeManager(&LiveSessions{db: staleDB}, nil)
		if e = owner.WithIngressControl(ctx, func() error { return staleManager.releaseAgentSteerCompatibilityFenceUnderControl(ctx, owner) }); e == nil {
			t.Fatal("stale database snapshot released the host fence")
		}
		assertFenced()
		nextRegistry := &runtimeipc.ControllerRegistry{}
		next, e := nextRegistry.Get(ctx, root, identity.Controller, hello)
		if e != nil || next.Grant().Epoch != owner.Grant().Epoch+1 {
			t.Fatalf("compatible replacement: %v", e)
		}
		if count, e := claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, next.Grant().Epoch); e != nil || count != 2 {
			t.Fatalf("claim guarded routes: %d %v", count, e)
		}
		sender.owner, recipient.owner = next, next
		sender.attachment.epoch, recipient.attachment.epoch = next.Grant().Epoch, next.Grant().Epoch
		owner = next
		service, e = owner.OpenServiceStream(ctx)
		if e != nil {
			t.Fatal(e)
		}
		defer service.Close()
		assertFenced()
		publications := 0
		config := &ExperimentalAgentPromptIngressConfig{Settings: settings, Authorize: func(context.Context, *sql.Conn, string, string, runtimeipc.ForwardedRequest) error { return nil }, PublishSteer: func(string, string, string, string, json.RawMessage) error { publications++; return nil }}
		for index, request := range []runtimeipc.ForwardedRequest{requests[0], second} {
			e = owner.WithIngressControl(ctx, func() error {
				return m.withAgentSteerCompatibilityFenceUnderControl(ctx, owner, func(advance agentSteerFenceAdvance) error {
					return m.serveAgentSteerUnderControl(ctx, config, owner, service, source, target, request, advance)
				})
			})
			if e != nil || publications != index+1 {
				t.Fatalf("settle guarded request %d: %d %v", index, publications, e)
			}
			if index == 0 {
				assertFenced()
				if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_reports SET command_id='changed' WHERE request_id=?`, requestID); e != nil {
					t.Fatal(e)
				}
			}
		}
		assertFenced()
		if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_reports SET command_id=? WHERE request_id=?`, "10000000-0000-4000-8000-000000000021", requestID); e != nil {
			t.Fatal(e)
		}
		var bindingOwner, bindingRevision string
		if e = conn.QueryRowContext(ctx, `SELECT owner,revision FROM go_stable_agent_steer_compatibility_intents WHERE request_id=?`, requestID).Scan(&bindingOwner, &bindingRevision); e != nil {
			t.Fatal(e)
		}
		if _, e = conn.ExecContext(ctx, `DELETE FROM go_stable_agent_steer_compatibility_intents WHERE request_id=?`, requestID); e != nil {
			t.Fatal(e)
		}
		if e = owner.WithIngressControl(ctx, func() error { return m.releaseAgentSteerCompatibilityFenceUnderControl(ctx, owner) }); e == nil {
			t.Fatal("incomplete revision history released the fence")
		}
		assertFenced()
		if _, e = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_compatibility_intents(request_id,namespace,runtime_instance,owner,revision) VALUES(?,?,?,?,?)`, requestID, namespace, instance, bindingOwner, bindingRevision); e != nil {
			t.Fatal(e)
		}
		if e = owner.WithIngressControl(ctx, func() error { return m.releaseAgentSteerCompatibilityFenceUnderControl(ctx, owner) }); e != nil {
			t.Fatalf("release reconciled guard: %v", e)
		}
		const thirdID = "10000000-0000-4000-8000-000000000015"
		if reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": thirdID, "class": "cli", "subject": map[string]any{"type": "agentPrompt", "taskId": target, "prompt": "third steer", "delivery": "steer"}, "deadlineMs": deadline.UnixMilli()}}); !strings.Contains(string(reply), `"response":"ingress"`) {
			t.Fatal("third request was not forwarded")
		}
		third, e := service.ServiceDrain(ctx, owner.Grant().Epoch, 0)
		if e != nil || len(third) != 1 || third[0].RequestID != thirdID {
			t.Fatalf("drain third request: %d %v", len(third), e)
		}
		e = owner.WithIngressControl(ctx, func() error {
			return m.withAgentSteerCompatibilityFenceUnderControl(ctx, owner, func(advance agentSteerFenceAdvance) error {
				return m.serveAgentSteerUnderControl(ctx, config, owner, service, source, target, third[0], advance)
			})
		})
		if e != nil || publications != 3 {
			t.Fatalf("new guard cycle failed: %d %v", publications, e)
		}
		if _, e = legacy.AcquireControl(ctx, runtimeipc.CurrentHello()); e != nil {
			t.Fatalf("resolved work retained the host fence: %v", e)
		}
		return
	}
	if worker != "" && worker != "reject" && worker != "claim" && worker != "claim_dirty" && worker != "claim_changed" && !strings.HasPrefix(worker, "takeover_") && !strings.HasPrefix(worker, "expire_") {
		hub, e := transport.NewHub()
		if e != nil {
			t.Fatal(e)
		}
		hub.BeginRuntime(target, targetRuntime)
		sub, e := hub.Subscribe(transport.Admission{}, "")
		if e != nil {
			t.Fatal(e)
		}
		defer hub.Unsubscribe(sub)
		publications := 0
		config := &ExperimentalAgentPromptIngressConfig{Settings: settings, Authorize: func(ctx context.Context, conn *sql.Conn, a, b string, _ runtimeipc.ForwardedRequest) error {
			var count int
			if e := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id IN (?,?) AND boss_managed=0`, a, b).Scan(&count); e != nil {
				return e
			}
			if count != 2 {
				return ErrAgentPromptDenied
			}
			return nil
		}, Schedule: func(string, string, string) error { t.Fatal("steer used the queue"); return nil }, PublishSteer: func(task, runtime, delivery, kind string, payload json.RawMessage) error {
			publications++
			if !hub.EmitAgentSteerOnce(task, runtime, delivery, kind, payload) {
				return ErrAgentPromptScheduleUnavailable
			}
			if (worker == "retry" || worker == "report_forwarded_replacement" || worker == "report_invalid_replacement" || worker == "report_uncertain" || worker == "report_uncertain_replacement") && publications == 1 {
				return ErrAgentPromptScheduleUnavailable
			}
			return nil
		}, ReleaseSteer: hub.ForgetAgentSteer}
		config.AcquireAuthority = func(context.Context) (AgentPromptAuthorizer, func(), error) {
			return config.Authorize, func() {}, nil
		}
		if service.SupportsCapability(runtimeipc.AgentSteerCapability) != (worker == "negotiated") {
			t.Fatal("steering capability does not match controller negotiation")
		}
		if worker == "report_write" || worker == "report_replacement" {
			if _, e = conn.ExecContext(ctx, `CREATE TABLE go_stable_agent_steer_reports (request_id TEXT PRIMARY KEY, command_id TEXT NOT NULL, delivery_id TEXT NOT NULL)`); e != nil {
				t.Fatal(e)
			}
			if _, e = conn.ExecContext(ctx, `CREATE TRIGGER fail_steer_report BEFORE INSERT ON go_stable_agent_steer_reports BEGIN SELECT RAISE(ABORT,'injected'); END`); e != nil {
				t.Fatal(e)
			}
		}
		route := certifiedIngressRoute(func(_ context.Context, req runtimeipc.ForwardedRequest, _ bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func(), bool) {
			return source, req.Session, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
				t.Fatal("generic executor used")
				return nil
			}, func() {}, true
		})
		handler := func(ctx context.Context, service *runtimeipc.Client, task string, req runtimeipc.ForwardedRequest) error {
			if worker == "unsupported" || worker == "negotiated" {
				return m.handleAgentPromptIngress(ctx, config, owner, service, task, req)
			}
			// Exercise the worker core with the isolated fake host; the public
			// handler above still requires a real advertised capability.
			e := m.serveAgentSteerUnderControl(ctx, config, owner, service, task, target, req)
			if errors.Is(e, ErrAgentPromptScheduleUnavailable) || errors.Is(e, errAgentPromptGateBusy) {
				return nil
			}
			return e
		}
		if e = serviceCertifiedIngress(ctx, owner, service, db, route, uint64(time.Now().Unix()), 0, nil, handler); e != nil {
			t.Fatalf("steer ingress worker: %v", e)
		}
		result, e := service.ServiceIngressInspect(ctx, owner.Grant().Epoch, sourceRef, requestID)
		if e != nil || result == nil {
			t.Fatalf("worker host outcome: %+v %v", result, e)
		}
		if worker == "unsupported" {
			if !strings.Contains(string(result.Disposition), `"state":"failed"`) || len(sub.Messages) != 0 {
				t.Fatalf("unsupported host dispatched steer: %s", result.Disposition)
			}
			return
		}
		if worker == "retry" {
			if !strings.Contains(string(result.Disposition), `"state":"forwarded"`) || len(sub.Messages) != 1 {
				t.Fatalf("failed publication did not leave host request pending: %s", result.Disposition)
			}
			if e = serviceCertifiedIngress(ctx, owner, service, db, route, uint64(time.Now().Unix()), 0, nil, handler); e != nil {
				t.Fatalf("retry steer worker: %v", e)
			}
			result, e = service.ServiceIngressInspect(ctx, owner.Grant().Epoch, sourceRef, requestID)
			if e != nil || result == nil {
				t.Fatalf("retry host outcome: %+v %v", result, e)
			}
		}
		if worker == "report_replacement" || worker == "report_forwarded_replacement" || worker == "report_invalid_replacement" || worker == "report_uncertain" || worker == "report_uncertain_replacement" {
			if e = ensureSwitchCanRetireIntents(ctx, conn, target, nil); e == nil || len(sub.Messages) != 1 {
				t.Fatal("unreported settlement did not retain its switch fence")
			}
			if worker == "report_replacement" {
				if !strings.Contains(string(result.Disposition), `"state":"completed"`) {
					t.Fatalf("host did not complete before replacement: %s", result.Disposition)
				}
				if _, e = conn.ExecContext(ctx, `DROP TRIGGER fail_steer_report`); e != nil {
					t.Fatal(e)
				}
			} else if !strings.Contains(string(result.Disposition), `"state":"forwarded"`) {
				t.Fatalf("host was not left forwarded: %s", result.Disposition)
			}
			if worker == "report_invalid_replacement" {
				if _, e = service.ServiceResult(ctx, owner.Grant().Epoch, requestID, json.RawMessage(`{"outcome":"completed","result":{"type":"other"}}`)); e != nil {
					t.Fatal(e)
				}
				if e = owner.WithIngressControl(ctx, func() error {
					return m.reportSettledAgentSteerUnderControl(ctx, owner, service, source, target, requests[0], config.PublishSteer, config.ReleaseSteer)
				}); e == nil || publications != 1 {
					t.Fatalf("invalid host result caused publication: %d %v", publications, e)
				}
			}
			if worker == "report_uncertain" || worker == "report_uncertain_replacement" {
				if _, e = service.ServiceResult(ctx, owner.Grant().Epoch, requestID, json.RawMessage(`{"outcome":"uncertain","detail":"deadline passed"}`)); e != nil {
					t.Fatal(e)
				}
				observed, e := service.ServiceIngressInspect(ctx, owner.Grant().Epoch, sourceRef, requestID)
				if e != nil || observed == nil || !strings.Contains(string(observed.Disposition), `"state":"uncertain"`) {
					t.Fatalf("host did not retain uncertainty: %+v %v", observed, e)
				}
			}
			next := owner
			if worker != "report_uncertain" {
				nextRegistry := &runtimeipc.ControllerRegistry{}
				next, e = nextRegistry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
				if e != nil || next.Grant().Epoch != owner.Grant().Epoch+1 {
					t.Fatalf("replacement controller: %v", e)
				}
				if count, e := claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, next.Grant().Epoch); e != nil || count != 2 {
					t.Fatalf("claim settled routes: %d %v", count, e)
				}
			}
			sender.owner, recipient.owner = next, next
			sender.attachment.epoch, recipient.attachment.epoch = next.Grant().Epoch, next.Grant().Epoch
			nextService, e := next.OpenServiceStream(ctx)
			if e != nil {
				t.Fatal(e)
			}
			defer nextService.Close()
			cursor := ""
			if e = m.recoverSettledAgentSteerReports(ctx, next, nextService, config.PublishSteer, config.ReleaseSteer, &cursor); e != nil {
				t.Fatalf("recover replacement report: %v", e)
			}
			if worker == "report_invalid_replacement" {
				if publications != 1 || len(sub.Messages) != 1 || ensureSwitchCanRetireIntents(ctx, conn, target, nil) == nil {
					t.Fatal("invalid host result released or republished settlement")
				}
				return
			}
			if e = ensureSwitchCanRetireIntents(ctx, conn, target, nil); e != nil {
				t.Fatalf("replacement report retained switch fence: %v", e)
			}
			result, e = nextService.ServiceIngressInspect(ctx, next.Grant().Epoch, sourceRef, requestID)
			if e != nil || result == nil || !strings.Contains(string(result.Disposition), `"state":"completed"`) || len(sub.Messages) != 1 || (<-sub.Messages).Event.Kind != "steerAccepted" {
				t.Fatalf("replacement report duplicated or failed: %+v %v", result, e)
			}
			return
		}
		if worker == "report_write" {
			if !strings.Contains(string(result.Disposition), `"state":"completed"`) || len(sub.Messages) != 1 {
				t.Fatalf("host did not complete before local report failure: %s", result.Disposition)
			}
			if e = ensureSwitchCanRetireIntents(ctx, conn, target, nil); e == nil {
				t.Fatal("failed report write released switch fence")
			}
			if _, e = conn.ExecContext(ctx, `DROP TRIGGER fail_steer_report`); e != nil {
				t.Fatal(e)
			}
			cursor := ""
			if e = m.recoverSettledAgentSteerReports(ctx, owner, service, config.PublishSteer, config.ReleaseSteer, &cursor); e != nil {
				t.Fatalf("recover worker report: %v", e)
			}
			if e = ensureSwitchCanRetireIntents(ctx, conn, target, nil); e != nil {
				t.Fatalf("recovered report retained switch fence: %v", e)
			}
		}
		if !strings.Contains(string(result.Disposition), `"state":"completed"`) || len(sub.Messages) != 1 {
			t.Fatalf("worker did not publish and complete steer: %s", result.Disposition)
		}
		event := (<-sub.Messages).Event
		var accepted struct{ SubmissionID string }
		if event.Kind != "steerAccepted" || json.Unmarshal(event.Payload, &accepted) != nil || accepted.SubmissionID == "" {
			t.Fatal("missing accepted steer identity")
		}
		saved, e := live.Get(target)
		var messages []map[string]json.RawMessage
		if e != nil || json.Unmarshal(saved["messages"], &messages) != nil || len(messages) != 1 || jsonString(messages[0]["id"]) != accepted.SubmissionID || !strings.Contains(string(saved["messages"]), `"content":"host steer"`) || !strings.Contains(string(saved["messages"]), source) {
			t.Fatalf("worker transcript: %s %v", saved["messages"], e)
		}
		if e = serviceCertifiedIngress(ctx, owner, service, db, route, uint64(time.Now().Unix()), 0, nil, handler); e != nil || len(sub.Messages) != 0 {
			t.Fatalf("completed steer was replayed: %v", e)
		}
		return
	}
	var prepared *agentSteerIntent
	err = owner.WithIngressControl(ctx, func() error {
		var e error
		prepared, e = m.prepareManagedAgentSteerUnderControl(ctx, settings, owner, service, source, target, requests[0], "10000000-0000-4000-8000-000000000011", "10000000-0000-4000-8000-000000000012", func() uint64 { return uint64(time.Now().UnixMilli()) }, func(ctx context.Context, conn *sql.Conn) error {
			var n int
			if e := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id IN (?,?) AND boss_managed=0`, source, target).Scan(&n); e != nil {
				return e
			}
			if n != 2 {
				return ErrAgentPromptDenied
			}
			return nil
		})
		return e
	})
	if err != nil || prepared == nil || prepared.Turn != turn || !strings.Contains(prepared.Input, `"Sender task"`) || !strings.HasSuffix(prepared.Input, "\n\nhost steer") {
		t.Fatalf("managed host preparation: %+v %v", prepared, err)
	}
	load := func(expected agentSteerIntent, phase string, settled bool) {
		t.Helper()
		recovered, e := loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, owner.Grant().Epoch, requests[0])
		if e != nil || recovered == nil || recovered.phase != phase || recovered.settled != settled || !reflect.DeepEqual(recovered.intent, expected) {
			t.Fatalf("recover %s steer: %+v %v", phase, recovered, e)
		}
	}
	load(*prepared, "prepared", false)
	if strings.HasPrefix(worker, "expire_") {
		publish := func(string, string, string, string, json.RawMessage) error {
			t.Fatal("expired preparation was published")
			return nil
		}
		cursor := ""
		if e := m.recoverSettledAgentSteerReports(ctx, owner, service, publish, nil, &cursor); e != nil {
			t.Fatal(e)
		}
		if e := ensureSwitchCanRetireIntents(ctx, conn, target, nil); e == nil {
			t.Fatal("unexpired preparation released the switch fence")
		}
		if worker == "expire_prepared_command_present" {
			action, e := runtimeipc.SteerAction(prepared.Delivery, prepared.Turn, prepared.Input)
			if e != nil {
				t.Fatal(e)
			}
			if _, e = owner.ExecuteOnce(ctx, prepared.Command, &prepared.TargetSession, action); e != nil {
				t.Fatal(e)
			}
		}
		if _, e := conn.ExecContext(ctx, `CREATE TABLE go_stable_agent_steer_expirations (request_id TEXT PRIMARY KEY, command_id TEXT NOT NULL, delivery_id TEXT NOT NULL)`); e != nil {
			t.Fatal(e)
		}
		if _, e := conn.ExecContext(ctx, `CREATE TRIGGER fail_steer_expiration BEFORE INSERT ON go_stable_agent_steer_expirations BEGIN SELECT RAISE(ABORT,'injected'); END`); e != nil {
			t.Fatal(e)
		}
		if delay := time.Until(deadline.Add(20 * time.Millisecond)); delay > 0 {
			time.Sleep(delay)
		}
		cursor = ""
		if e := m.recoverSettledAgentSteerReports(ctx, owner, service, publish, nil, &cursor); e != nil {
			t.Fatal(e)
		}
		observed, e := service.ServiceIngressInspect(ctx, owner.Grant().Epoch, sourceRef, requestID)
		if e != nil || observed == nil {
			t.Fatalf("inspect expired request: %+v %v", observed, e)
		}
		if worker == "expire_prepared_command_present" {
			if !strings.Contains(string(observed.Disposition), `"state":"uncertain"`) || ensureSwitchCanRetireIntents(ctx, conn, target, nil) == nil {
				t.Fatal("prepared record with a host command was resolved")
			}
			return
		}
		if !agentSteerExpirationHostDisposition(observed.Disposition) || ensureSwitchCanRetireIntents(ctx, conn, target, nil) == nil {
			t.Fatalf("failed local write did not preserve fence: %s", observed.Disposition)
		}
		if _, e = conn.ExecContext(ctx, `DROP TRIGGER fail_steer_expiration`); e != nil {
			t.Fatal(e)
		}
		next, nextService := owner, service
		if worker == "expire_prepared_replacement" {
			registry := &runtimeipc.ControllerRegistry{}
			next, e = registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
			if e != nil || next.Grant().Epoch != owner.Grant().Epoch+1 {
				t.Fatalf("replacement controller: %v", e)
			}
			if count, e := claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, next.Grant().Epoch); e != nil || count != 2 {
				t.Fatalf("claim expired routes: %d %v", count, e)
			}
			sender.owner, recipient.owner = next, next
			sender.attachment.epoch, recipient.attachment.epoch = next.Grant().Epoch, next.Grant().Epoch
			nextService, e = next.OpenServiceStream(ctx)
			if e != nil {
				t.Fatal(e)
			}
			defer nextService.Close()
		}
		cursor = ""
		if e = m.recoverSettledAgentSteerReports(ctx, next, nextService, publish, nil, &cursor); e != nil {
			t.Fatalf("recover expired preparation: %v", e)
		}
		recovered, e := loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, next.Grant().Epoch, requests[0])
		if e != nil || recovered == nil || !recovered.expired || !recovered.reported || ensureSwitchCanRetireIntents(ctx, conn, target, nil) != nil {
			t.Fatalf("expired preparation did not settle: %+v %v", recovered, e)
		}
		if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_expirations SET command_id='changed' WHERE request_id=?`, requestID); e != nil {
			t.Fatal(e)
		}
		if ensureSwitchCanRetireIntents(ctx, conn, target, nil) == nil {
			t.Fatal("changed expiration evidence released the switch fence")
		}
		if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_expirations SET command_id=? WHERE request_id=?`, prepared.Command, requestID); e != nil {
			t.Fatal(e)
		}
		if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_prompt_admissions SET epoch='changed' WHERE request_id=?`, requestID); e != nil {
			t.Fatal(e)
		}
		if ensureSwitchCanRetireIntents(ctx, conn, target, nil) == nil {
			t.Fatal("changed admission epoch released the switch fence")
		}
		if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_prompt_admissions SET epoch=? WHERE request_id=?`, strconv.FormatUint(next.Grant().Epoch, 10), requestID); e != nil {
			t.Fatal(e)
		}
		check, e := next.OpenStream(ctx)
		if e != nil {
			t.Fatal(e)
		}
		defer check.Close()
		if receipt, e := check.Command(ctx, prepared.Command); e != nil || receipt != nil {
			t.Fatalf("expired preparation was sent: %+v %v", receipt, e)
		}
		return
	}
	if worker == "claim" || worker == "claim_dirty" || worker == "claim_changed" || strings.HasPrefix(worker, "takeover_") {
		if worker == "takeover_attempting" || worker == "takeover_accepted" || strings.HasPrefix(worker, "takeover_uncertain_") {
			var attempted *agentSteerIntent
			if e := owner.WithIngressControl(ctx, func() error {
				var e error
				attempted, e = m.beginManagedAgentSteerAttemptUnderControl(ctx, settings, owner, service, *prepared, func() uint64 { return uint64(time.Now().UnixMilli()) }, func(context.Context, *sql.Conn) error { return nil })
				return e
			}); e != nil {
				t.Fatalf("begin original attempt: %v", e)
			}
			if worker == "takeover_accepted" || worker == "takeover_uncertain_accepted" || worker == "takeover_uncertain_terminal" || worker == "takeover_uncertain_rejected" || worker == "takeover_uncertain_same" {
				if worker == "takeover_uncertain_rejected" {
					event, _ := json.Marshal(map[string]any{"sessionId": targetHost, "event": map[string]any{"kind": "turnCancelled", "turnId": turn}})
					if _, e := fmt.Fprintln(stdin, string(event)); e != nil {
						t.Fatal(e)
					}
					if line, e := bufio.NewReader(stdout).ReadString('\n'); e != nil || strings.TrimSpace(line) != `{"accepted":true}` {
						t.Fatalf("fixture turn cancellation: %q %v", line, e)
					}
				}
				action, e := runtimeipc.SteerAction(attempted.Delivery, attempted.Turn, attempted.Input)
				if e != nil {
					t.Fatal(e)
				}
				receipt, e := owner.ExecuteOnce(ctx, attempted.Command, &attempted.TargetSession, action)
				wantState := `"state":"providerAccepted"`
				if worker == "takeover_uncertain_rejected" {
					wantState = `"state":"rejected"`
				}
				if e != nil || !strings.Contains(string(receipt.Disposition), wantState) {
					t.Fatalf("original host attempt: %+v %v", receipt, e)
				}
			}
			if worker == "takeover_uncertain_terminal" {
				event, _ := json.Marshal(map[string]any{"sessionId": targetHost, "event": map[string]any{"kind": "turnCancelled", "turnId": turn}})
				if _, e := fmt.Fprintln(stdin, string(event)); e != nil {
					t.Fatal(e)
				}
				if line, e := bufio.NewReader(stdout).ReadString('\n'); e != nil || strings.TrimSpace(line) != `{"accepted":true}` {
					t.Fatalf("close after acceptance: %s %v", line, e)
				}
				for {
					receipt, e := stream.Command(ctx, attempted.Command)
					if e != nil || receipt == nil {
						t.Fatalf("missing steer receipt: %v", e)
					}
					if strings.Contains(string(receipt.Disposition), `"state":"terminal"`) {
						break
					}
					time.Sleep(time.Millisecond)
				}
			}
			if strings.HasPrefix(worker, "takeover_uncertain_") {
				if _, e := service.ServiceResult(ctx, owner.Grant().Epoch, requestID, json.RawMessage(`{"outcome":"uncertain","detail":"deadline passed"}`)); e != nil {
					t.Fatal(e)
				}
			}
		}
		if worker == "takeover_uncertain_same" {
			cursor, publications := "", 0
			publish := func(string, string, string, string, json.RawMessage) error { publications++; return nil }
			if e := m.recoverSettledAgentSteerReports(ctx, owner, service, publish, nil, &cursor); e != nil {
				t.Fatalf("scan same-controller uncertain attempt: %v", e)
			}
			observed, e := service.ServiceIngressInspect(ctx, owner.Grant().Epoch, sourceRef, requestID)
			if e != nil || observed == nil || !strings.Contains(string(observed.Disposition), `"state":"completed"`) || publications != 1 || ensureSwitchCanRetireIntents(ctx, conn, target, nil) != nil {
				t.Fatalf("same-controller attempt not reconciled: %+v publications=%d %v", observed, publications, e)
			}
			return
		}
		if worker == "claim_dirty" {
			if _, err = conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='dirty' WHERE task_id=?`, target); err != nil {
				t.Fatal(err)
			}
		}
		nextRegistry := &runtimeipc.ControllerRegistry{}
		next, e := nextRegistry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
		if e != nil || next.Grant().Epoch != owner.Grant().Epoch+1 {
			t.Fatalf("replacement controller: %v", e)
		}
		if worker == "claim" {
			if _, e = conn.ExecContext(ctx, `CREATE TRIGGER fail_steer_route_update BEFORE UPDATE OF controller_epoch ON go_stable_daemon_routes BEGIN SELECT RAISE(ABORT,'injected'); END`); e != nil {
				t.Fatal(e)
			}
			if _, e = claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, next.Grant().Epoch); e == nil {
				t.Fatal("failed route update was accepted")
			}
			var present bool
			if e = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_route_claims')`).Scan(&present); e != nil || present {
				t.Fatalf("failed transition retained claim table: %v %v", present, e)
			}
			if _, e = conn.ExecContext(ctx, `DROP TRIGGER fail_steer_route_update`); e != nil {
				t.Fatal(e)
			}
		}
		count, e := claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, next.Grant().Epoch)
		want := int64(2)
		if worker == "claim_dirty" {
			want = 1
		}
		if e != nil || count != want {
			t.Fatalf("claim routes: %d %v", count, e)
		}
		var claims int
		if e = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_agent_steer_route_claims WHERE request_id=?`, requestID).Scan(&claims); e != nil {
			t.Fatal(e)
		}
		if worker == "claim_dirty" {
			if claims != 0 {
				t.Fatal("dirty target produced a two-route claim")
			}
			return
		}
		if strings.HasPrefix(worker, "takeover_") {
			if worker == "takeover_chain" {
				thirdRegistry := &runtimeipc.ControllerRegistry{}
				third, e := thirdRegistry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
				if e != nil || third.Grant().Epoch != next.Grant().Epoch+1 {
					t.Fatalf("second replacement controller: %v", e)
				}
				if count, e := claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, third.Grant().Epoch); e != nil || count != 2 {
					t.Fatalf("claim chained routes: %d %v", count, e)
				}
				next = third
			}
			sender.owner, recipient.owner = next, next
			sender.attachment.epoch, recipient.attachment.epoch = next.Grant().Epoch, next.Grant().Epoch
			nextService, e := next.OpenServiceStream(ctx)
			if e != nil {
				t.Fatal(e)
			}
			defer nextService.Close()
			takeover := func(req runtimeipc.ForwardedRequest) error {
				return next.WithIngressControl(ctx, func() error {
					return m.takeoverAgentSteerUnderControl(ctx, next, nextService, source, target, req)
				})
			}
			if strings.HasPrefix(worker, "takeover_uncertain_") {
				publications := 0
				var eventKind string
				cursor := ""
				publish := func(_, _, _, kind string, _ json.RawMessage) error { publications++; eventKind = kind; return nil }
				if e = m.recoverSettledAgentSteerReports(ctx, next, nextService, publish, nil, &cursor); e != nil {
					t.Fatalf("scan uncertain attempt: %v", e)
				}
				var phase, intentEpoch string
				if e = conn.QueryRowContext(ctx, `SELECT phase,epoch FROM go_stable_agent_steer_intents WHERE request_id=?`, requestID).Scan(&phase, &intentEpoch); e != nil || intentEpoch != strconv.FormatUint(next.Grant().Epoch, 10) {
					t.Fatalf("uncertain takeover ownership: %s %s %v", phase, intentEpoch, e)
				}
				observed, e := nextService.ServiceIngressInspect(ctx, next.Grant().Epoch, sourceRef, requestID)
				if e != nil || observed == nil {
					t.Fatalf("inspect uncertain request: %+v %v", observed, e)
				}
				if worker == "takeover_uncertain_unsettled" {
					if phase != "attempting" || publications != 0 || !strings.Contains(string(observed.Disposition), `"state":"uncertain"`) || ensureSwitchCanRetireIntents(ctx, conn, target, nil) == nil {
						t.Fatalf("missing receipt incorrectly resolved: %s %s", phase, observed.Disposition)
					}
					check, e := next.OpenStream(ctx)
					if e != nil {
						t.Fatal(e)
					}
					defer check.Close()
					if receipt, e := check.Command(ctx, prepared.Command); e != nil || receipt != nil {
						t.Fatalf("uncertain command was resent: %+v %v", receipt, e)
					}
				} else if phase != "recorded" || publications != 1 || !strings.Contains(string(observed.Disposition), `"state":"completed"`) || ensureSwitchCanRetireIntents(ctx, conn, target, nil) != nil {
					t.Fatalf("accepted receipt not reconciled: %s %s publications=%d", phase, observed.Disposition, publications)
				}
				if worker == "takeover_uncertain_terminal" {
					cursor = ""
					if e = m.recoverSettledAgentSteerReports(ctx, next, nextService, publish, nil, &cursor); e != nil || publications != 1 || eventKind != "steerAccepted" {
						t.Fatalf("terminal receipt replay: %s %d %v", eventKind, publications, e)
					}
					saved, e := live.Get(target)
					var messages []map[string]json.RawMessage
					if e != nil || json.Unmarshal(saved["messages"], &messages) != nil || len(messages) != 1 || jsonString(messages[0]["id"]) != prepared.Delivery || jsonString(messages[0]["turn_id"]) != productTurn || jsonString(messages[0]["sent_by_task"]) != source {
						t.Fatalf("terminal receipt transcript mismatch: %v", e)
					}
				}
				if worker == "takeover_uncertain_rejected" {
					if eventKind != "steerRejected" {
						t.Fatalf("rejection event kind: %s", eventKind)
					}
					saved, e := live.Get(target)
					if e != nil || strings.Contains(string(saved["messages"]), `"content":"host steer"`) {
						t.Fatalf("rejected steer appeared in transcript: %v", e)
					}
				}
				return
			}
			wrong := requests[0]
			wrong.Subject = json.RawMessage(`{"type":"agentPrompt","taskId":"` + target + `","prompt":"changed","delivery":"steer"}`)
			if e = takeover(wrong); e == nil {
				t.Fatal("takeover accepted changed host request")
			}
			sender.ingressRuntime = targetRuntime
			if e = takeover(requests[0]); e == nil {
				t.Fatal("takeover accepted changed source runtime")
			}
			sender.ingressRuntime = sourceRuntime
			if worker == "takeover_chain" {
				if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_route_claims SET target_runtime_id='changed' WHERE request_id=? AND prior_epoch=?`, requestID, strconv.FormatUint(owner.Grant().Epoch, 10)); e != nil {
					t.Fatal(e)
				}
				if e = takeover(requests[0]); e == nil {
					t.Fatal("takeover accepted changed earlier claim")
				}
				if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_route_claims SET target_runtime_id=? WHERE request_id=?`, targetRuntime, requestID); e != nil {
					t.Fatal(e)
				}
			}
			if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_route_claims SET target_runtime_id='changed' WHERE request_id=?`, requestID); e != nil {
				t.Fatal(e)
			}
			if e = takeover(requests[0]); e == nil {
				t.Fatal("takeover accepted changed route claim")
			}
			if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_route_claims SET target_runtime_id=? WHERE request_id=?`, targetRuntime, requestID); e != nil {
				t.Fatal(e)
			}
			if _, e = conn.ExecContext(ctx, `CREATE TRIGGER fail_steer_takeover BEFORE UPDATE OF epoch ON go_stable_agent_prompt_admissions BEGIN SELECT RAISE(ABORT,'injected'); END`); e != nil {
				t.Fatal(e)
			}
			if e = takeover(requests[0]); e == nil {
				t.Fatal("takeover ignored failed admission update")
			}
			var intentEpoch, admissionEpoch string
			if e = conn.QueryRowContext(ctx, `SELECT i.epoch,a.epoch FROM go_stable_agent_steer_intents i JOIN go_stable_agent_prompt_admissions a ON a.request_id=i.request_id WHERE i.request_id=?`, requestID).Scan(&intentEpoch, &admissionEpoch); e != nil || intentEpoch != strconv.FormatUint(owner.Grant().Epoch, 10) || admissionEpoch != intentEpoch {
				t.Fatalf("failed takeover changed ownership: %s %s %v", intentEpoch, admissionEpoch, e)
			}
			if _, e = conn.ExecContext(ctx, `DROP TRIGGER fail_steer_takeover`); e != nil {
				t.Fatal(e)
			}
			publications := 0
			config := &ExperimentalAgentPromptIngressConfig{Settings: settings, Authorize: func(context.Context, *sql.Conn, string, string, runtimeipc.ForwardedRequest) error { return nil }, PublishSteer: func(string, string, string, string, json.RawMessage) error { publications++; return nil }}
			if worker == "takeover_prepared" || worker == "takeover_chain" {
				e = takeover(requests[0])
			} else {
				e = next.WithIngressControl(ctx, func() error {
					return m.serveAgentSteerUnderControl(ctx, config, next, nextService, source, target, requests[0])
				})
			}
			if e != nil {
				t.Fatalf("takeover: %v", e)
			}
			recovered, e := loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, next.Grant().Epoch, requests[0])
			wantPhase := "prepared"
			if worker == "takeover_attempting" {
				wantPhase = "attempting"
			} else if worker == "takeover_accepted" {
				wantPhase = "recorded"
			}
			if e != nil || recovered == nil || recovered.phase != wantPhase || recovered.intent.Command != prepared.Command || recovered.intent.Delivery != prepared.Delivery {
				t.Fatalf("takeover changed intent: %+v %v", recovered, e)
			}
			if worker == "takeover_attempting" {
				if publications != 0 {
					t.Fatal("uncertain command was published")
				}
				check, e := next.OpenStream(ctx)
				if e != nil {
					t.Fatal(e)
				}
				defer check.Close()
				if receipt, e := check.Command(ctx, prepared.Command); e != nil || receipt != nil {
					t.Fatalf("uncertain command was resent: %+v %v", receipt, e)
				}
			}
			if worker == "takeover_accepted" && (!recovered.settled || !recovered.reported || publications != 1) {
				t.Fatalf("accepted takeover not settled and reported: %+v publications=%d", recovered, publications)
			}
			return
		}
		var valid bool
		if e = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_agent_steer_route_claims WHERE request_id=? AND prior_epoch=? AND claimed_epoch=? AND source_task=? AND target_task=? AND source_session=? AND target_session=? AND source_generation=1 AND target_generation=1 AND source_runtime_id=? AND target_runtime_id=?)`, requestID, strconv.FormatUint(owner.Grant().Epoch, 10), strconv.FormatUint(next.Grant().Epoch, 10), source, target, sourceHost, targetHost, sourceRuntime, targetRuntime).Scan(&valid); e != nil || !valid || claims != 1 {
			t.Fatalf("claim bindings: %v %d %v", valid, claims, e)
		}
		if worker == "claim_changed" {
			if _, e = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_route_claims SET target_runtime_id='changed' WHERE request_id=?`, requestID); e != nil {
				t.Fatal(e)
			}
		}
		thirdRegistry := &runtimeipc.ControllerRegistry{}
		third, e := thirdRegistry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
		if e != nil || third.Grant().Epoch != next.Grant().Epoch+1 {
			t.Fatalf("second replacement controller: %v", e)
		}
		if count, e = claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, third.Grant().Epoch); e != nil || count != 2 {
			t.Fatalf("chain routes: %d %v", count, e)
		}
		if worker == "claim_changed" {
			if e = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_agent_steer_route_claims WHERE request_id=? AND claimed_epoch=?`, requestID, strconv.FormatUint(third.Grant().Epoch, 10)).Scan(&claims); e != nil || claims != 0 {
				t.Fatalf("changed predecessor extended: %d %v", claims, e)
			}
			return
		}
		if e = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_agent_steer_route_claims WHERE request_id=? AND ((prior_epoch=? AND claimed_epoch=?) OR (prior_epoch=? AND claimed_epoch=?))`, requestID, strconv.FormatUint(owner.Grant().Epoch, 10), strconv.FormatUint(next.Grant().Epoch, 10), strconv.FormatUint(next.Grant().Epoch, 10), strconv.FormatUint(third.Grant().Epoch, 10)).Scan(&claims); e != nil || claims != 2 {
			t.Fatalf("claim chain: %d %v", claims, e)
		}
		return
	}
	if err = owner.WithIngressControl(ctx, func() error {
		return m.reportSettledAgentSteerUnderControl(ctx, owner, service, source, target, requests[0], func(string, string, string, string, json.RawMessage) error {
			t.Fatal("unsettled steer was published")
			return nil
		}, nil)
	}); err == nil {
		t.Fatal("unsettled steer was reported")
	}
	var storedAction string
	if err = conn.QueryRowContext(ctx, `SELECT action_json FROM go_stable_agent_steer_intents WHERE request_id=?`, requestID).Scan(&storedAction); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_intents SET action_json=? WHERE request_id=?`, storedAction+" ", requestID); err != nil {
		t.Fatal(err)
	}
	if _, err = loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, owner.Grant().Epoch, requests[0]); err == nil {
		t.Fatal("recovery accepted changed action evidence")
	}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_intents SET action_json=? WHERE request_id=?`, storedAction, requestID); err != nil {
		t.Fatal(err)
	}
	queueReplay := func() {
		t.Helper()
		e := owner.WithIngressControl(ctx, func() error {
			return m.serveAgentPromptUnderControl(ctx, settings, owner, service, source, target, requests[0], func() uint64 { return uint64(time.Now().UnixMilli()) }, func(context.Context, *sql.Conn) error { t.Fatal("steer was readmitted as queue"); return nil }, nil, func(string) error { t.Fatal("steer scheduled the queue"); return nil }, func(json.RawMessage) error { t.Fatal("steer was reported by the queue path"); return nil })
		})
		if !errors.Is(e, errAgentPromptSteerRecovery) {
			t.Fatalf("steer entered queue recovery: %v", e)
		}
	}
	queueReplay()
	wrongRequest := requests[0]
	wrongRequest.Subject = json.RawMessage(`{"type":"agentPrompt","taskId":"` + target + `","prompt":"different","delivery":"steer"}`)
	if _, err = loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, owner.Grant().Epoch, wrongRequest); err == nil {
		t.Fatal("recovery accepted a different request")
	}
	if _, err = loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, owner.Grant().Epoch+1, requests[0]); err == nil {
		t.Fatal("recovery accepted a different controller epoch")
	}
	var phase, receipt string
	if err = conn.QueryRowContext(ctx, `SELECT i.phase,r.outcome FROM go_stable_agent_steer_intents i JOIN stable_runtime_receipts r ON r.request_id=i.request_id WHERE i.request_id=?`, requestID).Scan(&phase, &receipt); err != nil || phase != "prepared" || receipt != string(stableIngressPending) {
		t.Fatalf("stored host preparation: %s %s %v", phase, receipt, err)
	}
	var attempted *agentSteerIntent
	begin := func(candidate agentSteerIntent) error {
		return owner.WithIngressControl(ctx, func() error {
			var e error
			attempted, e = m.beginManagedAgentSteerAttemptUnderControl(ctx, settings, owner, service, candidate, func() uint64 { return uint64(time.Now().UnixMilli()) }, func(ctx context.Context, conn *sql.Conn) error {
				var n int
				if e := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id IN (?,?) AND boss_managed=0`, source, target).Scan(&n); e != nil {
					return e
				}
				if n != 2 {
					return ErrAgentPromptDenied
				}
				return nil
			})
			return e
		})
	}
	if closeTurn {
		event, _ := json.Marshal(map[string]any{"sessionId": targetHost, "event": map[string]any{"kind": "turnCancelled", "turnId": turn}})
		if _, err = fmt.Fprintln(stdin, string(event)); err != nil {
			t.Fatal(err)
		}
		if line, e := bufio.NewReader(stdout).ReadString('\n'); e != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("fixture turn close: %q %v", line, e)
		}
		for {
			state, e := stream.PendingRequestSet(ctx, owner.Grant().Epoch, targetRef)
			if e != nil {
				t.Fatal(e)
			}
			if state.HighWater > targetLink.AppliedSeq {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("host did not observe turn closure")
			}
			time.Sleep(time.Millisecond)
		}
		if err = begin(*prepared); !errors.Is(err, errAgentPromptGateBusy) {
			t.Fatalf("host-ahead turn closure: %v", err)
		}
		if err = conn.QueryRowContext(ctx, `SELECT phase FROM go_stable_agent_steer_intents WHERE request_id=?`, requestID).Scan(&phase); err != nil || phase != "prepared" {
			t.Fatalf("turn closure changed intent: %s %v", phase, err)
		}
		return
	}
	changed := *prepared
	changed.Input += " changed"
	if err = begin(changed); err == nil {
		t.Fatal("changed attribution was accepted")
	}
	if worker == "reject" {
		if err = begin(*prepared); err != nil || attempted == nil {
			t.Fatalf("prepare rejected attempt: %+v %v", attempted, err)
		}
		closed, _ := json.Marshal(map[string]any{"sessionId": targetHost, "event": map[string]any{"kind": "turnCancelled", "turnId": turn}})
		if _, err = fmt.Fprintln(stdin, string(closed)); err != nil {
			t.Fatal(err)
		}
		if line, e := bufio.NewReader(stdout).ReadString('\n'); e != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("close target turn: %q %v", line, e)
		}
		action, e := runtimeipc.SteerAction(attempted.Delivery, attempted.Turn, attempted.Input)
		if e != nil {
			t.Fatal(e)
		}
		rejected, e := owner.ExecuteOnce(ctx, attempted.Command, &attempted.TargetSession, action)
		if e != nil || !strings.Contains(string(rejected.Disposition), `"state":"rejected"`) {
			t.Fatalf("host did not reject closed turn: %+v %v", rejected, e)
		}
		if e = m.recordManagedAgentSteerReceipt(ctx, owner, *attempted, rejected); e != nil {
			t.Fatal(e)
		}
		if _, e = conn.ExecContext(ctx, `CREATE TRIGGER fail_rejection BEFORE UPDATE OF outcome ON stable_runtime_receipts BEGIN SELECT RAISE(ABORT,'injected'); END`); e != nil {
			t.Fatal(e)
		}
		if e = owner.WithIngressControl(ctx, func() error { return m.settleRejectedAgentSteerUnderControl(ctx, owner, *attempted) }); e == nil {
			t.Fatal("rejection settlement ignored write failure")
		}
		if e = conn.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, requestID).Scan(&receipt); e != nil || receipt != string(stableIngressPending) {
			t.Fatalf("failed rejection settlement changed receipt: %s %v", receipt, e)
		}
		if _, e = conn.ExecContext(ctx, `DROP TRIGGER fail_rejection`); e != nil {
			t.Fatal(e)
		}
		hub, e := transport.NewHub()
		if e != nil {
			t.Fatal(e)
		}
		hub.BeginRuntime(target, targetRuntime)
		sub, e := hub.Subscribe(transport.Admission{}, "")
		if e != nil {
			t.Fatal(e)
		}
		defer hub.Unsubscribe(sub)
		config := &ExperimentalAgentPromptIngressConfig{Settings: settings, Authorize: func(context.Context, *sql.Conn, string, string, runtimeipc.ForwardedRequest) error { return nil }, PublishSteer: func(task, runtime, delivery, kind string, payload json.RawMessage) error {
			if !hub.EmitAgentSteerOnce(task, runtime, delivery, kind, payload) {
				return ErrAgentPromptScheduleUnavailable
			}
			return nil
		}, ReleaseSteer: hub.ForgetAgentSteer}
		if e = owner.WithIngressControl(ctx, func() error {
			return m.serveAgentSteerUnderControl(ctx, config, owner, service, source, target, requests[0])
		}); e != nil {
			t.Fatalf("settle and report rejected steer: %v", e)
		}
		if len(sub.Messages) != 1 {
			t.Fatalf("rejection produced %d events", len(sub.Messages))
		}
		event := <-sub.Messages
		var rejection struct{ SubmissionID string }
		if event.Event.Kind != "steerRejected" || json.Unmarshal(event.Event.Payload, &rejection) != nil || rejection.SubmissionID != attempted.Delivery || !strings.Contains(string(event.Event.Payload), `"message":"host steer"`) {
			t.Fatalf("incorrect rejection event: %+v", event)
		}
		if e = owner.WithIngressControl(ctx, func() error {
			return m.reportSettledAgentSteerUnderControl(ctx, owner, service, source, target, requests[0], config.PublishSteer, config.ReleaseSteer)
		}); e != nil || len(sub.Messages) != 0 {
			t.Fatalf("rejection replay emitted another event: %v", e)
		}
		load(*attempted, "recorded", true)
		if e = conn.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, requestID).Scan(&receipt); e != nil || receipt != `{"outcome":"completed","result":{"type":"ack"}}` {
			t.Fatalf("rejected steer ingress result: %s %v", receipt, e)
		}
		snapshot, e := live.Get(target)
		if e != nil || string(snapshot["messages"]) != "[]" {
			t.Fatalf("rejected steer changed transcript: %s %v", snapshot["messages"], e)
		}
		return
	}
	if dispatch {
		var hostReceipt *runtimeipc.CommandReceipt
		if err = owner.WithTrySingleCommand(ctx, func(_ func(string, *runtimeipc.SessionRef, json.RawMessage) (runtimeipc.CommandReceipt, error)) error {
			return owner.WithIngressControl(ctx, func() error {
				attempt, _, e := m.beginAndDispatchManagedAgentSteerUnderControl(ctx, settings, owner, service, *prepared, func() uint64 { return uint64(time.Now().UnixMilli()) }, func(context.Context, *sql.Conn) error { return nil })
				if e == nil || attempt != nil {
					t.Fatal("busy command channel committed an attempt")
				}
				return nil
			})
		}); err != nil {
			t.Fatal(err)
		}
		if err = conn.QueryRowContext(ctx, `SELECT phase FROM go_stable_agent_steer_intents WHERE request_id=?`, requestID).Scan(&phase); err != nil || phase != "prepared" {
			t.Fatalf("busy command channel changed intent: %s %v", phase, err)
		}
		err = owner.WithIngressControl(ctx, func() error {
			var e error
			attempted, hostReceipt, e = m.beginAndDispatchManagedAgentSteerUnderControl(ctx, settings, owner, service, *prepared, func() uint64 { return uint64(time.Now().UnixMilli()) }, func(ctx context.Context, conn *sql.Conn) error {
				var n int
				if e := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id IN (?,?) AND boss_managed=0`, source, target).Scan(&n); e != nil {
					return e
				}
				if n != 2 {
					return ErrAgentPromptDenied
				}
				return nil
			})
			return e
		})
		if err != nil || attempted == nil || hostReceipt == nil || hostReceipt.CommandID != attempted.Command || !strings.Contains(string(hostReceipt.Disposition), `"providerAccepted"`) {
			t.Fatalf("managed steer dispatch: %+v %+v %v", attempted, hostReceipt, err)
		}
		if err = m.recoverManagedAgentSteerReceipt(ctx, owner, *attempted); err != nil {
			t.Fatalf("recover dispatched steer: %v", err)
		}
		load(*attempted, "recorded", false)
		current, currentColumns, err := live.BeginSessionUpdate(ctx, target)
		if err != nil {
			t.Fatal(err)
		}
		live.writeMu.Lock()
		busy := live.applySessionChangesWithTree(ctx, []LiveSessionChange{{Expected: current, Candidate: current, Columns: currentColumns}}, nil, nil, "", false, nil, nil, true)
		live.writeMu.Unlock()
		if !errors.Is(busy, errAgentPromptGateBusy) {
			t.Fatalf("busy settlement writer did not return promptly: %v", busy)
		}
		var acceptedReceipt string
		if err = conn.QueryRowContext(ctx, `SELECT receipt_json FROM go_stable_agent_steer_intents WHERE request_id=?`, requestID).Scan(&acceptedReceipt); err != nil {
			t.Fatal(err)
		}
		uncertain, _ := json.Marshal(runtimeipc.CommandReceipt{CommandID: attempted.Command, Disposition: json.RawMessage(`{"state":"uncertain","stage":"acceptanceUnknown","detail":"lost"}`)})
		if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_intents SET receipt_json=? WHERE request_id=?`, string(uncertain), requestID); err != nil {
			t.Fatal(err)
		}
		if _, err = m.settleManagedAgentSteer(ctx, owner, *attempted, 42); err == nil {
			t.Fatal("uncertain host receipt was treated as acceptance")
		}
		if err = owner.WithIngressControl(ctx, func() error { return m.settleRejectedAgentSteerUnderControl(ctx, owner, *attempted) }); err == nil {
			t.Fatal("uncertain host receipt was treated as rejection")
		}
		if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_intents SET receipt_json=? WHERE request_id=?`, acceptedReceipt, requestID); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_steer_settlement BEFORE UPDATE OF outcome ON stable_runtime_receipts BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
			t.Fatal(err)
		}
		if _, err = m.settleManagedAgentSteer(ctx, owner, *attempted, 42); err == nil {
			t.Fatal("injected settlement failure was ignored")
		}
		if err = conn.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, requestID).Scan(&receipt); err != nil || receipt != string(stableIngressPending) {
			t.Fatalf("failed settlement changed receipt: %s %v", receipt, err)
		}
		before, err := live.Get(target)
		if err != nil || string(before["messages"]) != "[]" {
			t.Fatalf("failed settlement changed transcript: %s %v", before["messages"], err)
		}
		restored, err := LoadLiveSessions(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		stored, _, err := restored.BeginSessionUpdate(ctx, target)
		if err != nil || string(stored["messages"]) != "[]" {
			t.Fatalf("failed settlement persisted transcript: %s %v", stored["messages"], err)
		}
		if _, err = conn.ExecContext(ctx, `DROP TRIGGER fail_steer_settlement`); err != nil {
			t.Fatal(err)
		}
		event, err := m.settleManagedAgentSteer(ctx, owner, *attempted, 42)
		if err != nil || !strings.Contains(string(event), `"message":"host steer"`) || !strings.Contains(string(event), source) {
			t.Fatalf("settle accepted steer: %s %v", event, err)
		}
		if err = conn.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, requestID).Scan(&receipt); err != nil || receipt != `{"outcome":"completed","result":{"type":"ack"}}` {
			t.Fatalf("settled ingress receipt: %s %v", receipt, err)
		}
		load(*attempted, "recorded", true)
		if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_settlements SET command_id=? WHERE request_id=?`, "10000000-0000-4000-8000-000000000099", requestID); err != nil {
			t.Fatal(err)
		}
		if _, err = loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, owner.Grant().Epoch, requests[0]); err == nil {
			t.Fatal("recovery accepted a mismatched settlement")
		}
		if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_settlements SET command_id=? WHERE request_id=?`, attempted.Command, requestID); err != nil {
			t.Fatal(err)
		}
		queueReplay()
		snapshot, err := live.Get(target)
		if err != nil {
			t.Fatal(err)
		}
		var messages []map[string]json.RawMessage
		if err = json.Unmarshal(snapshot["messages"], &messages); err != nil || len(messages) != 1 || jsonString(messages[0]["id"]) != attempted.Delivery || jsonString(messages[0]["content"]) != "host steer" || jsonString(messages[0]["turn_id"]) != productTurn || jsonString(messages[0]["sent_by_task"]) != source {
			t.Fatalf("settled transcript: %s %v", snapshot["messages"], err)
		}
		restored, err = LoadLiveSessions(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		stored, _, err = restored.BeginSessionUpdate(ctx, target)
		if err != nil || json.Unmarshal(stored["messages"], &messages) != nil || len(messages) != 1 || jsonString(messages[0]["id"]) != attempted.Delivery {
			t.Fatalf("settled transcript after reload: %s %v", stored["messages"], err)
		}
		if _, err = m.settleManagedAgentSteer(ctx, owner, *attempted, 42); err == nil {
			t.Fatal("steer settlement was applied twice")
		}
		hub, err := transport.NewHub()
		if err != nil {
			t.Fatal(err)
		}
		hub.BeginRuntime(target, targetRuntime)
		subscriber, err := hub.Subscribe(transport.Admission{}, "")
		if err != nil {
			t.Fatal(err)
		}
		defer hub.Unsubscribe(subscriber)
		calls := 0
		releases := 0
		release := func(task, runtime, delivery string) {
			releases++
			hub.ForgetAgentSteer(task, runtime, delivery)
		}
		publish := func(task, runtime, delivery, kind string, payload json.RawMessage) error {
			calls++
			if task != target || runtime != targetRuntime || delivery != attempted.Delivery || !hub.EmitAgentSteerOnce(task, runtime, delivery, kind, payload) {
				return errors.New("unexpected publication")
			}
			if calls == 1 {
				return io.ErrUnexpectedEOF
			}
			return nil
		}
		report := func() error {
			return owner.WithIngressControl(ctx, func() error {
				return m.reportSettledAgentSteerUnderControl(ctx, owner, service, source, target, requests[0], publish, release)
			})
		}
		if err = report(); !errors.Is(err, io.ErrUnexpectedEOF) {
			t.Fatalf("lost publication response: %v", err)
		}
		if releases != 0 {
			t.Fatal("deduplication was released before host acknowledgment")
		}
		if lostReport {
			if _, err = conn.ExecContext(ctx, `CREATE TABLE go_stable_agent_steer_reports (request_id TEXT PRIMARY KEY, command_id TEXT NOT NULL, delivery_id TEXT NOT NULL)`); err != nil {
				t.Fatal(err)
			}
			if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_steer_report BEFORE INSERT ON go_stable_agent_steer_reports BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
				t.Fatal(err)
			}
			if err = report(); err == nil {
				t.Fatal("host acknowledgment lost its local write failure")
			}
			if releases != 0 {
				t.Fatal("failed local acknowledgment released deduplication")
			}
			for _, task := range []string{source, target} {
				if e := ensureSwitchCanRetireIntents(ctx, conn, task, nil); e == nil {
					t.Fatal("unrecorded acknowledgment released the switch fence")
				}
			}
			if _, err = conn.ExecContext(ctx, `DROP TRIGGER fail_steer_report`); err != nil {
				t.Fatal(err)
			}
			cursor := ""
			resumed, stopRecovery := context.WithCancel(ctx)
			recoveredSignal, done := make(chan struct{}, 1), make(chan error, 1)
			route := certifiedIngressRoute(func(_ context.Context, req runtimeipc.ForwardedRequest, _ bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func(), bool) {
				return source, req.Session, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage { return nil }, func() {}, true
			})
			go func() {
				done <- runCertifiedIngressService(resumed, owner, db, route, func(ctx context.Context, stream *runtimeipc.Client) error {
					if e := m.recoverSettledAgentSteerReports(ctx, owner, stream, publish, release, &cursor); e != nil {
						return e
					}
					var count int
					if e := db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_agent_steer_reports WHERE request_id=?`, requestID).Scan(&count); e != nil {
						return e
					}
					if count == 1 {
						select {
						case recoveredSignal <- struct{}{}:
						default:
						}
					}
					return nil
				}, nil)
			}()
			select {
			case <-recoveredSignal:
			case e := <-done:
				stopRecovery()
				t.Fatalf("report recovery service stopped: %v", e)
			case <-ctx.Done():
				stopRecovery()
				t.Fatal("report recovery service did not complete")
			}
			stopRecovery()
			if e := <-done; !errors.Is(e, context.Canceled) {
				t.Fatalf("stop report recovery service: %v", e)
			}
		} else if err = report(); err != nil {
			t.Fatalf("retry steer publication and report: %v", err)
		}
		if err = report(); err != nil {
			t.Fatalf("replay completed host result: %v", err)
		}
		if releases != 1 {
			t.Fatalf("deduplication release count: %d", releases)
		}
		if len(subscriber.Messages) != 1 || (<-subscriber.Messages).Event.Kind != "steerAccepted" {
			t.Fatal("steer acceptance was not published exactly once")
		}
		hostResult, err := service.ServiceIngressInspect(ctx, owner.Grant().Epoch, sourceRef, requestID)
		if err != nil || hostResult == nil || !strings.Contains(string(hostResult.Disposition), `"state":"completed"`) {
			t.Fatalf("reported host result: %+v %v", hostResult, err)
		}
		recovered, err := loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, owner.Grant().Epoch, requests[0])
		if err != nil || recovered == nil || !recovered.reported {
			t.Fatalf("durable host acknowledgment: %+v %v", recovered, err)
		}
		for _, task := range []string{source, target} {
			if err = ensureSwitchCanRetireIntents(ctx, conn, task, nil); err != nil {
				t.Fatalf("reported steer kept the switch fence: %v", err)
			}
		}
		if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_reports SET command_id=? WHERE request_id=?`, "10000000-0000-4000-8000-000000000099", requestID); err != nil {
			t.Fatal(err)
		}
		if err = ensureSwitchCanRetireIntents(ctx, conn, target, nil); err == nil {
			t.Fatal("mismatched acknowledgment released the switch fence")
		}
		if _, err = conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_reports SET command_id=? WHERE request_id=?`, attempted.Command, requestID); err != nil {
			t.Fatal(err)
		}
		if err = begin(*prepared); err == nil {
			t.Fatal("dispatched steer was attempted twice")
		}
		if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			t.Fatal(err)
		}
		if err = deleteStoredSessionRows(ctx, conn, target); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
			t.Fatal(err)
		}
		if _, err = loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, owner.Grant().Epoch, requests[0]); err == nil {
			t.Fatal("recovered a deleted task's redacted steer")
		}
		return
	}
	if err = begin(*prepared); err != nil || attempted == nil || attempted.ProductTurn != productTurn {
		t.Fatalf("managed host attempt: %+v %v", attempted, err)
	}
	committedAttempt := *attempted
	load(committedAttempt, "attempting", false)
	if err = begin(*prepared); err == nil {
		t.Fatal("managed host attempt was repeated")
	}
	attempted = &committedAttempt
	var storedProduct string
	if err = conn.QueryRowContext(ctx, `SELECT phase,product_turn_id FROM go_stable_agent_steer_intents WHERE request_id=?`, requestID).Scan(&phase, &storedProduct); err != nil || phase != "attempting" || storedProduct != productTurn {
		t.Fatalf("stored host attempt: %s %s %v", phase, storedProduct, err)
	}
	if _, err = conn.ExecContext(ctx, `PRAGMA busy_timeout=0`); err != nil {
		t.Fatal(err)
	}
	cert := &agentPromptRouteCertification{source: agentPromptRouteProof{link: sourceLink, runtime: sourceRuntime, epoch: owner.Grant().Epoch}, target: &agentPromptRouteProof{link: targetLink, runtime: targetRuntime, epoch: owner.Grant().Epoch}}
	if err = withCertifiedAgentSteerDispatch(ctx, db, cert, *attempted, func(agentSteerIntent) error {
		if _, e := conn.ExecContext(ctx, `UPDATE sessions SET title=title WHERE id=?`, target); e == nil {
			t.Fatal("a separate database writer changed the target during dispatch")
		} else {
			var sqliteErr sqlite3.Error
			if !errors.As(e, &sqliteErr) || (sqliteErr.Code != sqlite3.ErrBusy && sqliteErr.Code != sqlite3.ErrLocked) {
				t.Fatalf("writer failed for an unrelated reason: %v", e)
			}
		}
		return nil
	}); err != nil {
		t.Fatalf("dispatch writer reservation: %v", err)
	}
	var unknown *runtimeipc.CommandOutcomeUnknown
	if err = m.recoverManagedAgentSteerReceipt(ctx, owner, *attempted); !errors.As(err, &unknown) || unknown.CommandID != attempted.Command {
		t.Fatalf("missing host command was not left uncertain: %v", err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT phase FROM go_stable_agent_steer_intents WHERE request_id=?`, requestID).Scan(&phase); err != nil || phase != "attempting" {
		t.Fatalf("missing command changed intent: %s %v", phase, err)
	}
	stale := *attempted
	stale.Epoch++
	if err = m.recoverManagedAgentSteerReceipt(ctx, owner, stale); err == nil {
		t.Fatal("recovery accepted a different controller epoch")
	}
	action, err := runtimeipc.SteerAction(attempted.Delivery, attempted.Turn, attempted.Input)
	if err != nil {
		t.Fatal(err)
	}
	hostReceipt, err := owner.ExecuteOnce(ctx, attempted.Command, &attempted.TargetSession, action)
	if err != nil || hostReceipt.CommandID != attempted.Command || !strings.Contains(string(hostReceipt.Disposition), `"providerAccepted"`) {
		t.Fatalf("host steer receipt: %+v %v", hostReceipt, err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_agent_steer_record BEFORE UPDATE ON go_stable_agent_steer_intents WHEN NEW.phase='recorded' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = m.recordManagedAgentSteerReceipt(ctx, owner, *attempted, hostReceipt); err == nil {
		t.Fatal("injected receipt write failure was ignored")
	}
	var storedReceipt sql.NullString
	if err = conn.QueryRowContext(ctx, `SELECT phase,receipt_json FROM go_stable_agent_steer_intents WHERE request_id=?`, requestID).Scan(&phase, &storedReceipt); err != nil || phase != "attempting" || storedReceipt.Valid {
		t.Fatalf("failed receipt write changed intent: %s %+v %v", phase, storedReceipt, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER fail_agent_steer_record`); err != nil {
		t.Fatal(err)
	}
	changed = *attempted
	changed.Input += " changed"
	if err = m.recordManagedAgentSteerReceipt(ctx, owner, changed, hostReceipt); err == nil {
		t.Fatal("changed action was accepted with a host receipt")
	}
	if err = m.recoverManagedAgentSteerReceipt(ctx, owner, *attempted); err != nil {
		t.Fatalf("recover host receipt: %v", err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT i.phase,i.receipt_json,r.outcome FROM go_stable_agent_steer_intents i JOIN stable_runtime_receipts r ON r.request_id=i.request_id WHERE i.request_id=?`, requestID).Scan(&phase, &storedReceipt, &receipt); err != nil || phase != "recorded" || !storedReceipt.Valid || !strings.Contains(storedReceipt.String, attempted.Command) || !strings.Contains(storedReceipt.String, `"providerAccepted"`) || receipt != string(stableIngressPending) {
		t.Fatalf("stored host receipt: %s %+v %s %v", phase, storedReceipt, receipt, err)
	}
	if err = m.recordManagedAgentSteerReceipt(ctx, owner, *attempted, hostReceipt); err == nil {
		t.Fatal("recorded host receipt was overwritten")
	}
}
