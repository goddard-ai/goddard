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
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func testStableIngressServiceAgainstHost(t *testing.T, ctx context.Context, root string, owner *runtimeipc.SharedController, db *sql.DB, sessionID string) {
	t.Helper()
	controller, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer controller.Close()
	if _, err = controller.Reconcile(ctx, owner.Grant().Epoch); err != nil {
		t.Fatal(err)
	}
	session := runtimeipc.SessionRef{SessionID: sessionID, Generation: 1}
	grant, err := controller.IssueGrant(ctx, owner.Grant().Epoch, session, 60000)
	if err != nil {
		t.Fatal(err)
	}
	service, err := owner.OpenServiceStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer service.Close()
	endpoint, err := runtimeipc.ReadEndpoint(root)
	if err != nil {
		t.Fatal(err)
	}
	agent, err := net.Dial("unix", endpoint.Socket)
	if err != nil {
		t.Fatal(err)
	}
	defer agent.Close()
	call := func(request any) json.RawMessage {
		t.Helper()
		data, e := json.Marshal(request)
		if e != nil {
			t.Fatal(e)
		}
		var size [4]byte
		binary.BigEndian.PutUint32(size[:], uint32(len(data)))
		if _, e = agent.Write(append(size[:], data...)); e != nil {
			t.Fatal(e)
		}
		if _, e = io.ReadFull(agent, size[:]); e != nil {
			t.Fatal(e)
		}
		data = make([]byte, binary.BigEndian.Uint32(size[:]))
		if _, e = io.ReadFull(agent, data); e != nil {
			t.Fatal(e)
		}
		return data
	}
	if reply := call(map[string]any{"namespace": endpoint.Namespace, "auth": map[string]any{"role": "agent", "grant": grant}}); !strings.Contains(string(reply), `"response":"ok"`) {
		t.Fatal("agent authentication failed")
	}
	const id = "10000000-0000-4000-8000-000000000091"
	reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": id, "class": "cli", "subject": map[string]any{"type": "fixture"}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}})
	if !strings.Contains(string(reply), `"response":"ingress"`) {
		t.Fatal("agent ingress failed")
	}
	calls := 0
	routed := false
	route := func(_ context.Context, request runtimeipc.ForwardedRequest, _ bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func()) {
		if !routed {
			return "", runtimeipc.SessionRef{}, nil, nil
		}
		return "10000000-0000-4000-8000-000000000092", session, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
			calls++
			return json.RawMessage(`{"outcome":"completed","result":{"ok":true}}`)
		}, func() {}
	}
	if err = ServiceStableIngress(ctx, owner, service, db, route, 42, 0); err != nil || calls != 0 {
		t.Fatalf("unattached route: %v", err)
	}
	routed = true
	if err = ServiceStableIngress(ctx, owner, service, db, route, 43, 0); err != nil || calls != 1 {
		t.Fatalf("attached route: %v calls=%d", err, calls)
	}
	if err = ServiceStableIngress(ctx, owner, service, db, route, 44, 0); err != nil || calls != 1 {
		t.Fatalf("completed route replay: %v calls=%d", err, calls)
	}
	reply = call(map[string]any{"op": "ingressQuery", "requestId": id})
	if !strings.Contains(string(reply), `"state":"completed"`) {
		t.Fatalf("agent did not receive completion: %s", reply)
	}
	const replayID = "10000000-0000-4000-8000-000000000094"
	call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": replayID, "class": "cli", "subject": map[string]any{"type": "agentResources", "operation": map[string]any{"action": "acquire"}}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}})
	if _, err = db.ExecContext(ctx, `INSERT INTO stable_runtime_receipts VALUES(?,?,?,?,?,?)`, replayID, "10000000-0000-4000-8000-000000000092", 1, "cli", `{"outcome":"completed","result":{"replayed":true}}`, 44); err != nil {
		t.Fatal(err)
	}
	replayRoute := func(_ context.Context, _ runtimeipc.ForwardedRequest, replay bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func()) {
		if !replay {
			t.Fatal("recorded receipt required a resource preflight")
		}
		return "10000000-0000-4000-8000-000000000092", session, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
			t.Fatal("recorded receipt reexecuted")
			return nil
		}, func() {}
	}
	if err = ServiceStableIngress(ctx, owner, service, db, replayRoute, 45, 0); err != nil {
		t.Fatal(err)
	}
	if reply = call(map[string]any{"op": "ingressQuery", "requestId": replayID}); !strings.Contains(string(reply), `"replayed":true`) {
		t.Fatalf("receipt not replayed: %s", reply)
	}
	const loopID = "10000000-0000-4000-8000-000000000093"
	call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": loopID, "class": "cli", "subject": map[string]any{"type": "fixture"}, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}})
	loopCtx, stopLoop := context.WithCancel(ctx)
	done := make(chan error, 1)
	executed := make(chan struct{}, 1)
	loopRoute := func(context.Context, runtimeipc.ForwardedRequest, bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func()) {
		return "10000000-0000-4000-8000-000000000092", session, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage {
			executed <- struct{}{}
			return json.RawMessage(`{"outcome":"completed","result":{"ok":true}}`)
		}, func() {}
	}
	go func() { done <- RunStableIngressService(loopCtx, owner, db, loopRoute) }()
	select {
	case <-executed:
	case err := <-done:
		stopLoop()
		t.Fatalf("service stopped before execution: %v", err)
	case <-ctx.Done():
		stopLoop()
		t.Fatal("service did not execute")
	}
	for {
		reply = call(map[string]any{"op": "ingressQuery", "requestId": loopID})
		if strings.Contains(string(reply), `"state":"completed"`) {
			break
		}
		if ctx.Err() != nil {
			stopLoop()
			t.Fatal("service did not report completion")
		}
		time.Sleep(10 * time.Millisecond)
	}
	stopLoop()
	if err = <-done; !errors.Is(err, context.Canceled) {
		t.Fatalf("service cancellation: %v", err)
	}
	select {
	case <-executed:
		t.Fatal("service executed the request twice")
	default:
	}
}

type lostApprovalReceipt struct {
	owner stableCommandOwner
	calls int
}

type beforeCancelCommander struct {
	owner  stableCommandOwner
	before func()
}

type failStableAck struct{ StableRuntimeReader }

func (f failStableAck) Acknowledge(context.Context, uint64, runtimeipc.EventCursor) error {
	return errors.New("injected lost acknowledgement")
}

func (c *beforeCancelCommander) Execute(ctx context.Context, command string, ref *runtimeipc.SessionRef, action json.RawMessage) (runtimeipc.CommandReceipt, error) {
	var op struct {
		Op string `json:"op"`
	}
	if json.Unmarshal(action, &op) == nil && op.Op == "cancelTurn" {
		c.before()
	}
	return c.owner.Execute(ctx, command, ref, action)
}

type uncertainConfigReceipt struct {
	owner      stableCommandOwner
	dispatched chan struct{}
}

func (u *uncertainConfigReceipt) Execute(ctx context.Context, command string, ref *runtimeipc.SessionRef, action json.RawMessage) (runtimeipc.CommandReceipt, error) {
	receipt, err := u.owner.Execute(ctx, command, ref, action)
	if err == nil {
		receipt.Disposition = json.RawMessage(`{"state":"uncertain","reason":"acceptanceUnknown"}`)
		close(u.dispatched)
	}
	return receipt, err
}

func (l *lostApprovalReceipt) Execute(ctx context.Context, command string, ref *runtimeipc.SessionRef, action json.RawMessage) (runtimeipc.CommandReceipt, error) {
	l.calls++
	if _, err := l.owner.Execute(ctx, command, ref, action); err != nil {
		return runtimeipc.CommandReceipt{}, err
	}
	return runtimeipc.CommandReceipt{}, errors.New("injected lost receipt")
}

func TestStableAttachmentRejectsUnreconciledInventory(t *testing.T) {
	host := &replayHost{}
	valid, err := host.Reconcile(context.Background(), 1)
	if err != nil {
		t.Fatal(err)
	}
	row := StableLink{RuntimeInstance: "00000000-0000-4000-8000-000000000006", RuntimeSessionID: "00000000-0000-4000-8000-000000000005", Generation: 1}
	for _, tc := range []struct {
		name, from, to string
		epoch          uint64
		ok             bool
	}{
		{"matching", "", "", 1, true},
		{"stale epoch", "", "", 2, false},
		{"foreign host", `00000000-0000-4000-8000-000000000006`, `00000000-0000-4000-8000-000000000009`, 1, false},
		{"foreign provider", `"adapter":"devin"`, `"adapter":"codex"`, 1, false},
		{"interrupted owner", `"state":"live"`, `"state":"interrupted"`, 1, false},
		{"generation changed", `"generation":1`, `"generation":2`, 1, false},
		{"unapplied ack", `"acknowledged":0`, `"acknowledged":1`, 1, false},
		{"pending request", `"pendingRequests":[]`, `"pendingRequests":["r"]`, 1, false},
		{"held command", `"heldCommands":0`, `"heldCommands":1`, 1, false},
		{"missing open turns", `"openTurns":[],`, ``, 1, false},
		{"invalid open turn", `"openTurns":[]`, `"openTurns":["invalid"]`, 1, false},
		{"duplicate open turn", `"openTurns":[]`, `"openTurns":["00000000-0000-4000-8000-000000000004","00000000-0000-4000-8000-000000000004"]`, 1, false},
		{"claim", `"claims":[]`, `"claims":[{}]`, 1, false},
		{"ingress", `"pendingIngress":[]`, `"pendingIngress":["x"]`, 1, false},
		{"duplicate epoch", `"epoch":1`, `"epoch":1,"epoch":1`, 1, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			body := string(valid)
			if tc.from != "" {
				body = strings.Replace(body, tc.from, tc.to, 1)
			}
			err := validateStableInventory(json.RawMessage(body), tc.epoch, row, "devin", nil)
			if (err == nil) != tc.ok {
				t.Fatalf("validation err=%v, want success=%v", err, tc.ok)
			}
		})
	}
}

func TestStoppedRecoveryRequiresTerminatedInventory(t *testing.T) {
	host := &replayHost{}
	raw, err := host.Reconcile(context.Background(), 1)
	if err != nil {
		t.Fatal(err)
	}
	row := StableLink{RuntimeInstance: "00000000-0000-4000-8000-000000000006", RuntimeSessionID: "00000000-0000-4000-8000-000000000005", Generation: 1}
	if err = reconcileStableInventoryState(raw, 1, row, "devin", nil, nil, false, nil, true); err == nil {
		t.Fatal("live session accepted as stopped")
	}
	stopped := json.RawMessage(strings.Replace(string(raw), `"state":"live"`, `"state":"terminated"`, 1))
	if err = reconcileStableInventoryState(stopped, 1, row, "devin", nil, nil, false, nil, true); err != nil {
		t.Fatal(err)
	}
	if err = reconcileStableInventoryState(stopped, 1, row, "devin", nil, nil, false, nil, false); err == nil {
		t.Fatal("stopped session accepted as live")
	}
}

func TestStableAttachmentInventoryAgainstRustFixture(t *testing.T) {
	for _, mode := range []string{"saved", "product", "stop_after_restart", "stop_write_failure", "receipt_write_failure", "settled_before_restart", "old_request", "untracked_stop_race", "untracked_stop_race_restart", "untracked_stop_live", "untracked_stop_working_snapshot", "untracked_stop_lost", "untracked_stop_ack_failure", "untracked_stop_write_failure", "untracked_stop_collision", "untracked_stop_ambiguous", "untracked_stop_host_held", "untracked_stop_stale_epoch", "untracked_stop_host_loss", "open_stop_race", "open_stop_race_restart", "open_stop_race_receipt_failure", "open_stop_already_completed", "open_stop_restart", "open_stop_lost", "open_stop_write_failure", "open_stop_collision", "prestart_stop", "prestart_stop_live", "prestart_stop_restart", "prestart_stop_lost", "prestart_stop_receipt_failure", "prestart_stop_write_failure", "prestart_stop_retire_failure", "prestart_stop_host_loss", "prestart_stop_ambiguous", "legacy_stopped", "legacy_untracked", "legacy_receipt_failure", "stale_epoch", "provider_terminated"} {
		t.Run(mode, func(t *testing.T) { testStableAttachmentInventoryAgainstRustFixture(t, mode) })
	}
}

