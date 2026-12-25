package backend

import (
	"bufio"
	"context"
	"database/sql"
	stdbinary "encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

const runtimeIDForFixture = "00000000-0000-4000-8000-000000000020"

type successorViewFixture struct{ stopFixture }

func (s *successorViewFixture) TaskViewSnapshot(context.Context, bool, bool) (map[string]json.RawMessage, bool, error) {
	return map[string]json.RawMessage{"status": json.RawMessage(`"idle"`)}, true, nil
}

func TestStablePromptWebSocketThroughRustRuntime(t *testing.T) {
	t.Run("agent_ingress", func(t *testing.T) { testStablePromptWebSocketThroughRustRuntime(t, "agent_ingress") })
	t.Run("agent_ingress_interrupt", func(t *testing.T) { testStablePromptWebSocketThroughRustRuntime(t, "agent_ingress_interrupt") })
	t.Run("agent_queue", func(t *testing.T) { testStablePromptWebSocketThroughRustRuntime(t, "agent_queue") })
	t.Run("agent_queue_cancel", func(t *testing.T) { testStablePromptWebSocketThroughRustRuntime(t, "agent_queue_cancel") })
	t.Run("prompt", func(t *testing.T) { testStablePromptWebSocketThroughRustRuntime(t, "prompt") })
	t.Run("deferred_stop", func(t *testing.T) { testStablePromptWebSocketThroughRustRuntime(t, "deferred_stop") })
	t.Run("late_reasoning", func(t *testing.T) { testStablePromptWebSocketThroughRustRuntime(t, "late_reasoning") })
	t.Run("late_new_reasoning", func(t *testing.T) { testStablePromptWebSocketThroughRustRuntime(t, "late_new_reasoning") })
}

func testStablePromptWebSocketThroughRustRuntime(t *testing.T, mode string) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to Rust runtime fixture")
	}
	hostRoot := filepath.Join(t.TempDir(), "private")
	if err := os.Mkdir(hostRoot, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--root", hostRoot, "--namespace", "go-prompt-e2e", "--enable-fake-devin", "--event-stdin")
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	replies := bufio.NewReader(stdout)
	inject := func(event any) {
		t.Helper()
		payload, e := json.Marshal(map[string]any{"sessionId": runtimeIDForFixture, "event": event})
		if e != nil {
			t.Fatal(e)
		}
		if _, e = fmt.Fprintln(stdin, string(payload)); e != nil {
			t.Fatal(e)
		}
		line, e := replies.ReadString('\n')
		if e != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("fixture injection: %q %v", line, e)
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
		endpoint, err := runtimeipc.ReadEndpoint(hostRoot)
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
			t.Fatal("runtime fixture did not start")
		}
		time.Sleep(10 * time.Millisecond)
	}
	raw, err := os.ReadFile(filepath.Join(hostRoot, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct {
		Controller string `json:"controller"`
	}
	if json.Unmarshal(raw, &identity) != nil || identity.Controller == "" {
		t.Fatal("invalid fixture identity")
	}
	root := t.TempDir()
	var directoryOwner *storage.DataDirectoryOwner
	if strings.HasPrefix(mode, "agent_ingress") {
		directoryOwner, err = storage.OpenDataDirectoryOwner(root, nil)
		if err != nil {
			t.Fatal(err)
		}
		defer directoryOwner.Close()
	}
	db := seedHydrationDB(t, root, true, false, false, false)
	defer db.Close()
	configuration := `{"type":"configuration","configuration":{"provider":"devin","options":{"mode":"ask"}},"auto_route":false}`
	if _, err = db.Exec(`UPDATE sessions SET provider='devin',task_configuration=? WHERE id=?`, configuration, fixtureID); err != nil {
		t.Fatal(err)
	}
	const sourceTask = "10000000-0000-4000-8000-000000000041"
	const sourceRuntime = "10000000-0000-4000-8000-000000000042"
	if strings.HasPrefix(mode, "agent_ingress") {
		columns := storage.SessionColumns{ID: sourceTask, ProjectID: fixtureProject, Title: "Sender task", Provider: "devin", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
		value, err := storage.ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		delete(value, "detail_loaded")
		value["runtime_mode"] = "ask"
		value["messages"] = []any{map[string]any{"id": "10000000-0000-4000-8000-000000000043", "role": "user", "content": "prior", "created_at": 1, "streaming": false}}
		raw, _ := json.Marshal(value)
		var fields map[string]json.RawMessage
		if err = json.Unmarshal(raw, &fields); err != nil {
			t.Fatal(err)
		}
		write, err := storage.PrepareIndexedNewSessionWrite(columns, fields)
		if err != nil {
			t.Fatal(err)
		}
		conn, err := db.Conn(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(context.Background(), "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if err = write.Write(context.Background(), conn); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(context.Background(), `UPDATE sessions SET task_configuration=? WHERE id=?`, configuration, sourceTask); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(context.Background(), "COMMIT"); err != nil {
			t.Fatal(err)
		}
		_ = conn.Close()
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	if strings.HasPrefix(mode, "agent_ingress") {
		if _, err = boss.SaveSnapshot(ctx, db, nil, []byte(`{"identity":{"id":"10000000-0000-4000-8000-000000000099"},"sessionId":null,"employees":[]}`)); err != nil {
			t.Fatal(err)
		}
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	if strings.HasPrefix(mode, "agent_queue") || strings.HasPrefix(mode, "agent_ingress") {
		if _, err = live.CancelAgentQueuedPrompt(ctx, fixtureID, "00000000-0000-4000-8000-000000000010", 9); err != nil {
			t.Fatal(err)
		}
	}
	registry := &runtimeipc.ControllerRegistry{}
	manager := storage.NewStableRuntimeManager(live, registry)
	const runtime = runtimeIDForFixture
	attachment, err := manager.Admit(ctx, fixtureID, runtime, hostRoot, identity.Controller, runtimeipc.CurrentHello(), storage.StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir()}, 10)
	if err != nil {
		t.Fatal(err)
	}
	defer attachment.Close()
	if err = attachment.PrepareDaemonRoute(ctx, runtime); err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &StableStopBackend{Hub: hub, Sessions: live, Labels: storage.StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, ExperimentalAgentQueueDrain: strings.HasPrefix(mode, "agent_queue") || strings.HasPrefix(mode, "agent_ingress")}
	if strings.HasPrefix(mode, "agent_ingress") {
		// No other process writes this isolated Boss root.
		gate, err := boss.NewPromptAuthorityGate(directoryOwner)
		if err != nil {
			t.Fatal(err)
		}
		settingsRoot := t.TempDir()
		settings, err := storage.OpenPartialSettingsOwner(ctx, filepath.Join(settingsRoot, "settings.json"), nil, storage.PartialDaemonSettingsCodec{}, storage.NewFileOnlySecretStore(settingsRoot), nil)
		if err != nil {
			t.Fatal(err)
		}
		if err = settings.Replace(ctx, []byte(`{"agent_tools_enabled":true}`), nil); err != nil {
			t.Fatal(err)
		}
		if err = manager.ConfigureExperimentalAgentPromptIngress(&storage.ExperimentalAgentPromptIngressConfig{Settings: settings, AcquireAuthority: func(context.Context) (storage.AgentPromptAuthorizer, func(), error) {
			lease, err := gate.TryObserve()
			if errors.Is(err, boss.ErrPromptAuthorityBusy) {
				return nil, nil, storage.ErrAgentPromptAuthorityBusy
			}
			if err != nil {
				return nil, nil, err
			}
			return func(ctx context.Context, conn *sql.Conn, source, target string, _ runtimeipc.ForwardedRequest) error {
				if source != sourceTask || target != fixtureID {
					return storage.ErrAgentPromptDenied
				}
				route, err := lease.ResolveRouteInTransaction(ctx, conn, source, target)
				if err != nil {
					return err
				}
				if route.Kind != boss.PromptRouteOrdinary || route.Target != target || route.Sender.Managed() || route.AddressedTarget.EmployeeIncludingRetired() {
					return storage.ErrAgentPromptDenied
				}
				var count int
				if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id IN (?,?) AND boss_managed=0`, source, target).Scan(&count); err != nil {
					return err
				}
				if count != 2 {
					return storage.ErrAgentPromptDenied
				}
				return nil
			}, lease.Close, nil
		}, Schedule: backend.ScheduleAgentPrompt}); err != nil {
			t.Fatal(err)
		}
	}
	var cancelSelected atomic.Bool
	if mode == "agent_queue_cancel" {
		backend.NewID = func() (string, error) {
			if cancelSelected.CompareAndSwap(true, false) {
				if _, err := live.CancelAgentQueuedPrompt(ctx, fixtureID, "10000000-0000-4000-8000-000000000031", 21); err != nil {
					return "", err
				}
			}
			return runtimeUUID()
		}
	}
	if err = backend.Bind(fixtureID, runtime, attachment); err != nil {
		t.Fatal(err)
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Capabilities: transport.HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	client, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	_ = client.SetReadDeadline(time.Now().Add(5 * time.Second))
	const clientID = "00000000-0000-4000-8000-000000000021"
	const requestID = "00000000-0000-4000-8000-000000000022"
	const turn = "00000000-0000-4000-8000-000000000023"
	const message = "00000000-0000-4000-8000-000000000024"
	if err = client.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-token", "clientId": clientID}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err = client.ReadJSON(&hello); err != nil {
		t.Fatal(err)
	}
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000032", "sessionId": fixtureID, "runtimeId": "00000000-0000-0000-0000-000000000000", "command": map[string]any{"type": "attachSession"}}); err != nil {
		t.Fatal(err)
	}
	var attached map[string]any
	if err = client.ReadJSON(&attached); err != nil {
		t.Fatal(err)
	}
	attachmentPayload := attached["outcome"].(map[string]any)["payload"].(map[string]any)
	if attachmentPayload["runtimeId"] != runtime || attachmentPayload["supportsSteer"] != false || attachmentPayload["supportsUserInputActions"] != false {
		t.Fatalf("attach: %+v", attached)
	}
	pumpCtx, stopPump := context.WithCancel(ctx)
	pump, err := backend.StartRuntimeEvents(pumpCtx, fixtureID, runtime)
	if err != nil {
		t.Fatal(err)
	}
	backend.mu.Lock()
	route := backend.routes[fixtureID]
	backend.mu.Unlock()
	route.mu.Lock()
	ready := route.recoveryReady
	route.mu.Unlock()
	if !ready {
		t.Fatal("reconciled Rust runtime did not enable recovery after initial replay")
	}
	if err = attachment.ActivateDaemonRoute(ctx, runtime); err != nil {
		t.Fatal(err)
	}
	if strings.HasPrefix(mode, "agent_queue") || strings.HasPrefix(mode, "agent_ingress") {
		route.mu.Lock()
		route.queueReady = true
		route.mu.Unlock()
	}
	if _, err = backend.StartRuntimeEvents(pumpCtx, fixtureID, runtime); err == nil {
		t.Fatal("duplicate event pump was accepted")
	}
	if strings.HasPrefix(mode, "agent_ingress") {
		source, err := manager.Admit(ctx, sourceTask, sourceRuntime, hostRoot, identity.Controller, runtimeipc.CurrentHello(), storage.StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir()}, 10)
		if err != nil {
			t.Fatalf("source admission: %v", err)
		}
		defer source.Close()
		if err = source.PrepareDaemonRoute(ctx, sourceRuntime); err != nil {
			t.Fatal(err)
		}
		if err = source.CatchUpInitial(ctx, 10, 10000, runtimeUUID, func([]storage.StableDriverEvent) {}, func() bool { return false }); err != nil {
			t.Fatal(err)
		}
		if err = source.ActivateDaemonRoute(ctx, sourceRuntime); err != nil {
			t.Fatal(err)
		}
		sourceCtx, stopSource := context.WithCancel(ctx)
		ingressDone, err := source.StartIngressService(sourceCtx, sourceRuntime, func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage {
			return json.RawMessage(`{"outcome":"failed","detail":"generic handler was used"}`)
		})
		if err != nil {
			t.Fatal(err)
		}
		defer func() { stopSource(); <-ingressDone }()
		owner, err := registry.Get(ctx, hostRoot, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatal(err)
		}
		stream, err := owner.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer stream.Close()
		ref := runtimeipc.SessionRef{SessionID: sourceRuntime, Generation: 1}
		grant, err := stream.IssueGrant(ctx, owner.Grant().Epoch, ref, 60000)
		if err != nil {
			t.Fatal(err)
		}
		endpoint, err := runtimeipc.ReadEndpoint(hostRoot)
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
			data, err := json.Marshal(value)
			if err != nil {
				t.Fatal(err)
			}
			var size [4]byte
			stdbinary.BigEndian.PutUint32(size[:], uint32(len(data)))
			if _, err = agent.Write(append(size[:], data...)); err != nil {
				t.Fatal(err)
			}
			if _, err = io.ReadFull(agent, size[:]); err != nil {
				t.Fatal(err)
			}
			data = make([]byte, stdbinary.BigEndian.Uint32(size[:]))
			if _, err = io.ReadFull(agent, data); err != nil {
				t.Fatal(err)
			}
			return data
		}
		if reply := call(map[string]any{"namespace": endpoint.Namespace, "auth": map[string]any{"role": "agent", "grant": grant}}); !strings.Contains(string(reply), `"response":"ok"`) {
			t.Fatal("agent authentication failed")
		}
		const ingressID = "10000000-0000-4000-8000-000000000044"
		subject := map[string]any{"type": "agentPrompt", "taskId": fixtureID, "prompt": "agent follow-up"}
		if mode == "agent_ingress" {
			subject["delivery"] = "queue"
		} // Omitted delivery defaults to interrupt.
		reply := call(map[string]any{"op": "ingress", "request": map[string]any{"requestId": ingressID, "class": "cli", "subject": subject, "deadlineMs": time.Now().Add(time.Minute).UnixMilli()}})
		if !strings.Contains(string(reply), `"response":"ingress"`) {
			t.Fatal("agent prompt was not forwarded")
		}
		submitted, drained := false, false
		for !submitted || !drained {
			var item map[string]any
			if err = client.ReadJSON(&item); err != nil {
				t.Fatalf("agent ingress events: %v", err)
			}
			if item["type"] != "event" {
				continue
			}
			event, _ := item["event"].(map[string]any)
			payload, _ := event["payload"].(map[string]any)
			switch event["kind"] {
			case "queuedMessagesChanged":
				messages, ok := payload["messages"].([]any)
				if !ok {
					t.Fatalf("queue event: %+v", item)
				}
				if len(messages) == 0 && submitted {
					drained = true
				}
			case "promptSubmitted":
				if payload["messageId"] != ingressID || payload["sentByTask"] != sourceTask {
					t.Fatalf("agent prompt event: %+v", item)
				}
				submitted = true
			}
		}
		inspector, err := owner.OpenServiceStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer inspector.Close()
		for {
			item, err := inspector.ServiceIngressInspect(ctx, owner.Grant().Epoch, ref, ingressID)
			if err != nil {
				t.Fatal(err)
			}
			if item != nil && strings.Contains(string(item.Disposition), `"state":"completed"`) {
				break
			}
			if ctx.Err() != nil {
				t.Fatal("agent receipt did not complete")
			}
			time.Sleep(10 * time.Millisecond)
		}
		var input, state, disposition string
		for {
			err = db.QueryRowContext(ctx, `SELECT json_extract(submission_json,'$.Input'),state,COALESCE(json_extract(receipt_json,'$.disposition.state'),'') FROM go_stable_submission_intents WHERE task_id=? AND message_id=?`, fixtureID, ingressID).Scan(&input, &state, &disposition)
			if err == nil && state == "recorded" {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("provider receipt missing: %v", err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		if disposition != "providerAccepted" || !strings.Contains(input, `"Sender task"`) || !strings.HasSuffix(input, "\n\nagent follow-up") {
			t.Fatal("provider did not accept the attributed agent prompt")
		}
		stopPump()
		select {
		case exit := <-pump:
			if exit.Err != nil || exit.Terminated {
				t.Fatalf("pump exit: %+v", exit)
			}
		case <-time.After(3 * time.Second):
			t.Fatal("agent ingress pump did not stop")
		}
		return
	}
	if strings.HasPrefix(mode, "agent_queue") {
		const queuedID = "10000000-0000-4000-8000-000000000031"
		const sender = "10000000-0000-4000-8000-000000000032"
		expectedID, expectedMessage := queuedID, "agent follow-up"
		if _, err = live.EnqueueAgentPrompt(ctx, fixtureID, queuedID, sender, "agent follow-up", 20, func(context.Context, *sql.Conn) error { return nil }); err != nil {
			t.Fatal(err)
		}
		if mode == "agent_queue_cancel" {
			expectedID, expectedMessage = "10000000-0000-4000-8000-000000000033", "later follow-up"
			if _, err = live.EnqueueAgentPrompt(ctx, fixtureID, expectedID, sender, expectedMessage, 21, func(context.Context, *sql.Conn) error { return nil }); err != nil {
				t.Fatal(err)
			}
			cancelSelected.Store(true)
		}
		if !backend.WakeAgentQueue(fixtureID, runtime) {
			t.Fatal("idle runtime rejected queue wake")
		}
		promptSeen, queueSeen := false, false
		for !promptSeen || !queueSeen {
			var item map[string]any
			if err = client.ReadJSON(&item); err != nil {
				t.Fatalf("agent queue events: %v", err)
			}
			if item["type"] != "event" {
				continue
			}
			event, _ := item["event"].(map[string]any)
			payload, _ := event["payload"].(map[string]any)
			switch event["kind"] {
			case "promptSubmitted":
				if payload["messageId"] != expectedID || payload["message"] != expectedMessage || payload["sentByTask"] != sender {
					t.Fatalf("agent queue prompt event: %+v", item)
				}
				promptSeen = true
			case "queuedMessagesChanged":
				messages, ok := payload["messages"].([]any)
				if !ok || len(messages) != 0 {
					t.Fatalf("agent queue change: %+v", item)
				}
				queueSeen = true
			}
		}
		var input, state, disposition string
		deadline := time.Now().Add(3 * time.Second)
		for {
			err = db.QueryRowContext(ctx, `SELECT json_extract(submission_json,'$.Input'),state,COALESCE(json_extract(receipt_json,'$.disposition.state'),'') FROM go_stable_submission_intents WHERE task_id=? AND message_id=?`, fixtureID, expectedID).Scan(&input, &state, &disposition)
			if err == nil && state == "recorded" {
				break
			}
			if time.Now().After(deadline) {
				t.Fatalf("agent delivery receipt missing: state=%q disposition=%q err=%v", state, disposition, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		if !strings.Contains(input, "goddard-agent prompt "+sender) || !strings.HasSuffix(input, "\n\n"+expectedMessage) {
			t.Fatalf("missing sender attribution in host input: %q", input)
		}
		if disposition != "providerAccepted" {
			t.Fatalf("host did not accept queued delivery: %q", disposition)
		}
		stopPump()
		select {
		case exit := <-pump:
			if exit.Err != nil || exit.Terminated {
				t.Fatalf("agent queue pump exit: %+v", exit)
			}
		case <-time.After(3 * time.Second):
			t.Fatal("agent queue pump did not stop")
		}
		return
	}
	command := map[string]any{"type": "promptWithConfiguration", "prompt": "provider text", "turnId": turn, "messageId": message, "configuration": map[string]any{"provider": "devin", "options": map[string]any{"mode": "ask", "model": "prompt-model"}}, "presentation": map[string]any{"content": "human text"}}
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": runtime, "command": command}); err != nil {
		t.Fatal(err)
	}
	deadline = time.Now().Add(3 * time.Second)
	for {
		var pending int
		err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_config_intents WHERE task_id=? AND revision=1 AND resolved=0 AND json_extract(receipt_json,'$.disposition.state')='providerAccepted'`, fixtureID).Scan(&pending)
		if err == nil && pending == 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("configuration intent not pending: %v", err)
		}
		time.Sleep(10 * time.Millisecond)
	}
	eventSeen, responseSeen := false, false
	for !eventSeen || !responseSeen {
		var item map[string]any
		if err = client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		switch item["type"] {
		case "event":
			event := item["event"].(map[string]any)
			if event["kind"] == "connected" || event["kind"] == "configActivated" {
				continue
			}
			if event["kind"] != "promptSubmitted" {
				t.Fatalf("unexpected event: %+v", item)
			}
			payload := event["payload"].(map[string]any)
			if payload["message"] != "human text" || payload["turnId"] != turn || payload["messageId"] != message {
				t.Fatalf("prompt event: %+v", item)
			}
			eventSeen = true
		case "response":
			outcome := item["outcome"].(map[string]any)
			if outcome["status"] != "ok" {
				t.Fatalf("prompt response: %+v", item)
			}
			responseSeen = true
		default:
			t.Fatalf("unexpected message: %+v", item)
		}
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	storedRuntime, err := storage.LoadActiveDaemonRoute(ctx, conn, fixtureID)
	_ = conn.Close()
	if err != nil || storedRuntime != runtime {
		t.Fatalf("managed prompt lost daemon route: %q %v", storedRuntime, err)
	}
	if mode == "deferred_stop" {
		var submissionJSON string
		if err = db.QueryRowContext(ctx, `SELECT submission_json FROM go_stable_submission_intents WHERE task_id=? AND message_id=?`, fixtureID, message).Scan(&submissionJSON); err != nil {
			t.Fatal(err)
		}
		var submission storage.StableSubmission
		if err = json.Unmarshal([]byte(submissionJSON), &submission); err != nil {
			t.Fatal(err)
		}
		inject(map[string]any{"kind": "turnStarted", "turnId": submission.RuntimeTurnID, "deliveryId": submission.DeliveryID})
		for {
			working, e := attachment.RecoveryWorkingTurnID(ctx)
			if e == nil && working == submission.RuntimeTurnID {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("working turn did not reach committed cursor: %q %v", working, e)
			}
			time.Sleep(10 * time.Millisecond)
		}
		conn, err := db.Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		before, err := storage.LoadActiveDaemonRoute(ctx, conn, fixtureID)
		_ = conn.Close()
		if err != nil || before != runtime {
			t.Fatalf("route before stop: %q %v", before, err)
		}
		receipt, err := attachment.StopCurrent(ctx, "00000000-0000-4000-8000-000000000039", 20, storage.StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "00000000-0000-4000-8000-000000000040", nil })
		if err != nil {
			t.Fatalf("stop: %+v %v", receipt, err)
		}
		if string(receipt.Disposition) != `{"state":"providerAccepted"}` {
			t.Fatalf("unexpected stop receipt: %s", receipt.Disposition)
		}
		conn, err = db.Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		storedRuntime, err := storage.LoadActiveDaemonRoute(ctx, conn, fixtureID)
		_ = conn.Close()
		// The host accepted cancellation, but this submission was still in the
		// deferred cancellation path when Stop was persisted. Its route must
		// remain dirty until recovery can reconcile that durable intent.
		if err != nil || storedRuntime != "" {
			t.Fatalf("deferred stop certified daemon route: %q %v", storedRuntime, err)
		}
		stopPump()
		select {
		case exit := <-pump:
			if exit.Err != nil || exit.Terminated {
				t.Fatalf("idle pump cancellation: %+v", exit)
			}
		case <-time.After(3 * time.Second):
			t.Fatal("idle pump did not stop")
		}
		return
	}
	if mode == "late_reasoning" || mode == "late_new_reasoning" {
		expectedThought := "Earlier\n\ncontinued\n\n later"
		if mode == "late_new_reasoning" {
			expectedThought = "\n\n later"
		}
		encodedThought, _ := json.Marshal(expectedThought)
		expectedJSON := string(encodedThought[1 : len(encodedThought)-1])
		var saved string
		if err := db.QueryRowContext(ctx, `SELECT submission_json FROM go_stable_submission_intents WHERE task_id=? AND message_id=?`, fixtureID, message).Scan(&saved); err != nil {
			t.Fatal(err)
		}
		var old storage.StableSubmission
		if err := json.Unmarshal([]byte(saved), &old); err != nil {
			t.Fatal(err)
		}
		inject(map[string]any{"kind": "configActivated", "revision": 1, "boundary": "immediate", "effective": map[string]any{"provider": "devin", "model": "prompt-model", "options": nil}})
		inject(map[string]any{"kind": "turnStarted", "turnId": old.RuntimeTurnID, "deliveryId": old.DeliveryID})
		if mode == "late_reasoning" {
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "plan", "entries": []any{}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "current_mode_update", "currentModeId": "ask"}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "config_option_update", "configOptions": []any{}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "usage_update", "used": 123, "size": 4096}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "available_commands_update", "availableCommands": []any{map[string]any{"name": "fix", "description": "Repair"}}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "tool_call", "toolCallId": "fixture-read", "title": "Read file", "kind": "read", "status": "in_progress", "rawInput": map[string]any{"path": "src/app.rs"}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "tool_call_update", "toolCallId": "fixture-agent", "status": "in_progress", "_meta": map[string]any{"cognition.ai/subagent_started": map[string]any{"agentId": "fixture-agent", "title": "Echo hello"}}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "tool_call", "toolCallId": "fixture-child", "title": "Ran echo", "kind": "execute", "rawInput": map[string]any{"command": "echo hi"}, "_meta": map[string]any{"cognition.ai/subagent_context": map[string]any{"parentAgentId": "fixture-agent"}}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "tool_call_update", "toolCallId": "fixture-long", "status": "completed", "rawOutput": strings.Repeat("界", 8100)}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "tool_call_update", "toolCallId": "fixture-image", "status": "completed", "rawOutput": map[string]any{"type": "image", "url": "https://example.invalid/fixture.png"}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "agent_thought_chunk", "content": map[string]any{"type": "text", "text": "Earlier"}}})
			for i := 0; i < 2; i++ {
				inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "agent_thought_chunk", "content": map[string]any{"type": "text", "text": "\n"}}})
			}
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "agent_message_chunk", "content": map[string]any{"type": "text", "text": ""}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "agent_message_chunk", "content": map[string]any{"type": "image", "data": "fixture", "mimeType": "image/png"}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "agent_thought_chunk", "content": map[string]any{"type": "audio", "data": "fixture", "mimeType": "audio/wav"}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "usage_update", "used": 124, "size": 4096}})
			for {
				var detail string
				err := db.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, fixtureID).Scan(&detail)
				if err == nil && strings.Contains(detail, `"tokens":124`) {
					break
				}
				if ctx.Err() != nil {
					t.Fatalf("non-text notifications did not checkpoint: %v", err)
				}
				time.Sleep(10 * time.Millisecond)
			}
			for {
				var count int
				err := db.QueryRowContext(ctx, `SELECT newlines FROM go_stable_historical_reasoning_pending WHERE task_id=? AND turn_id=?`, fixtureID, old.RuntimeTurnID).Scan(&count)
				if err == nil && count == 2 {
					break
				}
				if ctx.Err() != nil {
					t.Fatalf("active newline not checkpointed: %d %v", count, err)
				}
				time.Sleep(10 * time.Millisecond)
			}
			stopPump()
			select {
			case exit := <-pump:
				if exit.Err != nil || exit.Terminated {
					t.Fatalf("active pump stop: %+v", exit)
				}
			case <-ctx.Done():
				t.Fatal("active pump did not stop")
			}
			backend.Unbind(fixtureID, runtime)
			if err = attachment.Close(); err != nil {
				t.Fatal(err)
			}
			attachment, err = manager.Reattach(ctx, fixtureID, hostRoot, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatalf("reattach active newline: %v", err)
			}
			defer attachment.Close()
			if err = backend.Bind(fixtureID, runtime, attachment); err != nil {
				t.Fatal(err)
			}
			pumpCtx, stopPump = context.WithCancel(ctx)
			pump, err = backend.StartRuntimeEvents(pumpCtx, fixtureID, runtime)
			if err != nil {
				t.Fatal(err)
			}
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "agent_thought_chunk", "content": map[string]any{"type": "text", "text": "continued"}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "tool_call_update", "toolCallId": "fixture-read", "status": "completed", "content": []any{map[string]any{"type": "content", "content": map[string]any{"type": "text", "text": "fixture file contents"}}}}})
			inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "tool_call_update", "toolCallId": "fixture-agent", "status": "completed", "_meta": map[string]any{"cognition.ai/subagent_completed": map[string]any{"agentId": "fixture-agent", "success": true, "summary": "ran echo"}}}})
		}
		inject(map[string]any{"kind": "turnCompleted", "turnId": old.RuntimeTurnID, "result": map[string]any{"status": "done"}})
		for {
			var count int
			err := db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_settled_turns WHERE task_id=? AND turn_id=?`, fixtureID, old.RuntimeTurnID).Scan(&count)
			if err == nil && count == 1 {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("original turn did not settle: %v", err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		if mode == "late_reasoning" {
			var detail string
			if err := db.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, fixtureID).Scan(&detail); err != nil || strings.Count(detail, `"source_id":"fixture-read"`) != 1 || !strings.Contains(detail, `"output":"fixture file contents"`) || !strings.Contains(detail, `"kind":"fileRead"`) || strings.Count(detail, `"source_id":"fixture-child"`) != 1 || !strings.Contains(detail, `"output":"ran echo"`) {
				t.Fatalf("reattached Devin tool activity: %s %v", detail, err)
			}
			if !strings.Contains(detail, `"source_id":"acp-plan"`) || !strings.Contains(detail, `"tokens":124`) || !strings.Contains(detail, `"window":4096`) || !strings.Contains(detail, `"name":"fix"`) {
				t.Fatalf("reattached Devin notifications missing: %s", detail)
			}
			var decoded struct {
				Blocks []struct {
					Content struct {
						Data []struct {
							SourceID        string   `json:"source_id"`
							Kind            string   `json:"kind"`
							Complete        bool     `json:"complete"`
							Failed          bool     `json:"failed"`
							Output          string   `json:"output"`
							OutputTruncated bool     `json:"output_truncated"`
							ImageURLs       []string `json:"image_urls"`
						} `json:"data"`
					} `json:"content"`
				} `json:"transcript_blocks"`
			}
			if err := json.Unmarshal([]byte(detail), &decoded); err != nil {
				t.Fatal(err)
			}
			childComplete, longPreserved, imagePreserved := false, false, false
			for _, block := range decoded.Blocks {
				for _, item := range block.Content.Data {
					if item.SourceID == "fixture-child" && item.Kind == "command" && item.Complete && !item.Failed {
						childComplete = true
					}
					if item.SourceID == "fixture-long" && item.OutputTruncated && len([]rune(item.Output)) == 8000 {
						longPreserved = true
					}
					if item.SourceID == "fixture-image" && len(item.ImageURLs) == 1 && item.ImageURLs[0] == "https://example.invalid/fixture.png" {
						imagePreserved = true
					}
				}
			}
			if !childComplete {
				t.Fatal("subagent child did not settle after owner replacement")
			}
			if !longPreserved || !imagePreserved {
				t.Fatalf("tool output not preserved: truncated=%v image=%v", longPreserved, imagePreserved)
			}
		}
		// Restart the attachment before starting a successor: the old turn's
		// identity and finished activity must come from committed storage.
		stopPump()
		select {
		case exit := <-pump:
			if exit.Err != nil || exit.Terminated {
				t.Fatalf("pump stop: %+v", exit)
			}
		case <-ctx.Done():
			t.Fatal("pump did not stop")
		}
		backend.Unbind(fixtureID, runtime)
		if err := attachment.Close(); err != nil {
			t.Fatal(err)
		}
		attachment, err = manager.Reattach(ctx, fixtureID, hostRoot, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("reattach: %v", err)
		}
		defer attachment.Close()
		if err = backend.Bind(fixtureID, runtime, attachment); err != nil {
			t.Fatal(err)
		}
		pumpCtx, stopPump = context.WithCancel(ctx)
		pump, err = backend.StartRuntimeEvents(pumpCtx, fixtureID, runtime)
		if err != nil {
			t.Fatal(err)
		}
		const nextMessage = "00000000-0000-4000-8000-000000000044"
		command, _ := json.Marshal(map[string]any{"type": "promptWithConfiguration", "prompt": "next", "turnId": "00000000-0000-4000-8000-000000000043", "messageId": nextMessage, "configuration": map[string]any{"provider": "devin", "options": map[string]any{"mode": "ask", "model": "prompt-model"}}, "presentation": map[string]any{"content": "next"}})
		outcome, err := backend.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: command}, "")
		if err != nil || !strings.Contains(string(outcome), `"status":"ok"`) {
			t.Fatalf("successor prompt: %s %v", outcome, err)
		}
		if err = db.QueryRowContext(ctx, `SELECT submission_json FROM go_stable_submission_intents WHERE task_id=? AND message_id=?`, fixtureID, nextMessage).Scan(&saved); err != nil {
			t.Fatal(err)
		}
		var next storage.StableSubmission
		if err = json.Unmarshal([]byte(saved), &next); err != nil {
			t.Fatal(err)
		}
		inject(map[string]any{"kind": "turnStarted", "turnId": next.RuntimeTurnID, "deliveryId": next.DeliveryID})
		for {
			working, e := attachment.RecoveryWorkingTurnID(ctx)
			if e == nil && working == next.RuntimeTurnID {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("successor did not start: %q %v", working, e)
			}
			time.Sleep(10 * time.Millisecond)
		}
		// Session metadata attributed to a settled turn remains session-scoped
		// even after a successor starts.
		inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "usage_update", "used": 321, "size": 8192}})
		inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "available_commands_update", "availableCommands": []any{map[string]any{"name": "later", "description": "Late catalog"}}}})
		// Persist one newline, then replace the attachment before the second
		// newline and text arrive. The cursor and boundary must move together.
		inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "agent_thought_chunk", "content": map[string]any{"type": "text", "text": "\n"}}})
		for {
			var count int
			err := db.QueryRowContext(ctx, `SELECT newlines FROM go_stable_historical_reasoning_pending WHERE task_id=? AND turn_id=?`, fixtureID, old.RuntimeTurnID).Scan(&count)
			if err == nil && count == 1 {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("historical newline was not checkpointed: %d %v", count, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		var metadata string
		if err := db.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, fixtureID).Scan(&metadata); err != nil || !strings.Contains(metadata, `"tokens":321`) || !strings.Contains(metadata, `"window":8192`) || !strings.Contains(metadata, `"name":"later"`) {
			t.Fatalf("late session metadata not checkpointed: %s %v", metadata, err)
		}
		stopPump()
		select {
		case exit := <-pump:
			if exit.Err != nil || exit.Terminated {
				t.Fatalf("pump stop: %+v", exit)
			}
		case <-ctx.Done():
			t.Fatal("pump did not stop")
		}
		backend.Unbind(fixtureID, runtime)
		if err = attachment.Close(); err != nil {
			t.Fatal(err)
		}
		attachment, err = manager.Reattach(ctx, fixtureID, hostRoot, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("reattach pending newline: %v", err)
		}
		defer attachment.Close()
		if err = backend.Bind(fixtureID, runtime, attachment); err != nil {
			t.Fatal(err)
		}
		pumpCtx, stopPump = context.WithCancel(ctx)
		pump, err = backend.StartRuntimeEvents(pumpCtx, fixtureID, runtime)
		if err != nil {
			t.Fatal(err)
		}
		inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "agent_thought_chunk", "content": map[string]any{"type": "text", "text": "\n"}}})
		for {
			var count int
			err := db.QueryRowContext(ctx, `SELECT newlines FROM go_stable_historical_reasoning_pending WHERE task_id=? AND turn_id=?`, fixtureID, old.RuntimeTurnID).Scan(&count)
			if err == nil && count == 2 {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("second historical newline was not checkpointed: %d %v", count, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		sub, err := hub.Subscribe(transport.Admission{}, "")
		if err != nil {
			t.Fatal(err)
		}
		defer hub.Unsubscribe(sub)
		capable, err := hub.Subscribe(transport.Admission{HistoricalTranscriptInvalidation: true}, "")
		if err != nil {
			t.Fatal(err)
		}
		defer hub.Unsubscribe(capable)
		inject(map[string]any{"kind": "turnDelta", "turnId": old.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "agent_thought_chunk", "content": map[string]any{"type": "text", "text": " later"}}})
		for {
			select {
			case item := <-sub.Messages:
				if item.Event.Kind == "taskViewSnapshot" {
					if !strings.Contains(string(item.Event.Payload), expectedJSON) {
						t.Fatalf("historical snapshot: %s", item.Event.Payload)
					}
					goto observedLateReasoning
				}
			case <-ctx.Done():
				t.Fatal("late reasoning was not published")
			}
		}
	observedLateReasoning:
		for {
			select {
			case item := <-capable.Messages:
				if item.Event.Kind == "transcriptInvalidated" {
					if string(item.Event.Payload) != "null" {
						t.Fatalf("historical invalidation: %s", item.Event.Payload)
					}
					goto observedInvalidation
				}
			case <-ctx.Done():
				t.Fatal("late reasoning invalidation was not published")
			}
		}
	observedInvalidation:
		snapshot, err := live.Get(fixtureID)
		if err != nil || !strings.Contains(string(snapshot["transcript_blocks"]), expectedJSON) {
			t.Fatalf("late reasoning not in live session: %s %v", snapshot["transcript_blocks"], err)
		}
		working, err := attachment.RecoveryWorkingTurnID(ctx)
		if err != nil || working != next.RuntimeTurnID {
			t.Fatalf("late reasoning changed successor: %q %v", working, err)
		}
		stopPump()
		select {
		case exit := <-pump:
			if exit.Err != nil || exit.Terminated {
				t.Fatalf("pump stop: %+v", exit)
			}
		case <-ctx.Done():
			t.Fatal("pump did not stop")
		}
		backend.Unbind(fixtureID, runtime)
		if err := attachment.Close(); err != nil {
			t.Fatal(err)
		}
		freshLive, err := storage.LoadLiveSessions(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		freshManager := storage.NewStableRuntimeManager(freshLive, &runtimeipc.ControllerRegistry{})
		fresh, err := freshManager.Reattach(ctx, fixtureID, hostRoot, identity.Controller, runtimeipc.CurrentHello())
		if err != nil {
			t.Fatalf("fresh owner reattach: %v", err)
		}
		defer fresh.Close()
		page, err := fresh.Poll(ctx, 0, 20, 20000, func() (string, error) { return "00000000-0000-4000-8000-000000000046", nil })
		if err != nil || page.AckErr != nil {
			t.Fatalf("fresh owner replay: %+v %v", page, err)
		}
		restored, err := freshLive.Get(fixtureID)
		if err != nil || strings.Count(string(restored["transcript_blocks"]), expectedJSON) != 1 {
			t.Fatalf("late reasoning did not survive exactly once: %s %v", restored["transcript_blocks"], err)
		}
		readConn, err := db.Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		limit := uint32(100)
		window, err := storage.ReadTranscriptWindow(ctx, readConn, storage.TranscriptWindowRequest{SessionID: fixtureID, Target: storage.TranscriptWindowTarget{Kind: "turn", TurnID: &old.ProductTurnID}, MaxEntries: &limit})
		if err != nil || window == nil {
			t.Fatalf("historical transcript window: %v", err)
		}
		var reasoningID string
		var reasoningRevision uint64
		for _, entry := range window.Entries {
			if entry.Data.Kind == "activity" && entry.Data.Activity["kind"] == "reasoning" {
				reasoningID, _ = entry.Data.Activity["id"].(string)
				reasoningRevision = entry.Revision
			}
		}
		if reasoningID == "" {
			t.Fatal("historical reasoning missing from transcript index")
		}
		payload, err := storage.ReadTranscriptPayload(ctx, readConn, storage.TranscriptPayloadRequest{SessionID: fixtureID, EntryID: reasoningID, Field: "reasoning", ExpectedRevision: &reasoningRevision, Limit: 4096})
		_ = readConn.Close()
		if err != nil || payload == nil || payload.Stale || payload.Unavailable != nil || !payload.Complete || !strings.Contains(payload.Content, expectedJSON) {
			t.Fatalf("historical reasoning payload: %+v %v", payload, err)
		}
		var pendingCount int
		if err := db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_historical_reasoning_pending WHERE task_id=? AND turn_id=?`, fixtureID, old.RuntimeTurnID).Scan(&pendingCount); err != nil || pendingCount != 0 {
			t.Fatalf("consumed newline boundary remains: %d %v", pendingCount, err)
		}
		working, err = fresh.RecoveryWorkingTurnID(ctx)
		if err != nil || working != next.RuntimeTurnID {
			t.Fatalf("successor did not survive reattachment: %q %v", working, err)
		}
		return
	}
	inject(map[string]any{"kind": "configActivated", "revision": 1, "boundary": "immediate", "effective": map[string]any{"provider": "devin", "model": "prompt-model", "options": nil}})
	deadline = time.Now().Add(3 * time.Second)
	for {
		var verified int
		err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_config_intents WHERE task_id=? AND revision=1 AND resolved=1 AND activation_verified=1`, fixtureID).Scan(&verified)
		if err == nil && verified == 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("activation was not verified by background replay: %v", err)
		}
		time.Sleep(10 * time.Millisecond)
	}
	// The current stable host cannot steer. The daemon retains the exact
	// submission and tells the client the provider did not accept it.
	steerID := "00000000-0000-4000-8000-000000000034"
	steerRequest := "00000000-0000-4000-8000-000000000035"
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": steerRequest, "sessionId": fixtureID, "runtimeId": runtime, "command": map[string]any{"type": "steer", "prompt": "follow-up", "queuedMessage": map[string]any{"id": steerID, "content": "follow-up", "created_at": 12}}}); err != nil {
		t.Fatal(err)
	}
	steerResponse, steerEvent, stateChanged := false, false, false
	for !steerResponse || !steerEvent || !stateChanged {
		var item map[string]any
		if err = client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		switch item["type"] {
		case "taskStateChanged":
			stateChanged = true
		case "response":
			if item["requestId"] != steerRequest || item["outcome"].(map[string]any)["status"] != "ok" {
				t.Fatalf("steer response: %+v", item)
			}
			steerResponse = true
		case "event":
			event := item["event"].(map[string]any)
			if event["kind"] == "configActivated" || event["kind"] == "connected" {
				continue
			}
			if event["kind"] != "steerRejected" || event["payload"].(map[string]any)["submissionId"] != steerID {
				t.Fatalf("steer event: %+v", item)
			}
			steerEvent = true
		default:
			t.Fatalf("unexpected steer message: %+v", item)
		}
	}
	queuedSession, _, err := live.BeginSessionUpdate(ctx, fixtureID)
	if err != nil || !strings.Contains(string(queuedSession["queued_messages"]), steerID) {
		t.Fatalf("retained steer: %s %v", queuedSession["queued_messages"], err)
	}
	hidden, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer hidden.Close()
	_ = hidden.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err = hidden.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-token", "clientId": "00000000-0000-4000-8000-000000000025"}); err != nil {
		t.Fatal(err)
	}
	if err = hidden.ReadJSON(&hello); err != nil {
		t.Fatal(err)
	}
	if err = hidden.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000026", "sessionId": fixtureID, "runtimeId": runtime, "command": map[string]any{"type": "setTaskView", "detail": false, "generation": 1}}); err != nil {
		t.Fatal(err)
	}
	gotView, gotAck := false, false
	for !gotView || !gotAck {
		var item map[string]any
		if err = hidden.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		if item["type"] == "response" {
			if item["outcome"].(map[string]any)["status"] != "ok" {
				t.Fatalf("view response: %+v", item)
			}
			gotAck = true
		} else if item["type"] == "event" {
			event := item["event"].(map[string]any)
			if event["kind"] == "taskViewSnapshot" {
				view := event["payload"].(map[string]any)
				if view["detail"] != false || view["settle"] != false {
					t.Fatalf("hidden snapshot: %+v", view)
				}
				gotView = true
			}
		}
	}
	var submissionJSON string
	if err = db.QueryRowContext(ctx, `SELECT submission_json FROM go_stable_submission_intents WHERE task_id=? AND message_id=?`, fixtureID, message).Scan(&submissionJSON); err != nil {
		t.Fatal(err)
	}
	var submission storage.StableSubmission
	if err = json.Unmarshal([]byte(submissionJSON), &submission); err != nil {
		t.Fatal(err)
	}
	inject(map[string]any{"kind": "turnStarted", "turnId": submission.RuntimeTurnID, "deliveryId": submission.DeliveryID})
	if os.Getenv("GODDARD_REQUIRE_WORKING_TURNS") != "" {
		// A fresh hub has not observed turnStarted. It must recover working
		// state from the same host turn only after that event is committed.
		for {
			working, err := attachment.RecoveryWorkingTurn(ctx)
			if err == nil && working {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("working turn did not reach committed cursor: %v", err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		recoveredHub, err := transport.NewHub()
		if err != nil {
			t.Fatal(err)
		}
		recoveredBackend := &StableRuntimeBackend{Hub: recoveredHub, Sessions: live, AgentAskEnabled: func() bool { return true }}
		if err = recoveredBackend.Bind(fixtureID, runtime, attachment); err != nil {
			t.Fatal(err)
		}
		sub, err := recoveredHub.Subscribe(transport.Admission{}, "")
		if err != nil {
			t.Fatal(err)
		}
		defer recoveredHub.Unsubscribe(sub)
		askResult := make(chan error, 1)
		go func() {
			_, err := recoveredBackend.Handle(ctx, transport.Request{SessionID: fixtureID, Command: json.RawMessage(`{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q"}]}`)}, fixtureID)
			askResult <- err
		}()
		var askID string
		select {
		case event := <-sub.Messages:
			var payload struct {
				RequestID string `json:"requestId"`
			}
			if event.Event.Kind != "userInputRequested" || json.Unmarshal(event.Event.Payload, &payload) != nil || payload.RequestID == "" {
				t.Fatalf("recovered question: %+v", event)
			}
			askID = payload.RequestID
		case err := <-askResult:
			t.Fatalf("recovered ask ended early: %v", err)
		case <-ctx.Done():
			t.Fatal("recovered ask was not published")
		}
		answer, _ := json.Marshal(map[string]any{"type": "cancelUserInput", "requestId": askID})
		if _, err = recoveredBackend.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: answer}, ""); err != nil {
			t.Fatal(err)
		}
		select {
		case err := <-askResult:
			if err != nil {
				t.Fatal(err)
			}
		case <-ctx.Done():
			t.Fatal("recovered ask did not settle")
		}
	}
	inject(map[string]any{"kind": "turnDelta", "turnId": submission.RuntimeTurnID, "delta": map[string]any{"sessionUpdate": "agent_message_chunk", "content": map[string]any{"type": "text", "text": "hello from provider"}}})
	inject(map[string]any{"kind": "turnCompleted", "turnId": submission.RuntimeTurnID, "result": map[string]any{"status": "done"}})
	for {
		var status string
		if err = db.QueryRowContext(ctx, `SELECT status FROM sessions WHERE id=?`, fixtureID).Scan(&status); err != nil {
			t.Fatal(err)
		}
		if status == "idle" {
			break
		}
		if ctx.Err() != nil {
			t.Fatal("provider completion was not applied")
		}
		time.Sleep(10 * time.Millisecond)
	}
	for _, kind := range []string{"turnStarted", "textDelta", "turnFinished"} {
		var item map[string]any
		for {
			if err = client.ReadJSON(&item); err != nil {
				t.Fatal(err)
			}
			event := item["event"].(map[string]any)
			if event["kind"] == "connected" || event["kind"] == "configActivated" {
				continue
			}
			if event["kind"] != kind {
				t.Fatalf("expected %s: %+v", kind, item)
			}
			if kind == "textDelta" && event["payload"] != "hello from provider" {
				t.Fatalf("text: %+v", item)
			}
			if kind == "turnFinished" {
				completion := event["payload"].(map[string]any)
				if completion["success"] != true || completion["taskSnapshot"] != nil {
					t.Fatalf("completion: %+v", item)
				}
			}
			break
		}
	}
	var settled map[string]any
	for settled == nil {
		var item map[string]any
		if err = hidden.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		if item["type"] != "event" {
			t.Fatalf("unexpected hidden item: %+v", item)
		}
		event := item["event"].(map[string]any)
		if event["kind"] == "textDelta" {
			t.Fatal("hidden view received a text delta")
		}
		if event["kind"] == "turnFinished" {
			settled = event["payload"].(map[string]any)
		}
	}
	snapshot, ok := settled["taskSnapshot"].(map[string]any)
	if !ok || snapshot["status"] != "idle" {
		t.Fatalf("hidden settlement snapshot: %+v", settled)
	}
	foundReply := false
	for _, raw := range snapshot["messages"].([]any) {
		if message, ok := raw.(map[string]any); ok && message["content"] == "hello from provider" && message["streaming"] == false {
			foundReply = true
		}
	}
	if !foundReply {
		t.Fatalf("hidden snapshot missing completed reply: %+v", snapshot)
	}
	// An older show must not override the hidden interest. A newer one
	// receives a complete settled snapshot on this connection only.
	for _, view := range []struct {
		generation int
		detail     bool
	}{{0, true}, {2, true}} {
		requestID := "00000000-0000-4000-8000-000000000027"
		if view.generation == 2 {
			requestID = "00000000-0000-4000-8000-000000000028"
		}
		if err = hidden.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": runtime, "command": map[string]any{"type": "setTaskView", "detail": view.detail, "generation": view.generation}}); err != nil {
			t.Fatal(err)
		}
		ack, gotSnapshot := false, false
		for !ack || (view.generation == 2 && !gotSnapshot) {
			var item map[string]any
			if err = hidden.ReadJSON(&item); err != nil {
				t.Fatal(err)
			}
			switch item["type"] {
			case "response":
				if item["outcome"].(map[string]any)["status"] != "ok" {
					t.Fatalf("view response: %+v", item)
				}
				ack = true
			case "event":
				event := item["event"].(map[string]any)
				if event["kind"] != "taskViewSnapshot" || view.generation != 2 {
					t.Fatalf("stale view produced event: %+v", item)
				}
				payload := event["payload"].(map[string]any)
				if payload["detail"] != true || payload["settle"] != true || payload["session"].(map[string]any)["status"] != "idle" {
					t.Fatalf("full view: %+v", item)
				}
				gotSnapshot = true
			default:
				t.Fatalf("unexpected view reply: %+v", item)
			}
		}
	}
	waiter, err := attachment.OpenEventWaiter(ctx)
	if err != nil {
		t.Fatal(err)
	}
	waiting := make(chan error, 1)
	go func() { waiting <- waiter.Wait(ctx) }()
	if err = waiter.Close(); err != nil {
		t.Fatal(err)
	}
	select {
	case err = <-waiting:
		if err == nil {
			t.Fatal("closed waiter continued waiting")
		}
	case <-time.After(3 * time.Second):
		t.Fatal("closed waiter did not stop")
	}
	stopPump()
	select {
	case exit := <-pump:
		if exit.Err != nil || exit.Terminated {
			t.Fatalf("idle pump cancellation: %+v", exit)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("idle pump did not stop")
	}
	pump, err = backend.StartRuntimeEvents(ctx, fixtureID, runtime)
	if err != nil {
		t.Fatal(err)
	}
	inject(map[string]any{"kind": "terminated", "reason": map[string]any{"kind": "requested"}})
	var exited map[string]any
	if err = hidden.ReadJSON(&exited); err != nil || exited["event"].(map[string]any)["kind"] != "processExited" {
		t.Fatalf("process exit: %+v %v", exited, err)
	}
	if err = hidden.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000033", "sessionId": fixtureID, "runtimeId": runtime, "command": map[string]any{"type": "attachSession"}}); err != nil {
		t.Fatal(err)
	}
	if err = hidden.ReadJSON(&attached); err != nil {
		t.Fatal(err)
	}
	attachmentPayload = attached["outcome"].(map[string]any)["payload"].(map[string]any)
	if attachmentPayload["runtimeId"] != nil {
		t.Fatalf("attach saw retired runtime: %+v", attached)
	}
	select {
	case exit := <-pump:
		if exit.Err != nil || !exit.Terminated {
			t.Fatalf("termination pump result: %+v", exit)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("pump did not observe termination")
	}
	backend.Unbind(fixtureID, runtime)
	if err = hidden.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000029", "sessionId": fixtureID, "runtimeId": runtime, "command": map[string]any{"type": "setTaskView", "detail": false, "generation": 3}}); err != nil {
		t.Fatal(err)
	}
	var released map[string]any
	if err = hidden.ReadJSON(&released); err != nil || released["type"] != "response" || released["outcome"].(map[string]any)["status"] != "ok" {
		t.Fatalf("release: %+v %v", released, err)
	}
	if !hub.NeedsSettlementSnapshot(fixtureID) {
		t.Fatal("retired-runtime release was not recorded")
	}
	const successor = "00000000-0000-4000-8000-000000000030"
	if err = backend.Bind(fixtureID, successor, &successorViewFixture{stopFixture: stopFixture{task: fixtureID}}); err != nil {
		t.Fatal(err)
	}
	if err = hidden.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000031", "sessionId": fixtureID, "runtimeId": successor, "command": map[string]any{"type": "setTaskView", "detail": true, "generation": 2}}); err != nil {
		t.Fatal(err)
	}
	if err = hidden.ReadJSON(&released); err != nil || released["type"] != "response" || !hub.NeedsSettlementSnapshot(fixtureID) {
		t.Fatalf("stale reopen was not fenced: %+v %v", released, err)
	}
	var assistant string
	if err = db.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=? AND role='assistant' AND turn_id=?`, fixtureID, turn).Scan(&assistant); err != nil || assistant != "hello from provider" {
		t.Fatalf("provider transcript: %q %v", assistant, err)
	}
	var content, state, phase, receipt string
	if err = db.QueryRowContext(ctx, `SELECT m.content,i.state,i.phase,i.receipt_json FROM messages m JOIN go_stable_submission_intents i ON i.task_id=m.session_id AND i.message_id=m.id WHERE m.session_id=? AND m.id=?`, fixtureID, message).Scan(&content, &state, &phase, &receipt); err != nil || content != "human text" || state != "recorded" || phase != "attempting" || !strings.Contains(receipt, `"state":"providerAccepted"`) {
		t.Fatalf("saved prompt and intent: content=%q state=%s phase=%s err=%v", content, state, phase, err)
	}
}
