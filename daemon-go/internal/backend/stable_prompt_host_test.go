package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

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
	db := seedHydrationDB(t, root, true, false, false, false)
	defer db.Close()
	configuration := `{"type":"configuration","configuration":{"provider":"devin","options":{"mode":"ask"}},"auto_route":false}`
	if _, err = db.Exec(`UPDATE sessions SET provider='devin',task_configuration=? WHERE id=?`, configuration, fixtureID); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	manager := storage.NewStableRuntimeManager(live, &runtimeipc.ControllerRegistry{})
	const runtime = runtimeIDForFixture
	attachment, err := manager.Admit(ctx, fixtureID, runtime, hostRoot, identity.Controller, runtimeipc.CurrentHello(), storage.StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir()}, 10)
	if err != nil {
		t.Fatal(err)
	}
	defer attachment.Close()
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &StableStopBackend{Hub: hub, Sessions: live, Labels: storage.StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}}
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
	if _, err = backend.StartRuntimeEvents(pumpCtx, fixtureID, runtime); err == nil {
		t.Fatal("duplicate event pump was accepted")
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