func testStableAttachmentInventoryAgainstRustFixture(t *testing.T, mode string) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "private")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--root", root, "--namespace", "go-attach-fixture", "--enable-fake-adapter", "--enable-fake-devin", "--event-stdin")
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	eventReplies := bufio.NewReader(stdout)
	inject := func(event string) {
		t.Helper()
		if _, err := fmt.Fprintln(stdin, event); err != nil {
			t.Fatal(err)
		}
		line, err := eventReplies.ReadString('\n')
		if err != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("fixture event: %q %v", line, err)
		}
	}
	if err := cmd.Start(); err != nil {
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
			if info, err := os.Lstat(s.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(s.info, info) {
				_ = os.Remove(s.path)
			}
		}
	}()
	deadline := time.Now().Add(15 * time.Second)
	for {
		endpoint, err := runtimeipc.ReadEndpoint(root)
		if err == nil {
			paths := []string{endpoint.Socket}
			if endpoint.EmergencySocket != nil {
				paths = append(paths, *endpoint.EmergencySocket)
			}
			for _, path := range paths {
				if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, socket{path, info})
				}
			}
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("runtime fixture did not publish endpoint")
		}
		time.Sleep(10 * time.Millisecond)
	}
	raw, err := os.ReadFile(filepath.Join(root, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct {
		Controller string `json:"controller"`
	}
	if json.Unmarshal(raw, &identity) != nil || identity.Controller == "" {
		t.Fatal("invalid fixture identity")
	}
	// This deadline spans the entire scenario, including repeated host
	// reattachments and durable writes before the injected failure.
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()
	client, hello, err := runtimeipc.DialController(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	grant, err := client.AcquireControl(ctx, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	const session = "10000000-0000-4000-8000-000000000001"
	_, err = client.Execute(ctx, runtimeipc.ActionEnvelope{Namespace: hello.Namespace, RuntimeInstance: hello.RuntimeInstance, Epoch: grant.Epoch, RetryWindowID: grant.RetryWindowID, CommandID: "10000000-0000-4000-8000-000000000002", Action: json.RawMessage(`{"op":"admitSession","sessionId":"` + session + `","adapter":"fake","launch":null,"requested":{"options":null}}`)})
	if err != nil {
		t.Fatal(err)
	}
	inventory, err := client.Reconcile(ctx, grant.Epoch)
	if err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "10000000-0000-4000-8000-000000000003", Namespace: hello.Namespace, RuntimeInstance: hello.RuntimeInstance, RuntimeSessionID: session, Generation: 1, Status: "live"}
	if err = validateStableInventory(inventory, grant.Epoch, row, "fake", nil); err != nil {
		t.Fatalf("Rust inventory rejected: %v", err)
	}
	resolution, err := StableApprovalResolution("devin", "deny")
	if err != nil {
		t.Fatal(err)
	}
	envelope, err := StableResolveEnvelope(row, grant.Epoch, grant.RetryWindowID, "10000000-0000-4000-8000-000000000004", "unknown-request", resolution)
	if err != nil {
		t.Fatal(err)
	}
	receipt, err := client.Execute(ctx, envelope)
	if err != nil || !strings.Contains(string(receipt.Disposition), `"code":"unknownRequest"`) {
		t.Fatalf("unknown request resolution: %s %v", receipt.Disposition, err)
	}
	recovered, err := client.Command(ctx, envelope.CommandID)
	if err != nil || recovered == nil || string(recovered.Disposition) != string(receipt.Disposition) {
		t.Fatalf("resolution receipt recovery: %+v %v", recovered, err)
	}
	repeated, err := client.Execute(ctx, envelope)
	if err != nil || string(repeated.Disposition) != string(receipt.Disposition) {
		t.Fatalf("resolution command deduplication: %s %v", repeated.Disposition, err)
	}
	// Exercise the managed Go reattachment against the same surviving host.
	registry := &runtimeipc.ControllerRegistry{}
	owner, err := registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	const runtimeSession = "10000000-0000-4000-8000-000000000010"
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err = ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	testStableIngressServiceAgainstHost(t, ctx, root, owner, db, session)
	if mode == "saved" {
		testStableDeferredIngressAgainstHost(t, ctx, root, owner, db, session)
	}
	columns := SessionColumns{ID: "10000000-0000-4000-8000-000000000012", ProjectID: "10000000-0000-4000-8000-000000000013", Provider: "devin", Status: "working", Title: "task", CreatedAt: 1, UpdatedAt: 1}
	configuration := `{"type":"configuration","configuration":{"provider":"devin","options":{"mode":"ask"}},"auto_route":false}`
	columns.TaskConfiguration = &configuration
	value, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(value, "detail_loaded")
	value["runtime_mode"] = "ask"
	value["messages"] = []any{
		map[string]any{"id": "10000000-0000-4000-8000-000000000014", "turn_id": "10000000-0000-4000-8000-000000000015", "role": "user", "content": "prompt", "created_at": 1, "streaming": false},
		map[string]any{"id": "10000000-0000-4000-8000-000000000034", "turn_id": "10000000-0000-4000-8000-000000000015", "role": "user", "content": "held", "created_at": 1, "streaming": false},
		map[string]any{"id": "10000000-0000-4000-8000-000000000040", "turn_id": "10000000-0000-4000-8000-000000000015", "role": "user", "content": "unconfirmed", "created_at": 1, "streaming": false},
	}
	value["turns"] = []any{map[string]any{"id": "10000000-0000-4000-8000-000000000015", "turn_count": 1, "status": "running", "started_at": 1}}
	encoded, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	_ = json.Unmarshal(encoded, &fields)
	initial, err := PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = initial.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	projection, _ := ProjectSession(columns)
	encoded, _ = json.Marshal(projection)
	var skeleton map[string]json.RawMessage
	_ = json.Unmarshal(encoded, &skeleton)
	live := NewLiveSessions(db)
	if err = live.Put(skeleton); err != nil {
		t.Fatal(err)
	}
	manager := NewStableRuntimeManager(live, registry)
	first, err := manager.Admit(ctx, columns.ID, runtimeSession, root, identity.Controller, runtimeipc.CurrentHello(), StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir()}, 1)
	if err != nil {
		t.Fatal(err)
	}
	link, err := LoadStableLink(ctx, conn, columns.ID)
	if err != nil || link == nil || link.RuntimeSessionID != runtimeSession || link.Status != "live" {
		t.Fatalf("admitted runtime link: %+v %v", link, err)
	}
	if _, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello()); err == nil {
		t.Fatal("duplicate attachment accepted")
	}
	if err = first.Close(); err != nil {
		t.Fatal(err)
	}
	// Upgrading the daemon while this host survives must not provision
	// a new credential for a process that started without the helper.
	second, reattached, err := manager.StartOrReattach(ctx, columns.ID, "10000000-0000-4000-8000-000000000059", root, identity.Controller, runtimeipc.CurrentHello(), StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir(), Agent: true, AgentLaunch: &StableAgentLaunch{AllowExistingWithoutAgent: true}}, 1)
	if err != nil || !reattached || second.appliedOptions != nil {
		t.Fatalf("unconfirmed reattachment seeded options: reattached=%v err=%v", reattached, err)
	}
	if second.AgentProvisioned() {
		t.Fatal("a surviving launch gained an agent credential")
	}
	if err = first.Close(); err != nil {
		t.Fatal(err)
	}
	if _, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello()); err == nil {
		t.Fatal("stale close removed replacement")
	}
	// A request may already be checkpointed when a daemon restarts. Recreate
	// that state without applying the managed attachment's approval policy.
	inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"requestOpened","requestId":"restored-read","class":"approval","subject":{"toolCall":{"toolCallId":"read-tool","title":"Read task","kind":"execute","rawInput":{"command":"goddard-agent read task"}},"options":[{"optionId":"once","name":"Allow","kind":"allow_once"}]},"deadlineMs":null}}`)
	if os.Getenv("GODDARD_REQUIRE_PENDING_SET") != "" {
		snapshot, err := second.stream.PendingRequestSet(ctx, owner.Grant().Epoch, runtimeipc.SessionRef{SessionID: runtimeSession, Generation: 1})
		if err != nil || snapshot.RuntimeInstance != link.RuntimeInstance || len(snapshot.Requests) != 1 || snapshot.Requests[0].RequestID != "restored-read" || !strings.Contains(string(snapshot.Requests[0].Answer), `"state":"pending"`) || len(snapshot.Requests[0].Opened) == 0 {
			t.Fatalf("host request snapshot: %+v %v", snapshot, err)
		}
		if _, err := second.RecoveryProviderRequests(ctx); err == nil {
			t.Fatal("recovery accepted a host snapshot ahead of its committed cursor")
		}
	}
	newID := func() (string, error) { return "10000000-0000-4000-8000-000000000091", nil }
	if _, err = second.attachment.Poll(ctx, 100, 1, 1000, newID); err != nil {
		t.Fatal(err)
	}
	if os.Getenv("GODDARD_REQUIRE_PENDING_SET") != "" {
		events, err := second.RecoveryProviderRequests(ctx)
		if err != nil || len(events) != 1 || events[0].Kind != "permission" || !strings.Contains(string(events[0].Payload), `"requestId":"restored-read"`) {
			t.Fatalf("provider recovery requests: %+v %v", events, err)
		}
	}
	if err = second.Close(); err != nil {
		t.Fatal(err)
	}
	second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	restored, err := second.TakeRestoredRequests(ctx, 1, 1000, newID)
	if err != nil || len(restored) != 0 {
		t.Fatalf("restored read-only request: %+v %v", restored, err)
	}
	if os.Getenv("GODDARD_REQUIRE_PENDING_SET") != "" {
		if _, err := second.RecoveryProviderRequests(ctx); err == nil {
			t.Fatal("recovery accepted an in-flight automatic answer")
		}
	}
	checkRestored, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	resolved, err := checkRestored.PendingRequest(ctx, owner.Grant().Epoch, runtimeipc.SessionRef{SessionID: runtimeSession, Generation: 1}, "restored-read")
	if os.Getenv("GODDARD_REQUIRE_PENDING_SET") != "" {
		snapshot, snapshotErr := checkRestored.PendingRequestSet(ctx, owner.Grant().Epoch, runtimeipc.SessionRef{SessionID: runtimeSession, Generation: 1})
		if snapshotErr != nil || len(snapshot.Requests) != 1 || !strings.Contains(string(snapshot.Requests[0].Answer), `"state":"accepted"`) {
			t.Fatalf("accepted host request snapshot: %+v %v", snapshot, snapshotErr)
		}
	}
	_ = checkRestored.Close()
	if err != nil || resolved == nil || !strings.Contains(string(resolved.Answer), `"state":"accepted"`) {
		t.Fatalf("restored approval was not delivered: %+v %v", resolved, err)
	}
	inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"requestAnswered","requestId":"restored-read"}}`)
	if _, err = second.PollAndNotify(ctx, 100, 1, 1000, newID, nil, nil); err != nil {
		t.Fatal(err)
	}
	if os.Getenv("GODDARD_REQUIRE_PENDING_SET") != "" {
		events, err := second.RecoveryProviderRequests(ctx)
		if err != nil || len(events) != 0 {
			t.Fatalf("consumed provider recovery requests: %+v %v", events, err)
		}
		for _, id := range []string{"parallel-a", "parallel-b"} {
			inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"requestOpened","requestId":"` + id + `","class":"approval","subject":{"title":"Approve?"},"deadlineMs":null}}`)
		}
		if _, err = second.PollAndNotify(ctx, 100, 1, 1000, newID, nil, nil); err != nil {
			t.Fatal(err)
		}
		if _, err = second.RecoveryProviderRequests(ctx); err == nil {
			t.Fatal("recovery accepted two simultaneous permission cards")
		}
		for _, id := range []string{"parallel-a", "parallel-b"} {
			inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"requestAnswered","requestId":"` + id + `"}}`)
		}
		if _, err = second.PollAndNotify(ctx, 100, 1, 1000, newID, nil, nil); err != nil {
			t.Fatal(err)
		}
		if events, err = second.RecoveryProviderRequests(ctx); err != nil || len(events) != 0 {
			t.Fatalf("parallel requests did not settle: %+v %v", events, err)
		}
	}
	// A lost reply after provider acceptance must not cause another approval.
	lost := &lostApprovalReceipt{owner: second.owner}
	second.owner = lost
	inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"requestOpened","requestId":"uncertain-read","class":"approval","subject":{"toolCall":{"toolCallId":"read-tool-2","title":"Read task","kind":"execute","rawInput":{"command":"goddard-agent read task"}},"options":[{"optionId":"once","name":"Allow","kind":"allow_once"}]},"deadlineMs":null}}`)
	newID = func() (string, error) { return "10000000-0000-4000-8000-000000000092", nil }
	if _, err = second.PollAndNotify(ctx, 100, 1, 1000, newID, nil, nil); err == nil || lost.calls != 1 {
		t.Fatalf("lost approval receipt: calls=%d err=%v", lost.calls, err)
	}
	if err = second.Close(); err != nil {
		t.Fatal(err)
	}
	second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	if restored, err = second.TakeRestoredRequests(ctx, 1, 1000, newID); err != nil || len(restored) != 0 {
		t.Fatalf("uncertain approval restored: %+v %v", restored, err)
	}
	var replayed []StableDriverEvent
	if _, err = second.PollAndNotify(ctx, 100, 1, 1000, newID, func(events []StableDriverEvent) { replayed = append(replayed, events...) }, nil); err != nil {
		t.Fatal(err)
	}
	for _, event := range replayed {
		if event.Kind == "permission" {
			t.Fatalf("accepted approval was replayed: %+v", event)
		}
	}
	inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"requestAnswered","requestId":"uncertain-read"}}`)
	if _, err = second.PollAndNotify(ctx, 100, 1, 1000, newID, nil, nil); err != nil {
		t.Fatal(err)
	}
	// An uncertain configuration waits for provider activation without holding
	// the attachment gate, then clears its durable fence from host evidence.
	uncertainConfig := &uncertainConfigReceipt{owner: second.owner, dispatched: make(chan struct{})}
	second.owner = uncertainConfig
	waitModel := "wait-model"
	type configResult struct {
		applied bool
		err     error
	}
	configDone := make(chan configResult, 1)
	go func() {
		applied, err := second.ConfirmStableOptions(ctx, ctx, StableSessionOptions{Mode: "ask", Model: &waitModel}, func() (string, error) { return "10000000-0000-4000-8000-000000000095", nil }, nil)
		configDone <- configResult{applied, err}
	}()
	select {
	case <-uncertainConfig.dispatched:
	case <-ctx.Done():
		t.Fatal("configuration was not dispatched")
	}
	select {
	case result := <-configDone:
		t.Fatalf("configuration returned before activation: %+v", result)
	default:
	}
	polled := make(chan error, 1)
	go func() { _, err := second.Poll(ctx, 0, 1, 1000, newID); polled <- err }()
	select {
	case err := <-polled:
		if err != nil {
			t.Fatal(err)
		}
	case <-ctx.Done():
		t.Fatal("configuration wait blocked event polling")
	}
	inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"configActivated","revision":1,"boundary":"immediate","effective":{"provider":"devin","model":"wait-model","effort":null,"options":null}}}`)
	select {
	case result := <-configDone:
		t.Fatalf("configuration returned before activation replay: %+v", result)
	case <-time.After(100 * time.Millisecond):
	}
	if err = ensureNoUnresolvedStableConfig(ctx, conn, columns.ID); err == nil {
		t.Fatal("unreplayed activation cleared the configuration fence")
	}
	if _, err = second.Poll(ctx, 100, 1, 1000, newID); err != nil {
		t.Fatal(err)
	}
	select {
	case result := <-configDone:
		if result.err != nil || !result.applied {
			t.Fatalf("confirmed configuration: %+v", result)
		}
	case <-ctx.Done():
		t.Fatal("configuration did not observe activation")
	}
	second.owner = uncertainConfig.owner
	if err = ensureNoAmbiguousStableIntents(ctx, conn, columns.ID, link); err != nil {
		t.Fatalf("activation did not resolve configuration intent: %v", err)
	}
	if _, err = second.Poll(ctx, 100, 1, 1000, newID); err != nil {
		t.Fatal(err)
	}
	// A provider-accepted reconfiguration with a lost reply is recovered by
	// the same command ID, and fences prompt delivery until reconciliation.
	if _, err = conn.ExecContext(ctx, stableConfigIntentSchema); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_config_intent BEFORE INSERT ON go_stable_config_intents BEGIN SELECT RAISE(ABORT,'injected config intent failure'); END`); err != nil {
		t.Fatal(err)
	}
	model := "fixture-selected-model"
	blockedConfigCommand := "10000000-0000-4000-8000-000000000094"
	if _, err = second.ConfirmStableOptions(ctx, ctx, StableSessionOptions{Mode: "ask", Model: &model}, func() (string, error) { return blockedConfigCommand, nil }, nil); err == nil || !strings.Contains(err.Error(), "injected config intent failure") {
		t.Fatalf("configuration intent failure: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_config_intent`); err != nil {
		t.Fatal(err)
	}
	configCheckStream, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	blockedConfig, err := configCheckStream.Command(ctx, blockedConfigCommand)
	_ = configCheckStream.Close()
	if err != nil || blockedConfig != nil {
		t.Fatalf("failed intent reached host: %+v %v", blockedConfig, err)
	}
	lostConfig := &lostApprovalReceipt{owner: second.owner}
	second.owner = lostConfig
	configCommand := "10000000-0000-4000-8000-000000000093"
	if _, err = second.ConfirmStableOptions(ctx, ctx, StableSessionOptions{Mode: "ask", Model: &model}, func() (string, error) { return configCommand, nil }, nil); err == nil || lostConfig.calls != 1 {
		t.Fatalf("lost configuration receipt: calls=%d err=%v", lostConfig.calls, err)
	}
	if err = ensureNoAmbiguousStableIntents(ctx, conn, columns.ID, link); err == nil {
		t.Fatal("unknown configuration did not fence prompt delivery")
	}
	// Simulate a journal written by the earlier Go daemon, which marked the
	// provider's acceptance as resolved before activation had been replayed.
	legacyReceipt, _ := json.Marshal(runtimeipc.CommandReceipt{CommandID: configCommand, Disposition: json.RawMessage(`{"state":"providerAccepted"}`)})
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_config_intents SET resolved=1,receipt_json=? WHERE command_id=?`, string(legacyReceipt), configCommand); err != nil {
		t.Fatal(err)
	}
	if err = second.Close(); err != nil {
		t.Fatal(err)
	}
	second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	if err = ensureNoUnresolvedStableConfig(ctx, conn, columns.ID); err == nil {
		t.Fatal("accepted configuration cleared the fence before activation")
	}
	checkConfig, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	recoveredConfig, err := checkConfig.Command(ctx, configCommand)
	_ = checkConfig.Close()
	if err != nil || recoveredConfig == nil || !strings.Contains(string(recoveredConfig.Disposition), `"state":"providerAccepted"`) || lostConfig.calls != 1 {
		t.Fatalf("configuration recovery: %+v %v calls=%d", recoveredConfig, err, lostConfig.calls)
	}
	inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"configActivated","revision":2,"boundary":"immediate","effective":{"provider":"devin","model":"fixture-selected-model","effort":null,"options":null}}}`)
	if _, err = second.Poll(ctx, 100, 1, 1000, newID); err != nil {
		t.Fatal(err)
	}
	if applied, err := second.ConfirmStableOptions(ctx, ctx, StableSessionOptions{Mode: "ask", Model: &model}, func() (string, error) { t.Fatal("resent recovered configuration"); return "", nil }, nil); err != nil || !applied {
		t.Fatalf("recovered configuration activation: applied=%v err=%v", applied, err)
	}
	if err = ensureNoAmbiguousStableIntents(ctx, conn, columns.ID, link); err != nil {
		t.Fatalf("activation did not clear recovered configuration fence: %v", err)
	}
	if err = second.Close(); err != nil {
		t.Fatal(err)
	}
	startOpts := StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir(), Model: &model}
	second, reattached, err = manager.StartOrReattach(ctx, columns.ID, "10000000-0000-4000-8000-000000000060", root, identity.Controller, runtimeipc.CurrentHello(), startOpts, 1)
	if err != nil || !reattached || second.appliedOptions == nil {
		t.Fatalf("confirmed settings were not seeded on reattach: reattached=%v err=%v", reattached, err)
	}
	if applied, err := second.ConfirmStableOptions(ctx, ctx, StableSessionOptions{Mode: "ask", Model: &model}, func() (string, error) { t.Fatal("resent confirmed settings"); return "", nil }, nil); err != nil || !applied {
		t.Fatalf("cached reattachment settings: applied=%v err=%v", applied, err)
	}
	// Recover a saved stop rejection by querying its original identity against
	// the same host. An invalid generation produces a real host rejection while
	// leaving the recorded provider live.
	stopRow, err := LoadStableLink(ctx, conn, columns.ID)
	if err != nil || stopRow == nil {
		t.Fatalf("stop recovery link: %+v %v", stopRow, err)
	}
	const missingStop = "10000000-0000-4000-8000-000000000096"
	if err = insertSwitchStop(ctx, conn, *stopRow, missingStop); err != nil {
		t.Fatal(err)
	}
	if err = second.Close(); err != nil {
		t.Fatal(err)
	}
	if _, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello()); err == nil {
		t.Fatal("missing stop receipt allowed reattachment")
	}
	probe, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	missingReceipt, err := probe.Command(ctx, missingStop)
	_ = probe.Close()
	if err != nil || missingReceipt != nil {
		t.Fatalf("recovery resent missing stop: %+v %v", missingReceipt, err)
	}
	if err = deleteSwitchStop(ctx, conn, *stopRow, missingStop); err != nil {
		t.Fatal(err)
	} // Isolated fixture cleanup only.
	second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	const rejectedStop = "20000000-0000-4000-8000-000000000095"
	if err = insertSwitchStop(ctx, conn, *stopRow, rejectedStop); err != nil {
		t.Fatal(err)
	}
	wrongRef := &runtimeipc.SessionRef{SessionID: stopRow.RuntimeSessionID, Generation: stopRow.Generation + 1}
	rejectedStopReceipt, err := owner.Execute(ctx, rejectedStop, wrongRef, json.RawMessage(`{"op":"stopSession"}`))
	if err != nil || !strings.Contains(string(rejectedStopReceipt.Disposition), `"state":"rejected"`) {
		t.Fatalf("stop rejection: %s %v", rejectedStopReceipt.Disposition, err)
	}
	if err = second.Close(); err != nil {
		t.Fatal(err)
	}
	second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatalf("reattach after rejected stop: %v", err)
	}
	if err = ensureNoPendingSwitchStop(ctx, conn, columns.ID); err != nil {
		t.Fatalf("rejected stop was not cleared: %v", err)
	}
	if err = second.Close(); err != nil {
		t.Fatal(err)
	}
	otherModel := "different-model"
	startOpts.Model = &otherModel
	second, reattached, err = manager.StartOrReattach(ctx, columns.ID, "10000000-0000-4000-8000-000000000061", root, identity.Controller, runtimeipc.CurrentHello(), startOpts, 1)
	if err != nil || !reattached || second.appliedOptions != nil {
		t.Fatalf("mismatched reattachment seeded options: reattached=%v err=%v", reattached, err)
	}
	rejected, err := second.CancelTurn(ctx, "10000000-0000-4000-8000-000000000015", "10000000-0000-4000-8000-000000000018")
	if err != nil || !strings.Contains(string(rejected.Disposition), `"state":"rejected"`) || len(second.attachment.gate.cancelling) != 0 {
		t.Fatalf("Rust host cancellation rejection: %s %v", rejected.Disposition, err)
	}
	// Exercise a real held submission across attachment replacement. The fake
	// provider's events are injected explicitly; host journaling and gating are real.
	const hostTurn = "10000000-0000-4000-8000-000000000024"
	const heldCommand = "10000000-0000-4000-8000-000000000025"
	missing := StableSubmission{MessageID: "10000000-0000-4000-8000-000000000099", ProductTurnID: "10000000-0000-4000-8000-000000000015", DeliveryID: "10000000-0000-4000-8000-000000000038", RuntimeTurnID: hostTurn, PermitCommandID: "10000000-0000-4000-8000-000000000039", SubmitCommandID: "10000000-0000-4000-8000-000000000037", Input: "unsaved"}
	if _, err = second.SubmitSavedPrompt(ctx, missing); err == nil {
		t.Fatal("unsaved prompt reached dispatch")
	}
	if _, err = conn.ExecContext(ctx, stableIntentSchema); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_intent_insert BEFORE INSERT ON go_stable_submission_intents BEGIN SELECT RAISE(ABORT, 'injected intent failure'); END`); err != nil {
		t.Fatal(err)
	}
	blocked := StableSubmission{MessageID: "10000000-0000-4000-8000-000000000014", ProductTurnID: "10000000-0000-4000-8000-000000000015", DeliveryID: "10000000-0000-4000-8000-000000000041", RuntimeTurnID: hostTurn, PermitCommandID: "10000000-0000-4000-8000-000000000042", SubmitCommandID: "10000000-0000-4000-8000-000000000043", Input: "blocked"}
	if _, err = second.SubmitSavedPrompt(ctx, blocked); err == nil || !strings.Contains(err.Error(), "injected intent failure") {
		t.Fatalf("intent failure: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER fail_intent_insert`); err != nil {
		t.Fatal(err)
	}
	blockedStream, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	blockedReceipt, err := blockedStream.Command(ctx, blocked.SubmitCommandID)
	_ = blockedStream.Close()
	if err != nil || blockedReceipt != nil {
		t.Fatalf("failed intent reached host: %+v %v", blockedReceipt, err)
	}
	if mode != "prestart_stop_live" {
		if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_intent_receipt BEFORE UPDATE ON go_stable_submission_intents BEGIN SELECT RAISE(ABORT, 'injected receipt failure'); END`); err != nil {
			t.Fatal(err)
		}
	}
	_, err = second.SubmitSavedPrompt(ctx, StableSubmission{MessageID: "10000000-0000-4000-8000-000000000014", ProductTurnID: "10000000-0000-4000-8000-000000000015", DeliveryID: "10000000-0000-4000-8000-000000000027", RuntimeTurnID: hostTurn, PermitCommandID: "10000000-0000-4000-8000-000000000035", SubmitCommandID: "10000000-0000-4000-8000-000000000026", Input: "first"})
	if mode == "prestart_stop_live" {
		if err != nil {
			t.Fatal(err)
		}
	} else {
		if err == nil || !strings.Contains(err.Error(), "injected receipt failure") {
			t.Fatalf("expected lost receipt write: %v", err)
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, columns.ID, "10000000-0000-4000-8000-000000000026")
		if err != nil || intent == nil || intent.State != "attempting" || intent.Receipt != nil || intent.Submission.Input != "first" {
			t.Fatalf("lost durable intent: %+v %v", intent, err)
		}
		if _, err = conn.ExecContext(ctx, `DROP TRIGGER fail_intent_receipt`); err != nil {
			t.Fatal(err)
		}
		if err = second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatal(err)
		}
	}
	intent, err := LoadStableSubmissionIntent(ctx, conn, columns.ID, "10000000-0000-4000-8000-000000000026")
	if err != nil || intent == nil || intent.State != "recorded" || intent.Receipt == nil {
		t.Fatalf("submission receipt unavailable: %+v %v", intent, err)
	}
	intent, err = second.ReconcileSubmission(ctx, "10000000-0000-4000-8000-000000000026")
	if err != nil || intent == nil || intent.Receipt == nil || !strings.Contains(string(intent.Receipt.Disposition), `"state":"providerAccepted"`) {
		t.Fatalf("recover original receipt: %+v %v", intent, err)
	}

	if _, err = second.SubmitSavedPrompt(ctx, StableSubmission{MessageID: "10000000-0000-4000-8000-000000000014", ProductTurnID: "10000000-0000-4000-8000-000000000015", DeliveryID: "10000000-0000-4000-8000-000000000027", RuntimeTurnID: hostTurn, PermitCommandID: "10000000-0000-4000-8000-000000000035", SubmitCommandID: "10000000-0000-4000-8000-000000000026", Input: "first"}); err == nil {
		t.Fatal("duplicate local submission accepted")
	}
	checkAbsent, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	unrecorded, err := checkAbsent.Command(ctx, missing.SubmitCommandID)
	_ = checkAbsent.Close()
	if err != nil || unrecorded != nil {
		t.Fatalf("unsaved prompt reached host: %+v %v", unrecorded, err)
	}
	if strings.HasPrefix(mode, "untracked_stop_") {
		// Model a surviving host owned by the Rust daemon: its submission
		// never had a Go-only durable intent.
		if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_submission_intents WHERE submit_command_id=?`, "10000000-0000-4000-8000-000000000026"); err != nil {
			t.Fatal(err)
		}
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnStarted","turnId":"` + hostTurn + `","deliveryId":"10000000-0000-4000-8000-000000000027"}}`)
		if mode == "untracked_stop_ambiguous" {
			inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnStarted","turnId":"40000000-0000-4000-8000-000000000011","deliveryId":"40000000-0000-4000-8000-000000000012"}}`)
		}
		probe, err := owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer probe.Close()
		for {
			inventory, err := probe.Reconcile(ctx, owner.Grant().Epoch)
			if err != nil {
				t.Fatal(err)
			}
			if strings.Contains(string(inventory), hostTurn) && (mode != "untracked_stop_ambiguous" || strings.Contains(string(inventory), "40000000-0000-4000-8000-000000000011")) {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("untracked host turn did not open")
			}
			time.Sleep(10 * time.Millisecond)
		}
		if err = second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatal(err)
		}
		if mode == "untracked_stop_working_snapshot" {
			if _, err := second.RecoveryWorkingTurn(ctx); !errors.Is(err, ErrWorkingTurnEventsPending) {
				t.Fatalf("unapplied host turn did not request catch-up: %v", err)
			}
			newID := func() (string, error) { return "40000000-0000-4000-8000-000000000071", nil }
			if _, err := second.PollAndNotify(ctx, 100, 2, 2000, newID, nil, nil); err != nil {
				t.Fatal(err)
			}
			if working, err := second.RecoveryWorkingTurn(ctx); err != nil || !working {
				t.Fatalf("committed working turn unavailable: %v %v", working, err)
			}
			if turn, err := second.RecoveryWorkingTurnID(ctx); err != nil || turn != hostTurn {
				t.Fatalf("committed working turn identity: %q %v", turn, err)
			}
			if err := second.Close(); err != nil {
				t.Fatal(err)
			}
			second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatal(err)
			}
			if working, err := second.RecoveryWorkingTurn(ctx); err != nil || !working {
				t.Fatalf("reattached working turn unavailable: %v %v", working, err)
			}
			testManagedPreparedAskTakeover(t, ctx, root, owner, second, db, columns.ID, runtimeipc.SessionRef{SessionID: runtimeSession, Generation: 1}, hostTurn)
			if _, err := second.StopCurrent(ctx, "40000000-0000-4000-8000-000000000072", 3, StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, newID); err != nil {
				t.Fatal(err)
			}
			if working, _ := second.RecoveryWorkingTurn(ctx); working {
				t.Fatal("cancelling turn was accepted as working")
			}
			if turn, _ := second.RecoveryWorkingTurnID(ctx); turn != "" {
				t.Fatal("cancelling turn exposed as working")
			}
			return
		}
		const cancelID = "40000000-0000-4000-8000-000000000001"
		var replacement *runtimeipc.SharedController
		if mode == "untracked_stop_stale_epoch" {
			replacement, err = (&runtimeipc.ControllerRegistry{}).Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatal(err)
			}
		} else if mode == "untracked_stop_host_loss" {
			if err = cmd.Process.Kill(); err != nil {
				t.Fatal(err)
			}
		}
		if mode == "untracked_stop_write_failure" {
			if _, err = conn.ExecContext(ctx, stableDeferredCancelSchema); err != nil {
				t.Fatal(err)
			}
			if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_untracked_stop BEFORE INSERT ON go_stable_deferred_cancels BEGIN SELECT RAISE(ABORT,'injected untracked Stop failure'); END`); err != nil {
				t.Fatal(err)
			}
		} else if mode == "untracked_stop_collision" {
			if err = insertStableConfigIntent(ctx, conn, *link, cancelID, 987654, json.RawMessage(`{"op":"reconfigure","revision":987654,"target":{}}`)); err != nil {
				t.Fatal(err)
			}
		}
		race := mode == "untracked_stop_race" || mode == "untracked_stop_race_restart" || mode == "untracked_stop_ack_failure"
		if race {
			second.owner = &beforeCancelCommander{owner: second.owner, before: func() {
				inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCompleted","turnId":"` + hostTurn + `","result":{"turn":{"status":"completed"}}}}`)
				for {
					receipt, err := probe.Command(ctx, "10000000-0000-4000-8000-000000000026")
					if err != nil {
						t.Fatal(err)
					}
					if receipt != nil && strings.Contains(string(receipt.Disposition), `"state":"terminal"`) {
						break
					}
					if ctx.Err() != nil {
						t.Fatal("untracked host turn did not finish")
					}
					time.Sleep(10 * time.Millisecond)
				}
			}}
		} else if mode == "untracked_stop_lost" {
			second.owner = &lostApprovalReceipt{owner: second.owner}
		}
		receipt, err := second.StopCurrent(ctx, cancelID, 2, StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "40000000-0000-4000-8000-000000000002", nil })
		if mode == "untracked_stop_stale_epoch" || mode == "untracked_stop_host_loss" {
			if err == nil {
				t.Fatal("lost runtime authority was not reported")
			}
			task, e := live.Get(columns.ID)
			if e != nil || !strings.Contains(string(task["turns"]), `"interruption":"you"`) {
				t.Fatalf("lost runtime authority erased Stop: %s %v", task["turns"], e)
			}
			pending, e := loadDeferredStableCancel(ctx, conn, *link)
			if e != nil || pending == nil || pending.command != cancelID || pending.submit != "" {
				t.Fatalf("lost runtime authority erased untracked fence: %+v %v", pending, e)
			}
			if replacement != nil {
				check, e := replacement.OpenStream(ctx)
				if e != nil {
					t.Fatal(e)
				}
				actual, e := check.Command(ctx, cancelID)
				_ = check.Close()
				if e != nil || actual != nil {
					t.Fatalf("stale owner issued cancellation: %+v %v", actual, e)
				}
			}
			return
		}
		if mode == "untracked_stop_write_failure" || mode == "untracked_stop_collision" || mode == "untracked_stop_ambiguous" {
			if err == nil {
				t.Fatal("invalid untracked Stop was not reported")
			}
			actual, e := probe.Command(ctx, cancelID)
			if e != nil {
				t.Fatal(e)
			}
			if mode == "untracked_stop_write_failure" {
				if !strings.Contains(err.Error(), "injected untracked Stop failure") || actual == nil || !strings.Contains(string(actual.Disposition), `"state":"providerAccepted"`) {
					t.Fatalf("failed write did not make best-effort cancellation: %+v %v", actual, err)
				}
			} else if actual != nil {
				t.Fatalf("ambiguous or colliding cancellation reached host: %+v", actual)
			}
			return
		}
		if mode == "untracked_stop_lost" {
			if err == nil || !strings.Contains(err.Error(), "injected lost receipt") {
				t.Fatalf("untracked cancellation loss not reported: %v", err)
			}
		} else if race {
			if err != nil || !strings.Contains(string(receipt.Disposition), `"state":"rejected"`) {
				t.Fatalf("untracked cancel race: %+v %v", receipt, err)
			}
		} else if err != nil || !strings.Contains(string(receipt.Disposition), `"state":"providerAccepted"`) {
			t.Fatalf("untracked turn was not cancelled: %+v %v", receipt, err)
		}
		const unknownCommand = "40000000-0000-4000-8000-000000000013"
		if mode == "untracked_stop_host_held" {
			ref := &runtimeipc.SessionRef{SessionID: runtimeSession, Generation: 1}
			unknown, err := owner.Execute(ctx, unknownCommand, ref, json.RawMessage(`{"op":"submit","deliveryId":"40000000-0000-4000-8000-000000000014","turnId":"40000000-0000-4000-8000-000000000015","input":"unknown"}`))
			if err != nil || !strings.Contains(string(unknown.Disposition), `"state":"dispatchPending"`) {
				t.Fatalf("untracked host queue not held: %s %v", unknown.Disposition, err)
			}
		}
		if mode == "untracked_stop_race_restart" || mode == "untracked_stop_lost" {
			if err = second.Close(); err != nil {
				t.Fatal(err)
			}
			second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatal(err)
			}
		}
		followup := StableSubmission{MessageID: "40000000-0000-4000-8000-000000000003", ProductTurnID: "40000000-0000-4000-8000-000000000004", DeliveryID: "40000000-0000-4000-8000-000000000005", RuntimeTurnID: "40000000-0000-4000-8000-000000000006", PermitCommandID: "40000000-0000-4000-8000-000000000007", SubmitCommandID: "40000000-0000-4000-8000-000000000008", Input: "next"}
		held, err := second.SubmitPromptAndNotify(ctx, SubmittedPrompt{Message: followup.Input, MessageID: followup.MessageID, TurnID: followup.ProductTurnID}, followup, "ask", 2, 2000, func() {})
		if err != nil || !strings.Contains(string(held.Disposition), `"state":"locallyHeld"`) {
			t.Fatalf("follow-up bypassed untracked terminal event: %s %v", held.Disposition, err)
		}
		if !race {
			inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCancelled","turnId":"` + hostTurn + `"}}`)
		}
		if mode == "untracked_stop_host_held" {
			for {
				if _, err = second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "40000000-0000-4000-8000-000000000010", nil }); err != nil {
					t.Fatal(err)
				}
				pending, err := loadDeferredStableCancel(ctx, conn, *link)
				if err != nil {
					t.Fatal(err)
				}
				if pending == nil {
					break
				}
				if ctx.Err() != nil {
					t.Fatal("untracked Stop did not settle")
				}
			}
			unknown, err := probe.Command(ctx, unknownCommand)
			if err != nil || unknown == nil || !strings.Contains(string(unknown.Disposition), `"state":"dispatchPending"`) {
				t.Fatalf("unknown queued command was released: %+v %v", unknown, err)
			}
			if result, err := probe.Command(ctx, followup.SubmitCommandID); err != nil || result != nil {
				t.Fatalf("follow-up bypassed unknown host queue: %+v %v", result, err)
			}
			return
		}
		if mode == "untracked_stop_ack_failure" {
			second.attachment.host = failStableAck{StableRuntimeReader: second.attachment.host}
			page, err := second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "40000000-0000-4000-8000-000000000010", nil })
			if err != nil || page.AckErr == nil || !page.Committed {
				t.Fatalf("lost terminal acknowledgement not reported: %+v %v", page, err)
			}
			if result, err := probe.Command(ctx, followup.SubmitCommandID); err != nil || result != nil {
				t.Fatalf("follow-up ran before terminal acknowledgement: %+v %v", result, err)
			}
			if err = second.Close(); err != nil {
				t.Fatal(err)
			}
			second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatal(err)
			}
		}
		for {
			if _, err := second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "40000000-0000-4000-8000-000000000009", nil }); err != nil {
				t.Fatal(err)
			}
			result, err := probe.Command(ctx, followup.SubmitCommandID)
			if err != nil {
				t.Fatal(err)
			}
			if result != nil && strings.Contains(string(result.Disposition), `"state":"providerAccepted"`) {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("follow-up did not resume after untracked terminal replay")
			}
		}
		var terminalTurn, terminalKind, savedSubmission string
		var terminalSequence uint64
		if err = conn.QueryRowContext(ctx, `SELECT turn_id,kind,sequence FROM go_stable_deferred_cancel_terminals WHERE cancel_command_id=?`, cancelID).Scan(&terminalTurn, &terminalKind, &terminalSequence); err != nil || terminalTurn != hostTurn || terminalSequence == 0 || (terminalKind != "turnCompleted" && terminalKind != "turnCancelled") {
			t.Fatalf("untracked terminal evidence missing: %s %s %d %v", terminalTurn, terminalKind, terminalSequence, err)
		}
		if err = conn.QueryRowContext(ctx, `SELECT submit_receipt_json FROM go_stable_deferred_cancel_history WHERE cancel_command_id=?`, cancelID).Scan(&savedSubmission); err != nil || savedSubmission != "null" {
			t.Fatalf("untracked submission receipt was fabricated: %s %v", savedSubmission, err)
		}
		return
	}
	if strings.HasPrefix(mode, "open_stop_") {
		const cancelID = "30000000-0000-4000-8000-000000000001"
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnStarted","turnId":"` + hostTurn + `","deliveryId":"10000000-0000-4000-8000-000000000027"}}`)
		probe, err := owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer probe.Close()
		for {
			inventory, err := probe.Reconcile(ctx, owner.Grant().Epoch)
			if err != nil {
				t.Fatal(err)
			}
			if strings.Contains(string(inventory), hostTurn) {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("provider turn did not open")
			}
			time.Sleep(10 * time.Millisecond)
		}
		if mode == "open_stop_already_completed" {
			inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCompleted","turnId":"` + hostTurn + `","result":{"turn":{"status":"completed"}}}}`)
			for {
				receipt, err := probe.Command(ctx, "10000000-0000-4000-8000-000000000026")
				if err != nil {
					t.Fatal(err)
				}
				if receipt != nil && strings.Contains(string(receipt.Disposition), `"state":"terminal"`) {
					break
				}
				if ctx.Err() != nil {
					t.Fatal("provider turn did not finish")
				}
				time.Sleep(10 * time.Millisecond)
			}
			if err = second.Close(); err != nil {
				t.Fatal(err)
			}
			second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatal(err)
			}
		} else if strings.HasPrefix(mode, "open_stop_race") {
			second.owner = &beforeCancelCommander{owner: second.owner, before: func() {
				inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCompleted","turnId":"` + hostTurn + `","result":{"turn":{"status":"completed"}}}}`)
				for {
					receipt, err := probe.Command(ctx, "10000000-0000-4000-8000-000000000026")
					if err != nil {
						t.Fatal(err)
					}
					if receipt != nil && strings.Contains(string(receipt.Disposition), `"state":"terminal"`) {
						break
					}
					if ctx.Err() != nil {
						t.Fatal("provider turn did not finish")
					}
					time.Sleep(10 * time.Millisecond)
				}
			}}
		} else if mode == "open_stop_lost" {
			second.owner = &lostApprovalReceipt{owner: second.owner}
		} else if mode == "open_stop_collision" {
			if err := insertStableConfigIntent(ctx, conn, *link, cancelID, 987654, json.RawMessage(`{"op":"reconfigure","revision":987654,"target":{}}`)); err != nil {
				t.Fatal(err)
			}
		} else if mode == "open_stop_write_failure" {
			if _, err = conn.ExecContext(ctx, stableDeferredCancelSchema); err != nil {
				t.Fatal(err)
			}
			if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_open_stop BEFORE INSERT ON go_stable_deferred_cancels BEGIN SELECT RAISE(ABORT,'injected stop failure'); END`); err != nil {
				t.Fatal(err)
			}
		}
		if mode == "open_stop_race_receipt_failure" {
			if _, err = conn.ExecContext(ctx, stableDeferredCancelSchema); err != nil {
				t.Fatal(err)
			}
			if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_rejected_receipt BEFORE UPDATE ON go_stable_deferred_cancels WHEN NEW.phase='attempting' AND NEW.cancel_receipt_json IS NOT NULL BEGIN SELECT RAISE(ABORT,'injected rejected receipt failure'); END`); err != nil {
				t.Fatal(err)
			}
		}
		receipt, err := second.StopCurrent(ctx, cancelID, 2, StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "30000000-0000-4000-8000-000000000002", nil })
		if mode == "open_stop_collision" {
			if err == nil || !strings.Contains(err.Error(), "identity was already used") {
				t.Fatalf("command collision was not reported: %v", err)
			}
			actual, e := probe.Command(ctx, cancelID)
			if e != nil || actual != nil {
				t.Fatalf("colliding cancellation reached the host: %+v %v", actual, e)
			}
			return
		}
		if mode == "open_stop_write_failure" {
			if err == nil || !strings.Contains(err.Error(), "injected stop failure") {
				t.Fatalf("failed Stop was not reported: %v", err)
			}
			actual, e := probe.Command(ctx, cancelID)
			if e != nil || actual == nil || !strings.Contains(string(actual.Disposition), `"state":"providerAccepted"`) {
				t.Fatalf("failed task write prevented provider cancellation: %+v %v", actual, e)
			}
			return
		}
		if mode == "open_stop_lost" {
			if err == nil || !strings.Contains(err.Error(), "injected lost receipt") {
				t.Fatalf("lost cancellation response was not reported: %v", err)
			}
		} else if mode == "open_stop_already_completed" {
			if err != nil || len(receipt.Disposition) != 0 {
				t.Fatalf("already completed turn contacted cancellation: %+v %v", receipt, err)
			}
		} else if mode == "open_stop_race_receipt_failure" {
			if err == nil || !strings.Contains(err.Error(), "injected rejected receipt failure") {
				t.Fatalf("rejected receipt write failure was not reported: %v", err)
			}
			if _, err = conn.ExecContext(ctx, `DROP TRIGGER fail_rejected_receipt`); err != nil {
				t.Fatal(err)
			}
		} else if strings.HasPrefix(mode, "open_stop_race") {
			if err != nil || !strings.Contains(string(receipt.Disposition), `"state":"rejected"`) {
				t.Fatalf("expected cancellation to race with completed turn: %+v %v", receipt, err)
			}
		} else if err != nil || !strings.Contains(string(receipt.Disposition), `"state":"providerAccepted"`) {
			t.Fatalf("open turn was not cancelled: %+v %v", receipt, err)
		}
		if strings.HasPrefix(mode, "open_stop_race") && mode != "open_stop_race_receipt_failure" {
			pending, err := loadDeferredStableCancel(ctx, conn, *link)
			if err != nil || pending == nil || !pending.receipt.Valid || !strings.Contains(pending.receipt.String, `"state":"rejected"`) {
				t.Fatalf("rejected cancellation was not durably retained: %+v %v", pending, err)
			}
		}
		if mode == "open_stop_race_restart" || mode == "open_stop_race_receipt_failure" || mode == "open_stop_restart" || mode == "open_stop_lost" {
			if err = second.Close(); err != nil {
				t.Fatal(err)
			}
			second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatal(err)
			}
		}
		followup := StableSubmission{MessageID: "30000000-0000-4000-8000-000000000003", ProductTurnID: "30000000-0000-4000-8000-000000000004", DeliveryID: "30000000-0000-4000-8000-000000000005", RuntimeTurnID: "30000000-0000-4000-8000-000000000006", PermitCommandID: "30000000-0000-4000-8000-000000000007", SubmitCommandID: "30000000-0000-4000-8000-000000000008", Input: "next"}
		held, err := second.SubmitPromptAndNotify(ctx, SubmittedPrompt{Message: followup.Input, MessageID: followup.MessageID, TurnID: followup.ProductTurnID}, followup, "ask", 2, 2000, func() {})
		if err != nil || !strings.Contains(string(held.Disposition), `"state":"locallyHeld"`) {
			t.Fatalf("follow-up bypassed unreplayed terminal event: %s %v", held.Disposition, err)
		}
		if mode == "open_stop_lost" {
			if _, err = second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "30000000-0000-4000-8000-000000000010", nil }); err != nil {
				t.Fatal(err)
			}
			pending, err := loadDeferredStableCancel(ctx, conn, *link)
			if err != nil || pending == nil || pending.phase != "accepted" || !pending.receipt.Valid {
				t.Fatalf("lost direct cancellation receipt was not recovered: %+v %v", pending, err)
			}
			if delivered, err := probe.Command(ctx, followup.SubmitCommandID); err != nil || delivered != nil {
				t.Fatalf("follow-up ran before cancellation settled: %+v %v", delivered, err)
			}
		}
		if !strings.HasPrefix(mode, "open_stop_race") && mode != "open_stop_already_completed" {
			inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCancelled","turnId":"` + hostTurn + `"}}`)
		}
		for {
			if _, err := second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "30000000-0000-4000-8000-000000000009", nil }); err != nil {
				t.Fatal(err)
			}
			result, err := probe.Command(ctx, followup.SubmitCommandID)
			if err != nil {
				t.Fatal(err)
			}
			if result != nil && strings.Contains(string(result.Disposition), `"state":"providerAccepted"`) {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("follow-up did not resume after terminal replay")
			}
		}
		task, err := live.Get(columns.ID)
		var turns []map[string]json.RawMessage
		if err != nil || json.Unmarshal(task["turns"], &turns) != nil || len(turns) < 2 || jsonString(turns[len(turns)-1]["id"]) != followup.ProductTurnID || jsonString(turns[len(turns)-1]["status"]) != "running" {
			t.Fatalf("old terminal event changed successor: %s %v", task["turns"], err)
		}
		var savedReceipt sql.NullString
		if err = conn.QueryRowContext(ctx, `SELECT cancel_receipt_json FROM go_stable_deferred_cancel_history WHERE cancel_command_id=?`, cancelID).Scan(&savedReceipt); err != nil {
			t.Fatal(err)
		}
		if strings.HasPrefix(mode, "open_stop_race") && (!savedReceipt.Valid || !strings.Contains(savedReceipt.String, `"state":"rejected"`)) {
			t.Fatalf("rejected cancellation receipt was not retained: %+v", savedReceipt)
		}
		if mode == "open_stop_already_completed" && savedReceipt.Valid {
			t.Fatalf("unneeded cancellation was sent: %s", savedReceipt.String)
		}
		return
	}
	if strings.HasPrefix(mode, "prestart_stop") {
		const cancelID = "20000000-0000-4000-8000-000000000090"
		if mode == "prestart_stop_host_loss" {
			if err := cmd.Process.Kill(); err != nil {
				t.Fatal(err)
			}
		}
		if mode == "prestart_stop_write_failure" {
			if _, err := conn.ExecContext(ctx, stableDeferredCancelSchema); err != nil {
				t.Fatal(err)
			}
			if _, err := conn.ExecContext(ctx, `CREATE TRIGGER fail_deferred_stop BEFORE INSERT ON go_stable_deferred_cancels BEGIN SELECT RAISE(ABORT,'injected stop failure'); END`); err != nil {
				t.Fatal(err)
			}
		}
		_, err = second.StopCurrent(ctx, cancelID, 2, StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "20000000-0000-4000-8000-000000000091", nil })
		if mode == "prestart_stop_host_loss" {
			if err == nil {
				t.Fatal("lost host was not reported")
			}
			task, e := live.Get(columns.ID)
			if e != nil || !strings.Contains(string(task["turns"]), `"interruption":"you"`) {
				t.Fatalf("lost host erased user Stop: %s %v", task["turns"], e)
			}
			pending, e := loadDeferredStableCancel(ctx, conn, *link)
			if e != nil || pending == nil || pending.command != cancelID {
				t.Fatalf("lost host erased deferred cancellation: %+v %v", pending, e)
			}
			return
		}
		if mode == "prestart_stop_write_failure" {
			if err == nil || !strings.Contains(err.Error(), "injected stop failure") {
				t.Fatalf("failed Stop was not reported: %v", err)
			}
			task, err := live.Get(columns.ID)
			if err != nil || strings.Contains(string(task["turns"]), `"interruption":"you"`) {
				t.Fatalf("failed Stop changed transcript: %s %v", task["turns"], err)
			}
			return
		}
		if err != nil {
			t.Fatal(err)
		}
		if mode == "prestart_stop_restart" {
			if err = second.Close(); err != nil {
				t.Fatal(err)
			}
			second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatal(err)
			}
		}
		followup := StableSubmission{MessageID: "20000000-0000-4000-8000-000000000093", ProductTurnID: "20000000-0000-4000-8000-000000000094", DeliveryID: "20000000-0000-4000-8000-000000000095", RuntimeTurnID: "20000000-0000-4000-8000-000000000096", PermitCommandID: "20000000-0000-4000-8000-000000000097", SubmitCommandID: "20000000-0000-4000-8000-000000000098", Input: "follow-up"}
		held, err := second.SubmitPromptAndNotify(ctx, SubmittedPrompt{Message: followup.Input, MessageID: followup.MessageID, TurnID: followup.ProductTurnID}, followup, "ask", 2, 2000, func() {})
		if err != nil || !strings.Contains(string(held.Disposition), `"state":"locallyHeld"`) {
			t.Fatalf("follow-up bypassed pending Stop: %s %v", held.Disposition, err)
		}
		if mode == "prestart_stop_ambiguous" {
			if _, err := conn.ExecContext(ctx, `UPDATE go_stable_deferred_cancels SET phase='attempting' WHERE cancel_command_id=?`, cancelID); err != nil {
				t.Fatal(err)
			}
			if err = second.Close(); err != nil {
				t.Fatal(err)
			}
			second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatal(err)
			}
			if _, err = second.Poll(ctx, 0, 2, 2000, func() (string, error) { return "20000000-0000-4000-8000-000000000092", nil }); err == nil || !strings.Contains(err.Error(), "outcome requires reconciliation") {
				t.Fatalf("ambiguous cancellation was retried: %v", err)
			}
			check, err := owner.OpenStream(ctx)
			if err != nil {
				t.Fatal(err)
			}
			defer check.Close()
			for _, id := range []string{cancelID, followup.SubmitCommandID} {
				receipt, e := check.Command(ctx, id)
				if e != nil || receipt != nil {
					t.Fatalf("ambiguous cancellation dispatched command %s: %+v %v", id, receipt, e)
				}
			}
			return
		}
		if mode == "prestart_stop" {
			link, err := LoadStableLink(ctx, conn, columns.ID)
			if err != nil || link == nil {
				t.Fatalf("pending Stop lost runtime link: %+v %v", link, err)
			}
			if err := ensureSwitchCanStopIntents(ctx, conn, columns.ID, link, nil); err == nil {
				t.Fatal("provider switch bypassed deferred Stop")
			}
			collision := followup
			collision.SubmitCommandID = cancelID
			collision.MessageID = "20000000-0000-4000-8000-000000000100"
			collision.PermitCommandID = "20000000-0000-4000-8000-000000000101"
			if err := insertStableSubmissionIntent(ctx, conn, *link, collision); err == nil {
				t.Fatal("submission reused a pending cancellation identity")
			}
			if err := insertStableConfigIntent(ctx, conn, *link, cancelID, 1, json.RawMessage(`{"op":"reconfigure","revision":1,"target":{}}`)); err == nil {
				t.Fatal("configuration reused a pending cancellation identity")
			}
			if err := insertSwitchStop(ctx, conn, *link, cancelID); err == nil {
				t.Fatal("provider switch reused a pending cancellation identity")
			}
		}
		if mode == "prestart_stop_lost" {
			second.owner = &lostApprovalReceipt{owner: second.owner}
		}
		if mode == "prestart_stop_receipt_failure" {
			if _, err := conn.ExecContext(ctx, `CREATE TRIGGER fail_deferred_receipt BEFORE UPDATE ON go_stable_deferred_cancels WHEN NEW.phase='accepted' BEGIN SELECT RAISE(ABORT,'injected cancel receipt failure'); END`); err != nil {
				t.Fatal(err)
			}
		}
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnStarted","turnId":"` + hostTurn + `","deliveryId":"10000000-0000-4000-8000-000000000027"}}`)
		check, err := owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer check.Close()
		failedOnce := false
		for {
			if _, err = second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "20000000-0000-4000-8000-000000000092", nil }); err != nil {
				if failedOnce || (mode != "prestart_stop_lost" && mode != "prestart_stop_receipt_failure") {
					t.Fatal(err)
				}
				failedOnce = true
				if mode == "prestart_stop_receipt_failure" {
					if _, err := conn.ExecContext(ctx, `DROP TRIGGER fail_deferred_receipt`); err != nil {
						t.Fatal(err)
					}
				}
				if err = second.Close(); err != nil {
					t.Fatal(err)
				}
				second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
				if err != nil {
					t.Fatal(err)
				}
				continue
			}
			receipt, err := check.Command(ctx, cancelID)
			if err != nil {
				t.Fatal(err)
			}
			if receipt != nil && strings.Contains(string(receipt.Disposition), `"state":"providerAccepted"`) {
				if (mode == "prestart_stop_lost" || mode == "prestart_stop_receipt_failure") && !failedOnce {
					t.Fatal("injected cancellation failure was not observed")
				}
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("late turn was not cancelled under original Stop identity: %+v", receipt)
			}
		}
		followupReceipt, err := check.Command(ctx, followup.SubmitCommandID)
		if err != nil || followupReceipt != nil {
			t.Fatalf("follow-up reached provider before cancellation settled: %+v %v", followupReceipt, err)
		}
		if mode == "prestart_stop_retire_failure" {
			if _, err := conn.ExecContext(ctx, `CREATE TRIGGER fail_deferred_retirement BEFORE DELETE ON go_stable_deferred_cancels BEGIN SELECT RAISE(ABORT,'injected retirement failure'); END`); err != nil {
				t.Fatal(err)
			}
		}
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCancelled","turnId":"` + hostTurn + `"}}`)
		retirementFailed := false
		for {
			if _, err = second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "20000000-0000-4000-8000-000000000099", nil }); err != nil {
				if mode != "prestart_stop_retire_failure" || retirementFailed || !strings.Contains(err.Error(), "injected retirement failure") {
					t.Fatal(err)
				}
				retirementFailed = true
				var active, historical int
				if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_deferred_cancels WHERE cancel_command_id=?`, cancelID).Scan(&active); err != nil {
					t.Fatal(err)
				}
				if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE type='table' AND name='go_stable_deferred_cancel_history'`).Scan(&historical); err != nil || active != 1 || historical != 0 {
					t.Fatalf("failed retirement changed evidence: active=%d history table=%d err=%v", active, historical, err)
				}
				if _, err = conn.ExecContext(ctx, `DROP TRIGGER fail_deferred_retirement`); err != nil {
					t.Fatal(err)
				}
				if err = second.Close(); err != nil {
					t.Fatal(err)
				}
				second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
				if err != nil {
					t.Fatal(err)
				}
				continue
			}
			followupReceipt, err = check.Command(ctx, followup.SubmitCommandID)
			if err != nil {
				t.Fatal(err)
			}
			if followupReceipt != nil && strings.Contains(string(followupReceipt.Disposition), `"state":"providerAccepted"`) {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("follow-up did not resume after cancellation: %+v", followupReceipt)
			}
		}
		if mode == "prestart_stop_retire_failure" && !retirementFailed {
			t.Fatal("injected retirement failure was not observed")
		}
		var cancelReceipt string
		if err = conn.QueryRowContext(ctx, `SELECT cancel_receipt_json FROM go_stable_deferred_cancel_history WHERE cancel_command_id=?`, cancelID).Scan(&cancelReceipt); err != nil || !strings.Contains(cancelReceipt, `"state":"providerAccepted"`) {
			t.Fatalf("original cancellation receipt was not retained: %s %v", cancelReceipt, err)
		}
		if collision, err := deferredCancelCommandExists(ctx, conn, cancelID, cancelID); err != nil || !collision {
			t.Fatalf("settled cancellation identity was lost: %v %v", collision, err)
		}
		return
	}
	inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnStarted","turnId":"` + hostTurn + `","deliveryId":"10000000-0000-4000-8000-000000000027"}}`)
	checkStream, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	for {
		inventory, err := checkStream.Reconcile(ctx, owner.Grant().Epoch)
		if err != nil {
			t.Fatal(err)
		}
		if strings.Contains(string(inventory), hostTurn) {
			break
		}
		if ctx.Err() != nil {
			t.Fatal("runtime did not record started turn")
		}
		time.Sleep(10 * time.Millisecond)
	}
	_ = checkStream.Close()
	if err = second.Close(); err != nil {
		t.Fatal(err)
	}
	second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	notified := false
	cancelled, err := second.StopCurrentAndNotify(ctx, "10000000-0000-4000-8000-000000000028", 2, StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "10000000-0000-4000-8000-000000000050", nil }, func(stopErr error) {
		current, err := live.Get(columns.ID)
		if stopErr != nil || err != nil || !strings.Contains(string(current["turns"]), `"interruption":"you"`) {
			t.Fatalf("notified before stop persistence: %s %v %v", current["turns"], stopErr, err)
		}
		notified = true
	})
	if !notified {
		t.Fatal("stop was not published")
	}
	if err != nil || !strings.Contains(string(cancelled.Disposition), `"state":"providerAccepted"`) {
		t.Fatalf("cancel: %s %v", cancelled.Disposition, err)
	}
	stoppedTask, err := live.Get(columns.ID)
	if err != nil || !strings.Contains(string(stoppedTask["turns"]), `"interruption":"you"`) {
		t.Fatalf("user stop was not persisted: %s %v", stoppedTask["turns"], err)
	}
	heldSubmission := StableSubmission{MessageID: "10000000-0000-4000-8000-000000000034", ProductTurnID: "10000000-0000-4000-8000-000000000015", DeliveryID: "10000000-0000-4000-8000-000000000029", RuntimeTurnID: "10000000-0000-4000-8000-000000000030", PermitCommandID: "10000000-0000-4000-8000-000000000036", SubmitCommandID: heldCommand, Input: "held"}
	var held runtimeipc.CommandReceipt
	if mode == "legacy_stopped" || mode == "legacy_untracked" || mode == "legacy_receipt_failure" {
		heldSubmission.MessageID = "20000000-0000-4000-8000-000000000051"
		heldSubmission.ProductTurnID = "20000000-0000-4000-8000-000000000052"
		if err := live.RecordPromptSubmitted(ctx, columns.ID, SubmittedPrompt{Message: "held", MessageID: heldSubmission.MessageID, TurnID: heldSubmission.ProductTurnID}, 2, 2000); err != nil {
			t.Fatal(err)
		}
		if err = insertStableSubmissionIntent(ctx, conn, *link, heldSubmission); err != nil {
			t.Fatal(err)
		}
		ref := &runtimeipc.SessionRef{SessionID: runtimeSession, Generation: 1}
		held, err = owner.Execute(ctx, heldCommand, ref, json.RawMessage(`{"op":"submit","deliveryId":"`+heldSubmission.DeliveryID+`","turnId":"`+heldSubmission.RuntimeTurnID+`","input":"held"}`))
		if err == nil {
			err = recordStableSubmissionReceipt(ctx, conn, columns.ID, heldCommand, held)
		}
		second.attachment.mu.Lock()
		second.attachment.gate.active = heldSubmission.RuntimeTurnID
		second.attachment.mu.Unlock()
	} else if mode == "saved" {
		held, err = second.SubmitSavedPrompt(ctx, heldSubmission)
	} else {
		heldSubmission.MessageID = "20000000-0000-4000-8000-000000000051"
		heldSubmission.ProductTurnID = "20000000-0000-4000-8000-000000000052"
		prompt := SubmittedPrompt{Message: "held", MessageID: heldSubmission.MessageID, TurnID: heldSubmission.ProductTurnID}
		held, err = second.SubmitPromptAndNotify(ctx, prompt, heldSubmission, "ask", 2, 2000, func() {})
	}
	wantHold := `"state":"locallyHeld"`
	if mode == "legacy_stopped" || mode == "legacy_untracked" || mode == "legacy_receipt_failure" {
		wantHold = `"state":"dispatchPending"`
	}
	if err != nil || !strings.Contains(string(held.Disposition), wantHold) {
		t.Fatalf("held submit: %s %v", held.Disposition, err)
	}
	if mode == "old_request" {
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"requestOpened","requestId":"old-read","class":"approval","subject":{"toolCall":{"toolCallId":"old-tool","title":"Read task","kind":"execute","rawInput":{"command":"goddard-agent read task"}},"options":[{"optionId":"once","name":"Allow","kind":"allow_once"}]},"deadlineMs":null}}`)
		ref := runtimeipc.SessionRef{SessionID: runtimeSession, Generation: 1}
		check, err := owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer check.Close()
		var openingSequence uint64
		for {
			pending, err := check.PendingRequest(ctx, owner.Grant().Epoch, ref, "old-read")
			if err != nil {
				t.Fatal(err)
			}
			if pending != nil {
				if !strings.Contains(string(pending.Opened), `"turnId":"`+hostTurn+`"`) {
					t.Fatalf("host did not attribute request to old turn: %s", pending.Opened)
				}
				var opening struct {
					Sequence uint64 `json:"sequence"`
				}
				if err := json.Unmarshal(pending.Opened, &opening); err != nil || opening.Sequence == 0 {
					t.Fatalf("invalid opening sequence: %s %v", pending.Opened, err)
				}
				openingSequence = opening.Sequence
				break
			}
			if ctx.Err() != nil {
				t.Fatal("host did not record old request")
			}
			time.Sleep(10 * time.Millisecond)
		}
		var emitted []StableDriverEvent
		page, err := second.PollAndNotify(ctx, 100, 2, 2000, func() (string, error) { return "20000000-0000-4000-8000-000000000080", nil }, func(events []StableDriverEvent) { emitted = append(emitted, events...) }, nil)
		if err != nil || page.AckErr != nil || page.Sequence < openingSequence {
			t.Fatalf("old request was not checkpointed: %+v %v", page, err)
		}
		for _, event := range emitted {
			if event.Kind == "permission" || event.Kind == "userInputRequested" {
				t.Fatalf("old request reached successor: %+v", event)
			}
		}
		if err = second.ResolvePendingRequest(ctx, "old-read", "20000000-0000-4000-8000-000000000081", "respond", "once", nil); err == nil || !strings.Contains(err.Error(), "cancelled predecessor") {
			t.Fatalf("old request was answerable: %v", err)
		}
		if err = second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatal(err)
		}
		if len(second.attachment.restoredOpenings) != 1 {
			t.Fatalf("old request did not require restoration: %d", len(second.attachment.restoredOpenings))
		}
		restored, err := second.TakeRestoredRequests(ctx, 2, 2000, func() (string, error) { return "20000000-0000-4000-8000-000000000082", nil })
		if err != nil || len(restored) != 0 {
			t.Fatalf("old request restored for successor: %+v %v", restored, err)
		}
		if err = second.ResolvePendingRequest(ctx, "old-read", "20000000-0000-4000-8000-000000000083", "respond", "once", nil); err == nil || !strings.Contains(err.Error(), "cancelled predecessor") {
			t.Fatalf("old request became answerable after restart: %v", err)
		}
		pending, err := check.PendingRequest(ctx, owner.Grant().Epoch, ref, "old-read")
		if err != nil || pending == nil || !strings.Contains(string(pending.Answer), `"state":"pending"`) {
			t.Fatalf("old request was automatically answered: %+v %v", pending, err)
		}
		return
	}
	if mode == "stale_epoch" {
		replacement := &runtimeipc.ControllerRegistry{}
		newOwner, err := replacement.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatal(err)
		}
		if _, err := second.Poll(ctx, 0, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000031", nil }); err == nil {
			t.Fatal("stale controller kept polling")
		}
		check, err := newOwner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		receipt, err := check.Command(ctx, heldCommand)
		_ = check.Close()
		if err != nil || receipt != nil {
			t.Fatalf("stale controller dispatched held intent: %+v %v", receipt, err)
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, columns.ID, heldCommand)
		if err != nil || intent == nil || intent.Phase != "prepared" || intent.Receipt != nil {
			t.Fatalf("stale owner lost held intent: %+v %v", intent, err)
		}
		return
	}
	if mode == "provider_terminated" {
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"terminated","reason":{"kind":"requested"}}}`)
		for {
			page, err := second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000031", nil })
			if err != nil || page.AckErr != nil {
				t.Fatalf("provider termination: %+v %v", page, err)
			}
			if page.Terminated {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("provider termination not observed")
			}
		}
		check, err := owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		receipt, err := check.Command(ctx, heldCommand)
		_ = check.Close()
		if err != nil || receipt != nil {
			t.Fatalf("terminated provider received held intent: %+v %v", receipt, err)
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, columns.ID, heldCommand)
		if err != nil || intent == nil || intent.Phase != "prepared" || intent.Receipt != nil {
			t.Fatalf("termination lost held intent: %+v %v", intent, err)
		}
		return
	}
	if mode == "receipt_write_failure" {
		if _, err := conn.ExecContext(ctx, `CREATE TRIGGER fail_held_receipt BEFORE UPDATE ON go_stable_submission_intents WHEN NEW.state='recorded' AND NEW.submit_command_id='`+heldCommand+`' BEGIN SELECT RAISE(ABORT,'injected receipt failure'); END`); err != nil {
			t.Fatal(err)
		}
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCancelled","turnId":"` + hostTurn + `"}}`)
		for {
			_, err := second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000031", nil })
			if err != nil {
				if !strings.Contains(err.Error(), "injected receipt failure") {
					t.Fatal(err)
				}
				break
			}
			if ctx.Err() != nil {
				t.Fatal("held receipt failure did not occur")
			}
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, columns.ID, heldCommand)
		if err != nil || intent == nil || intent.Phase != "attempting" || intent.Receipt != nil {
			t.Fatalf("lost held receipt: %+v %v", intent, err)
		}
		probe, err := owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		receipt, err := probe.Command(ctx, heldCommand)
		_ = probe.Close()
		if err != nil || receipt == nil || !strings.Contains(string(receipt.Disposition), `"state":"providerAccepted"`) {
			t.Fatalf("host did not retain original receipt: %+v %v", receipt, err)
		}
		if _, err := conn.ExecContext(ctx, `DROP TRIGGER fail_held_receipt`); err != nil {
			t.Fatal(err)
		}
		if err := second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("reattach after lost held receipt: %v", err)
		}
		intent, err = LoadStableSubmissionIntent(ctx, conn, columns.ID, heldCommand)
		if err != nil || intent == nil || intent.Receipt == nil || intent.Receipt.CommandID != heldCommand || !strings.Contains(string(intent.Receipt.Disposition), `"state":"providerAccepted"`) {
			t.Fatalf("original held receipt not recovered: %+v %v", intent, err)
		}
		return
	}
	if mode == "legacy_stopped" || mode == "legacy_untracked" || mode == "legacy_receipt_failure" {
		const unknownCommand = "20000000-0000-4000-8000-000000000070"
		if mode == "legacy_untracked" {
			ref := &runtimeipc.SessionRef{SessionID: runtimeSession, Generation: 1}
			unknown, err := owner.Execute(ctx, unknownCommand, ref, json.RawMessage(`{"op":"submit","deliveryId":"20000000-0000-4000-8000-000000000071","turnId":"20000000-0000-4000-8000-000000000072","input":"unknown"}`))
			if err != nil || !strings.Contains(string(unknown.Disposition), `"state":"dispatchPending"`) {
				t.Fatalf("untracked host delivery: %s %v", unknown.Disposition, err)
			}
		}
		if err := second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("reattach legacy pending delivery: %v", err)
		}
		_, err = second.StopCurrent(ctx, "20000000-0000-4000-8000-000000000028", 2, StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "20000000-0000-4000-8000-000000000050", nil })
		if err == nil || !strings.Contains(err.Error(), "host-held submission requires reconciliation") {
			t.Fatalf("legacy Stop did not report reconciliation: %v", err)
		}
		_, err = second.StopCurrent(ctx, "20000000-0000-4000-8000-000000000029", 2, StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "20000000-0000-4000-8000-000000000051", nil })
		if err == nil || !strings.Contains(err.Error(), "host-held submission requires reconciliation") {
			t.Fatalf("repeated legacy Stop concealed reconciliation: %v", err)
		}
		if err := second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("reattach legacy host hold: %v", err)
		}
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCancelled","turnId":"` + hostTurn + `"}}`)
		for {
			page, err := second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000031", nil })
			if err != nil || page.AckErr != nil {
				t.Fatalf("legacy held replay: %+v %v", page, err)
			}
			second.attachment.mu.Lock()
			settled := len(second.attachment.gate.inherited) == 0 && len(second.attachment.gate.cancelling) == 0
			second.attachment.mu.Unlock()
			if settled {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("legacy hold was not fenced")
			}
		}
		check, err := owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		receipt, err := check.Command(ctx, heldCommand)
		_ = check.Close()
		if err != nil || receipt == nil || !strings.Contains(string(receipt.Disposition), `"state":"dispatchPending"`) {
			t.Fatalf("legacy stopped delivery was released: %+v %v", receipt, err)
		}
		if mode == "legacy_receipt_failure" {
			if _, err := conn.ExecContext(ctx, `CREATE TRIGGER fail_legacy_receipt BEFORE UPDATE ON go_stable_submission_intents WHEN json_extract(NEW.receipt_json,'$.disposition.outcome.kind')='refused' BEGIN SELECT RAISE(ABORT,'injected receipt failure'); END`); err != nil {
				t.Fatal(err)
			}
		}
		_, err = second.StopProviderSessionForSwitch(ctx, "20000000-0000-4000-8000-000000000060")
		if mode == "legacy_untracked" {
			if err == nil || !strings.Contains(err.Error(), "untracked or unstopped") {
				t.Fatalf("untracked host work did not block retirement: %v", err)
			}
			check, err := owner.OpenStream(ctx)
			if err != nil {
				t.Fatal(err)
			}
			unknown, err := check.Command(ctx, unknownCommand)
			_ = check.Close()
			if err != nil || unknown == nil || !strings.Contains(string(unknown.Disposition), `"state":"dispatchPending"`) {
				t.Fatalf("untracked work was altered: %+v %v", unknown, err)
			}
			return
		}
		if mode == "legacy_receipt_failure" {
			if err == nil || !strings.Contains(err.Error(), "injected receipt failure") {
				t.Fatalf("receipt write failure not reported: %v", err)
			}
			blocked, e := hasStoppedHostHolds(ctx, conn, columns.ID)
			if e != nil || !blocked {
				t.Fatalf("failed receipt cleared stopped fence: %v %v", blocked, e)
			}
			if _, e = conn.ExecContext(ctx, `DROP TRIGGER fail_legacy_receipt`); e != nil {
				t.Fatal(e)
			}
			if e = second.Close(); e != nil {
				t.Fatal(e)
			}
			second, e = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
			if e != nil || !second.SwitchRecoveryPending() {
				t.Fatalf("reattach confirmed stop: %v", e)
			}
			err = second.ReplayStoppedProviderSwitch(ctx, 2, 2000, func() (string, error) { return "20000000-0000-4000-8000-000000000061", nil }, func([]StableDriverEvent) {})
			if errors.Is(err, ErrSwitchReplayChanged) {
				err = nil
			}
		}
		if errors.Is(err, ErrSwitchReplayPending) {
			err = second.ReplayStoppedProviderSwitch(ctx, 2, 2000, func() (string, error) { return "20000000-0000-4000-8000-000000000061", nil }, func([]StableDriverEvent) {})
			if errors.Is(err, ErrSwitchReplayChanged) {
				err = nil
			}
		}
		if err != nil {
			t.Fatalf("explicit provider retirement: %v", err)
		}
		check, err = owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		receipt, err = check.Command(ctx, heldCommand)
		_ = check.Close()
		if err != nil || receipt == nil || !strings.Contains(string(receipt.Disposition), `"kind":"refused"`) {
			t.Fatalf("stopped delivery not refused by host: %+v %v", receipt, err)
		}
		retired, err := LoadStableLink(ctx, conn, columns.ID)
		if err != nil || retired != nil {
			t.Fatalf("runtime link not retired: %+v %v", retired, err)
		}
		blocked, err := hasStoppedHostHolds(ctx, conn, columns.ID)
		if err != nil || blocked {
			t.Fatalf("retired stopped-hold fence remains: %v %v", blocked, err)
		}
		return
	}
	if mode == "settled_before_restart" {
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnDelta","turnId":"` + hostTurn + `","delta":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old before reconnect"}}}}`)
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCancelled","turnId":"` + hostTurn + `"}}`)
		for {
			probe, err := owner.OpenStream(ctx)
			if err != nil {
				t.Fatal(err)
			}
			inventory, err := probe.Reconcile(ctx, owner.Grant().Epoch)
			_ = probe.Close()
			if err != nil {
				t.Fatal(err)
			}
			var data struct {
				Sessions []struct {
					Session   runtimeipc.SessionRef `json:"session"`
					OpenTurns []string              `json:"openTurns"`
				} `json:"sessions"`
			}
			if err := json.Unmarshal(inventory, &data); err != nil {
				t.Fatal(err)
			}
			settled := false
			for _, entry := range data.Sessions {
				if entry.Session.SessionID == runtimeSession {
					settled = true
					for _, turn := range entry.OpenTurns {
						if turn == hostTurn {
							settled = false
						}
					}
				}
			}
			if settled {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("host did not settle prior turn")
			}
			time.Sleep(10 * time.Millisecond)
		}
		if err := second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("reattach after settlement: %v", err)
		}
		for {
			page, err := second.Poll(ctx, 0, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000031", nil })
			if err != nil || page.AckErr != nil {
				t.Fatalf("replay after settlement: %+v %v", page, err)
			}
			probe, err := owner.OpenStream(ctx)
			if err != nil {
				t.Fatal(err)
			}
			receipt, err := probe.Command(ctx, heldCommand)
			_ = probe.Close()
			if err != nil {
				t.Fatal(err)
			}
			if receipt != nil && strings.Contains(string(receipt.Disposition), `"state":"providerAccepted"`) {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("locally held prompt did not dispatch")
			}
		}
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnStarted","turnId":"` + heldSubmission.RuntimeTurnID + `","deliveryId":"` + heldSubmission.DeliveryID + `"}}`)
		for {
			page, err := second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000031", nil })
			if err != nil || page.AckErr != nil {
				t.Fatalf("successor start: %+v %v", page, err)
			}
			second.attachment.mu.Lock()
			started := second.attachment.gate.active == heldSubmission.RuntimeTurnID
			second.attachment.mu.Unlock()
			if started && page.Committed {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("successor did not start")
			}
		}
		if err := second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("reattach dispatched successor: %v", err)
		}
		second.attachment.mu.Lock()
		beforeLate := second.attachment.row.AppliedSeq
		second.attachment.mu.Unlock()
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnStarted","turnId":"` + hostTurn + `","deliveryId":"10000000-0000-4000-8000-000000000027"}}`)
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnDelta","turnId":"` + hostTurn + `","delta":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old after reconnect"}}}}`)
		for {
			page, err := second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000031", nil })
			if err != nil || page.AckErr != nil {
				t.Fatalf("late old output: %+v %v", page, err)
			}
			second.attachment.mu.Lock()
			applied := second.attachment.row.AppliedSeq
			second.attachment.mu.Unlock()
			if applied >= beforeLate+2 {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("late old event did not arrive")
			}
		}
		snapshot, err := live.Get(columns.ID)
		second.attachment.mu.Lock()
		activeRuntime := second.attachment.gate.active
		second.attachment.mu.Unlock()
		var turns []map[string]json.RawMessage
		if err != nil || activeRuntime != heldSubmission.RuntimeTurnID || json.Unmarshal(snapshot["turns"], &turns) != nil || len(turns) == 0 || jsonString(turns[len(turns)-1]["id"]) != heldSubmission.ProductTurnID || jsonString(turns[len(turns)-1]["status"]) != "running" || strings.Contains(string(snapshot["messages"]), "old before reconnect") || strings.Contains(string(snapshot["messages"]), "old after reconnect") {
			t.Fatalf("old runtime events affected successor: turns=%s messages=%s err=%v", snapshot["turns"], snapshot["messages"], err)
		}
		if err := second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("reattach after late old start: %v", err)
		}
		second.attachment.mu.Lock()
		activeRuntime = second.attachment.gate.active
		second.attachment.mu.Unlock()
		if activeRuntime != heldSubmission.RuntimeTurnID {
			t.Fatalf("reattach selected old runtime turn %q", activeRuntime)
		}
		return
	}
	if mode == "stop_after_restart" || mode == "stop_write_failure" {
		if err := second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("reattach local hold: %v", err)
		}
		if _, err := second.ResumePreparedPrompt(ctx, heldCommand, func(SubmittedPrompt) { t.Fatal("held prompt was republished") }); err == nil || !strings.Contains(err.Error(), "awaits runtime settlement") {
			t.Fatalf("manual resume of local hold: %v", err)
		}
		if mode == "stop_write_failure" {
			if _, err := conn.ExecContext(ctx, `CREATE TRIGGER fail_local_hold_stop BEFORE UPDATE ON go_stable_submission_intents WHEN NEW.phase='cancelled' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
				t.Fatal(err)
			}
			_, err = second.StopCurrent(ctx, "20000000-0000-4000-8000-000000000027", 2, StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "20000000-0000-4000-8000-000000000049", nil })
			if err == nil {
				t.Fatal("Stop succeeded despite failed held-intent cancellation")
			}
			intent, err := LoadStableSubmissionIntent(ctx, conn, columns.ID, heldCommand)
			if err != nil || intent == nil || intent.Phase != "prepared" || intent.Receipt != nil {
				t.Fatalf("failed Stop lost held intent: %+v %v", intent, err)
			}
			if _, err := conn.ExecContext(ctx, `DROP TRIGGER fail_local_hold_stop`); err != nil {
				t.Fatal(err)
			}
		}
		_, err = second.StopCurrent(ctx, "20000000-0000-4000-8000-000000000028", 2, StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "20000000-0000-4000-8000-000000000050", nil })
		if err != nil {
			t.Fatalf("stop local hold: %v", err)
		}
		intent, err := LoadStableSubmissionIntent(ctx, conn, columns.ID, heldCommand)
		if err != nil || intent == nil || intent.Phase != "cancelled" || intent.Receipt != nil {
			t.Fatalf("stopped local intent: %+v %v", intent, err)
		}
		_, err = second.StopCurrent(ctx, "20000000-0000-4000-8000-000000000029", 2, StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "20000000-0000-4000-8000-000000000051", nil })
		if err != nil {
			t.Fatalf("repeated Stop: %v", err)
		}
		if err := second.Close(); err != nil {
			t.Fatal(err)
		}
		second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("reattach stopped hold: %v", err)
		}
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCancelled","turnId":"` + hostTurn + `"}}`)
		for {
			page, err := second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000031", nil })
			if err != nil || page.AckErr != nil {
				t.Fatalf("stopped hold replay: %+v %v", page, err)
			}
			second.attachment.mu.Lock()
			settled := len(second.attachment.gate.inherited) == 0 && len(second.attachment.gate.cancelling) == 0
			second.attachment.mu.Unlock()
			if settled {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("cancelled turn did not settle")
			}
		}
		check, err := owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		receipt, err := check.Command(ctx, heldCommand)
		_ = check.Close()
		if err != nil || receipt != nil {
			t.Fatalf("stopped local hold reached host: %+v %v", receipt, err)
		}
		return
	}
	unconfirmed := StableSubmission{MessageID: "10000000-0000-4000-8000-000000000040", ProductTurnID: "10000000-0000-4000-8000-000000000015", DeliveryID: "10000000-0000-4000-8000-000000000044", RuntimeTurnID: "10000000-0000-4000-8000-000000000045", PermitCommandID: "10000000-0000-4000-8000-000000000046", SubmitCommandID: "10000000-0000-4000-8000-000000000047", Input: "unconfirmed"}
	if err = insertStableSubmissionIntent(ctx, conn, *link, unconfirmed); err != nil {
		t.Fatal(err)
	}
	unresolved, err := second.ReconcileSubmission(ctx, unconfirmed.SubmitCommandID)
	if err != nil || unresolved == nil || unresolved.State != "attempting" || unresolved.Receipt != nil {
		t.Fatalf("missing receipt was not left unresolved: %+v %v", unresolved, err)
	}
	blockedLater := unconfirmed
	blockedLater.SubmitCommandID = "10000000-0000-4000-8000-000000000048"
	blockedLater.PermitCommandID = "10000000-0000-4000-8000-000000000049"
	if _, err = second.SubmitSavedPrompt(ctx, blockedLater); err == nil || !strings.Contains(err.Error(), "requires reconciliation") {
		t.Fatalf("unresolved earlier submission did not block: %v", err)
	}
	checkBlocked, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	blockedHostReceipt, err := checkBlocked.Command(ctx, blockedLater.SubmitCommandID)
	_ = checkBlocked.Close()
	if err != nil || blockedHostReceipt != nil {
		t.Fatalf("blocked submission reached host: %+v %v", blockedHostReceipt, err)
	}

	if err = second.Close(); err != nil {
		t.Fatal(err)
	}
	second, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatalf("reattach held command: %v", err)
	}
	if _, err = second.SubmitSavedPrompt(ctx, blockedLater); err == nil || !strings.Contains(err.Error(), "requires reconciliation") {
		t.Fatalf("reattach lost unresolved fence: %v", err)
	}
	// This artificial intent was inserted directly above and never sent to the
	// host. Remove the test injection before exercising the earlier local hold.
	if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_submission_intents WHERE submit_command_id=?`, unconfirmed.SubmitCommandID); err != nil {
		t.Fatal(err)
	}
	before, err := second.Poll(ctx, 0, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000031", nil })
	if err != nil || before.AckErr != nil {
		t.Fatalf("pre-settlement replay: %+v %v", before, err)
	}
	checkStream, err = owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	pending, err := checkStream.Command(ctx, heldCommand)
	_ = checkStream.Close()
	if err != nil || pending != nil {
		t.Fatalf("locally held command reached host before settlement: %+v %v", pending, err)
	}
	if mode == "product" {
		inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnDelta","turnId":"` + hostTurn + `","delta":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old turn output"}}}}`)
	}
	inject(`{"sessionId":"` + runtimeSession + `","event":{"kind":"turnCancelled","turnId":"` + hostTurn + `"}}`)
	for {
		page, err := second.Poll(ctx, 100, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000031", nil })
		if err != nil || page.AckErr != nil {
			t.Fatalf("cancel replay: %+v %v", page, err)
		}
		stream, err := owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		receipt, err := stream.Command(ctx, heldCommand)
		_ = stream.Close()
		if err != nil {
			t.Fatal(err)
		}
		if receipt != nil && strings.Contains(string(receipt.Disposition), `"state":"providerAccepted"`) {
			break
		}
		if ctx.Err() != nil {
			t.Fatalf("held command was not released: %+v", receipt)
		}
	}
	updatedIntent, err := second.ReconcileSubmission(ctx, heldCommand)
	if err != nil || updatedIntent == nil || updatedIntent.Receipt == nil || !strings.Contains(string(updatedIntent.Receipt.Disposition), `"state":"providerAccepted"`) {
		t.Fatalf("held intent receipt: %+v %v", updatedIntent, err)
	}
	if mode == "product" {
		snapshot, err := live.Get(columns.ID)
		var turns []map[string]json.RawMessage
		turnErr := json.Unmarshal(snapshot["turns"], &turns)
		if err != nil || turnErr != nil || len(turns) == 0 || jsonString(turns[len(turns)-1]["id"]) != heldSubmission.ProductTurnID || jsonString(turns[len(turns)-1]["status"]) != "running" || strings.Contains(string(snapshot["messages"]), "old turn output") {
			t.Fatalf("old turn affected held successor: turns=%s messages=%s err=%v", snapshot["turns"], snapshot["messages"], err)
		}
	}
	// Preserve the exit check for a newly active product turn.
	if err = live.RecordPromptSubmitted(ctx, columns.ID, SubmittedPrompt{Message: "held", TurnID: "10000000-0000-4000-8000-000000000032", MessageID: "10000000-0000-4000-8000-000000000033"}, 2, 2000); err != nil {
		t.Fatal(err)
	}
	_, err = owner.Execute(ctx, "10000000-0000-4000-8000-000000000016", &runtimeipc.SessionRef{SessionID: runtimeSession, Generation: 1}, json.RawMessage(`{"op":"stopSession"}`))
	if err != nil {
		t.Fatal(err)
	}
	result, err := second.Poll(ctx, 0, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000017", nil })
	if err != nil || !result.Committed || result.AckErr != nil {
		t.Fatalf("managed replay: %+v %v", result, err)
	}
	visible, err := live.Get(columns.ID)
	if err != nil || !strings.Contains(string(visible["turns"]), `"interruption":"provider"`) {
		t.Fatalf("managed exit was not applied: %s %v", visible["turns"], err)
	}
	if _, err = second.Poll(ctx, 0, 2, 2000, func() (string, error) { return "", nil }); err == nil {
		t.Fatal("terminated attachment kept polling")
	}
	if err = second.Close(); err != nil {
		t.Fatal(err)
	}
	// Fail after the host admits a second task: the stored fence must remain.
	columns.ID = "10000000-0000-4000-8000-000000000020"
	value["id"] = columns.ID
	value["messages"] = []any{map[string]any{"id": "10000000-0000-4000-8000-000000000021", "role": "user", "content": "prompt", "created_at": 1, "streaming": false}}
	value["turns"] = []any{map[string]any{"id": "10000000-0000-4000-8000-000000000022", "turn_count": 1, "status": "running", "started_at": 1}}
	encoded, _ = json.Marshal(value)
	_ = json.Unmarshal(encoded, &fields)
	initial, err = PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = initial.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	projection, _ = ProjectSession(columns)
	encoded, _ = json.Marshal(projection)
	_ = json.Unmarshal(encoded, &skeleton)
	if err = live.Put(skeleton); err != nil {
		t.Fatal(err)
	}
	_, baseline, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	duplicate := StableLink{SessionID: columns.ID, Namespace: hello.Namespace, RuntimeInstance: hello.RuntimeInstance, RuntimeSessionID: runtimeSession, Generation: 1, Status: "applying", UpdatedAt: 3}
	if err = insertStableAdmissionFence(ctx, conn, duplicate, baseline); err == nil {
		t.Fatal("runtime identity was assigned to two tasks")
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_admission_promotion BEFORE UPDATE ON stable_runtime_links WHEN OLD.status='applying' AND NEW.status='live' BEGIN SELECT RAISE(ABORT,'injected promotion failure'); END`); err != nil {
		t.Fatal(err)
	}
	failedAttempt := "10000000-0000-4000-8000-000000000023"
	if _, err = manager.Admit(ctx, columns.ID, failedAttempt, root, identity.Controller, runtimeipc.CurrentHello(), StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir()}, 3); err == nil {
		t.Fatal("admission promotion unexpectedly succeeded")
	}
	link, err = LoadStableLink(ctx, conn, columns.ID)
	if err != nil || link == nil || link.Status != "applying" || link.RuntimeSessionID != failedAttempt {
		t.Fatalf("admission fence lost: %+v %v", link, err)
	}
	foreign := *link
	foreign.RuntimeSessionID = "10000000-0000-4000-8000-000000000099"
	if err = clearStableAdmissionFence(ctx, conn, foreign); err == nil {
		t.Fatal("foreign owner cleared admission fence")
	}
	link, err = LoadStableLink(ctx, conn, columns.ID)
	if err != nil || link == nil || link.RuntimeSessionID != failedAttempt {
		t.Fatalf("admission fence changed: %+v %v", link, err)
	}
	if _, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello()); err == nil {
		t.Fatal("ambiguous admission was reattached automatically")
	}
	stream, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	inventory, err = stream.Reconcile(ctx, owner.Grant().Epoch)
	_ = stream.Close()
	if err != nil || !strings.Contains(string(inventory), failedAttempt) {
		t.Fatalf("admitted provider missing after promotion failure: %v", err)
	}
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER reject_admission_promotion`); err != nil {
		t.Fatal(err)
	}
	columns.ID = "10000000-0000-4000-8000-000000000060"
	value["id"] = columns.ID
	value["messages"] = []any{map[string]any{"id": "10000000-0000-4000-8000-000000000061", "role": "user", "content": "stop test", "created_at": 1, "streaming": false}}
	value["turns"] = []any{}
	encoded, _ = json.Marshal(value)
	_ = json.Unmarshal(encoded, &fields)
	initial, err = PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err := initial.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	projection, _ = ProjectSession(columns)
	encoded, _ = json.Marshal(projection)
	_ = json.Unmarshal(encoded, &skeleton)
	if err := live.Put(skeleton); err != nil {
		t.Fatal(err)
	}
	const stopRuntime = "10000000-0000-4000-8000-000000000062"
	stopping, err := manager.Admit(ctx, columns.ID, stopRuntime, root, identity.Controller, runtimeipc.CurrentHello(), StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir()}, 4)
	if err != nil {
		t.Fatal(err)
	}
	stopReceipt, err := stopping.StopProviderSessionForSwitch(ctx, "10000000-0000-4000-8000-000000000063")
	if err != nil || !strings.Contains(string(stopReceipt.Disposition), `"kind":"completed"`) {
		t.Fatalf("confirmed provider stop: %s %v", stopReceipt.Disposition, err)
	}
	if link, err := LoadStableLink(ctx, conn, columns.ID); err != nil || link != nil {
		t.Fatalf("confirmed stop retained link: %+v %v", link, err)
	}
	stream, err = owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	inventory, err = stream.Reconcile(ctx, owner.Grant().Epoch)
	_ = stream.Close()
	if err != nil {
		t.Fatal(err)
	}
	var stoppedInventory struct {
		Sessions []struct {
			Session struct {
				SessionID string `json:"sessionId"`
			} `json:"session"`
			Status struct {
				State string `json:"state"`
			} `json:"status"`
		} `json:"sessions"`
	}
	if err := json.Unmarshal(inventory, &stoppedInventory); err != nil {
		t.Fatal(err)
	}
	foundStopped := false
	for _, session := range stoppedInventory.Sessions {
		if session.Session.SessionID == stopRuntime && session.Status.State == "terminated" {
			foundStopped = true
		}
	}
	if !foundStopped {
		t.Fatal("host did not report terminated provider generation")
	}
	if err := stopping.Close(); err != nil {
		t.Fatal(err)
	}
	// Simulate daemon death after the host confirmed its original stop, both
	// before replay and after its final event was committed and acknowledged.
	for i, checkpointed := range []bool{false, true} {
		columns.ID = fmt.Sprintf("30000000-0000-4000-8000-%012d", i*10+1)
		value["id"] = columns.ID
		value["messages"] = []any{map[string]any{"id": fmt.Sprintf("30000000-0000-4000-8000-%012d", i*10+4), "role": "user", "content": "stop recovery", "created_at": 1, "streaming": false}}
		encoded, _ = json.Marshal(value)
		fields = nil
		_ = json.Unmarshal(encoded, &fields)
		initial, err = PrepareIndexedNewSessionWrite(columns, fields)
		if err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if err = initial.Write(ctx, conn); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			t.Fatal(err)
		}
		projection, _ = ProjectSession(columns)
		encoded, _ = json.Marshal(projection)
		skeleton = nil
		_ = json.Unmarshal(encoded, &skeleton)
		if err = live.Put(skeleton); err != nil {
			t.Fatal(err)
		}
		runtimeID := fmt.Sprintf("30000000-0000-4000-8000-%012d", i*10+2)
		commandID := fmt.Sprintf("30000000-0000-4000-8000-%012d", i*10+3)
		active, err := manager.Admit(ctx, columns.ID, runtimeID, root, identity.Controller, runtimeipc.CurrentHello(), StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir()}, 4)
		if err != nil {
			t.Fatal(err)
		}
		stopRow, err := LoadStableLink(ctx, conn, columns.ID)
		if err != nil || stopRow == nil {
			t.Fatalf("link: %+v %v", stopRow, err)
		}
		if err = insertSwitchStop(ctx, conn, *stopRow, commandID); err != nil {
			t.Fatal(err)
		}
		receipt, err := owner.Execute(ctx, commandID, &runtimeipc.SessionRef{SessionID: runtimeID, Generation: stopRow.Generation}, json.RawMessage(`{"op":"stopSession"}`))
		if err != nil || !switchStopCompleted(&receipt, commandID) {
			t.Fatalf("stop: %+v %v", receipt, err)
		}
		if err = active.Close(); err != nil {
			t.Fatal(err)
		}
		// Recreate daemon-local session state and acquire a new controller epoch.
		live, err = LoadLiveSessions(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		registry = &runtimeipc.ControllerRegistry{}
		manager = NewStableRuntimeManager(live, registry)
		owner, err = registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatal(err)
		}
		recovered, reattached, err := manager.StartOrReattach(ctx, columns.ID, "30000000-0000-4000-8000-000000000090", root, identity.Controller, runtimeipc.CurrentHello(), StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir()}, 5)
		if err != nil || !reattached || !recovered.SwitchRecoveryPending() {
			t.Fatalf("recovery: %+v %v", recovered, err)
		}
		if checkpointed {
			recovered.attachment.stopped = false
			result, err := recovered.attachment.poll(ctx, 0, 5, 5000, func() (string, error) { return "30000000-0000-4000-8000-000000000099", nil }, nil, nil, nil)
			if err != nil || !result.Terminated || result.AckErr != nil {
				t.Fatalf("checkpoint: %+v %v", result, err)
			}
			if err = recovered.Close(); err != nil {
				t.Fatal(err)
			}
			live, err = LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			registry = &runtimeipc.ControllerRegistry{}
			manager = NewStableRuntimeManager(live, registry)
			owner, err = registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatal(err)
			}
			recovered, err = manager.Reattach(ctx, columns.ID, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatal(err)
			}
		}
		err = recovered.ReplayStoppedProviderSwitch(ctx, 5, 5000, func() (string, error) { return "30000000-0000-4000-8000-000000000098", nil }, func([]StableDriverEvent) {})
		if !errors.Is(err, ErrSwitchReplayChanged) {
			t.Fatalf("replay checkpointed=%v: %v", checkpointed, err)
		}
		if link, err := LoadStableLink(ctx, conn, columns.ID); err != nil || link != nil {
			t.Fatalf("retirement: %+v %v", link, err)
		}
		if err = ensureNoPendingSwitchStop(ctx, conn, columns.ID); err != nil {
			t.Fatal(err)
		}
		if err = recovered.Close(); err != nil {
			t.Fatal(err)
		}
	}
	staleOwner := owner
	if _, err = (&runtimeipc.ControllerRegistry{}).Get(ctx, root, identity.Controller, runtimeipc.CurrentHello()); err != nil {
		t.Fatal(err)
	}
	neverRoute := func(context.Context, runtimeipc.ForwardedRequest, bool) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func()) {
		t.Error("stale service attempted to route a request")
		return "", runtimeipc.SessionRef{}, nil, nil
	}
	err = RunStableIngressService(ctx, staleOwner, db, neverRoute)
	var host *runtimeipc.HostError
	if !errors.As(err, &host) || (host.Code != "staleEpoch" && host.Code != "unauthorized") {
		t.Fatalf("stale service did not stop: %v", err)
	}
}

func TestStableRecoveredAckFencesReplacedOwner(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	old := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Generation: 1, AppliedSeq: 2, Status: "live"}
	if err := SaveStableLink(ctx, conn, old); err != nil {
		t.Fatal(err)
	}
	replacement := old
	replacement.RuntimeSessionID = "00000000-0000-4000-8000-000000000004"
	if err := SaveStableLink(ctx, conn, replacement); err != nil {
		t.Fatal(err)
	}
	acknowledged := false
	host := testAcknowledger(func(context.Context, uint64, runtimeipc.EventCursor) error { acknowledged = true; return nil })
	err := NewLiveSessions(db).ackStableCursor(ctx, host, 1, old, runtimeipc.EventCursor{SessionID: old.RuntimeSessionID, Generation: old.Generation, Applied: old.AppliedSeq})
	if err == nil || acknowledged {
		t.Fatalf("replaced owner acknowledged: %v", err)
	}
}

func TestStableReattachmentChecksSurvivingLaunchPolicy(t *testing.T) {
	row := StableLink{RuntimeSessionID: "00000000-0000-4000-8000-000000000005"}
	for _, tc := range []struct {
		name, provider, mode, launch string
		valid                        bool
	}{
		{"matching codex", "codex", "ask", `{"approvalPolicy":"untrusted","sandbox":"read-only"}`, true},
		{"different approval", "codex", "ask", `{"approvalPolicy":"never","sandbox":"read-only"}`, false},
		{"different sandbox", "codex", "ask", `{"approvalPolicy":"untrusted","sandbox":"danger-full-access"}`, false},
		{"missing sandbox", "codex", "ask", `{"approvalPolicy":"untrusted"}`, false},
		{"missing launch", "codex", "ask", `null`, false},
		{"devin launch", "devin", "ask", `{"cwd":"/work"}`, true},
		{"devin missing launch", "devin", "ask", `null`, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			inventory := json.RawMessage(`{"sessions":[{"session":{"sessionId":"` + row.RuntimeSessionID + `"},"launch":` + tc.launch + `}]}`)
			err := validateStableLaunch(inventory, row, tc.provider, tc.mode, false)
			if (err == nil) != tc.valid {
				t.Fatalf("policy validation: %v", err)
			}
		})
	}
}
