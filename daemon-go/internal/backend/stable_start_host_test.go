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

func TestStableStartWebSocketAdmitsAndSupervisesRustRuntime(t *testing.T) {
	for _, provider := range []string{"devin", "codex"} {
		t.Run(provider, func(t *testing.T) { testStableStartWebSocket(t, provider) })
	}
}

func testStableStartWebSocket(t *testing.T, provider string) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "private")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--root", root, "--namespace", "go-start-e2e", "--enable-fake-devin", "--enable-fake-codex", "--event-stdin")
	in, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	replies := bufio.NewReader(out)
	inject := func(event any) {
		t.Helper()
		payload, e := json.Marshal(map[string]any{"sessionId": "00000000-0000-4000-8000-000000000042", "event": event})
		if e != nil {
			t.Fatal(e)
		}
		if _, e = fmt.Fprintln(in, string(payload)); e != nil {
			t.Fatal(e)
		}
		line, e := replies.ReadString('\n')
		if e != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("fixture injection: %q %v", line, e)
		}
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
			if info, e := os.Lstat(s.path); e == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(s.info, info) {
				_ = os.Remove(s.path)
			}
		}
	}()
	deadline := time.Now().Add(15 * time.Second)
	for {
		endpoint, e := runtimeipc.ReadEndpoint(root)
		if e == nil {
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
		if time.Now().After(deadline) {
			t.Fatal("runtime fixture did not start")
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
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	configuration := `{"type":"configuration","configuration":{"provider":"` + provider + `","options":{"mode":"ask"}},"auto_route":false}`
	if _, err = db.Exec(`UPDATE sessions SET provider=?,task_configuration=? WHERE id=?`, provider, configuration, fixtureID); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	manager := storage.NewStableRuntimeManager(live, &runtimeipc.ControllerRegistry{})
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	exits := make(chan RuntimePumpExit, 1)
	backend := &StableRuntimeBackend{Hub: hub, Sessions: live, Start: &StableStartConfig{Manager: manager, Root: root, Credential: identity.Controller, Hello: runtimeipc.CurrentHello(), Context: ctx, OnExit: func(_, _ string, exit RuntimePumpExit) { exits <- exit }}}
	ingressErrors := make(chan error, 2)
	backend.Start.IngressBackend = backend
	backend.Start.OnIngressExit = func(_, _ string, err error) { ingressErrors <- err }
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: &HydrationBackend{Fallback: backend}}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Capabilities: transport.HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	client, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	_ = client.SetReadDeadline(time.Now().Add(10 * time.Second))
	if err = client.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-token", "clientId": "00000000-0000-4000-8000-000000000041"}); err != nil {
		t.Fatal(err)
	}
	var item map[string]any
	if err = client.ReadJSON(&item); err != nil {
		t.Fatal(err)
	}
	const runtime = "00000000-0000-4000-8000-000000000042"
	opts := map[string]any{"provider": provider, "binary": "/fixture/provider", "cwd": t.TempDir(), "mode": "ask", "computerUseEnabled": false}
	var observed []map[string]any
	send := func(id, runtimeID string, command map[string]any) map[string]any {
		t.Helper()
		if e := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": runtimeID, "command": command}); e != nil {
			t.Fatal(e)
		}
		for {
			var got map[string]any
			if e := client.ReadJSON(&got); e != nil {
				t.Fatal(e)
			}
			if got["type"] == "event" {
				observed = append(observed, got)
			}
			if got["type"] == "response" && got["requestId"] == id {
				return got
			}
		}
	}
	started := send("00000000-0000-4000-8000-000000000043", runtime, map[string]any{"type": "start", "options": opts})
	outcome := started["outcome"].(map[string]any)
	if outcome["status"] != "ok" || outcome["payload"].(map[string]any)["type"] != "started" {
		t.Fatalf("start: %+v", started)
	}
	backend.mu.Lock()
	startedOwner := backend.routes[fixtureID].owner.(*storage.ManagedStableAttachment)
	backend.mu.Unlock()
	if _, err := startedOwner.StartIngressService(ctx, runtime, func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage { return nil }); err == nil {
		t.Fatal("runtime start did not supervise ingress")
	}
	initial := send("00000000-0000-4000-8000-000000000091", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask"}})
	if payload, ok := initial["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != true {
		t.Fatalf("initial launch options: %+v", initial)
	}
	inject(map[string]any{"kind": "configActivated", "revision": 1, "boundary": "immediate", "effective": map[string]any{"provider": provider, "model": "effective-model", "effort": "high", "options": map[string]any{"codexThreadId": "thread-1"}}})
	for {
		var event map[string]any
		if err = client.ReadJSON(&event); err != nil {
			t.Fatal(err)
		}
		if event["type"] == "event" && event["event"].(map[string]any)["kind"] == "configActivated" {
			payload := event["event"].(map[string]any)["payload"].(map[string]any)
			if payload["provider"] != provider || payload["model"] != "effective-model" || payload["revision"] != float64(1) {
				t.Fatalf("activation: %+v", event)
			}
			break
		}
	}
	confirmed := send("00000000-0000-4000-8000-000000000092", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask"}})
	if payload, ok := confirmed["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["type"] != "optionsApplied" || payload["applied"] != true {
		t.Fatalf("confirmed options: %+v", confirmed)
	}
	observed = nil
	completed := make(chan map[string]any, 1)
	go func() {
		completed <- send("00000000-0000-4000-8000-000000000093", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask", "model": "changed-model"}})
	}()
	select {
	case result := <-completed:
		if payload, ok := result["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != true {
			t.Fatalf("accepted options: %+v", result)
		}
	case <-ctx.Done():
		t.Fatal("accepted settings did not return before activation")
	}
	repeated := send("00000000-0000-4000-8000-000000000095", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask", "model": "changed-model"}})
	if payload, ok := repeated["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != true {
		t.Fatalf("repeated accepted options: %+v", repeated)
	}
	var configIntents int
	deadline = time.Now().Add(3 * time.Second)
	for {
		err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_config_intents WHERE task_id=? AND revision=2 AND resolved=0 AND json_extract(receipt_json,'$.disposition.state')='providerAccepted'`, fixtureID).Scan(&configIntents)
		if err == nil && configIntents == 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("configuration intent: %d %v", configIntents, err)
		}
		time.Sleep(10 * time.Millisecond)
	}
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_config_intents WHERE task_id=?`, fixtureID).Scan(&configIntents); err != nil || configIntents != 1 {
		t.Fatalf("repeated options dispatched another command: %d %v", configIntents, err)
	}
	var activation, selectedModel string
	if err = db.QueryRowContext(ctx, `SELECT config_activation,COALESCE(model,'') FROM sessions WHERE id=?`, fixtureID).Scan(&activation, &selectedModel); err != nil || activation != `{"generation":1,"revision":1}` || selectedModel != "" {
		t.Fatalf("activation persistence: %q model=%q err=%v", activation, selectedModel, err)
	}
	unsupported := send("00000000-0000-4000-8000-000000000096", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask", "model": "changed-model", "serviceTier": "fast"}})
	if payload, ok := unsupported["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != false {
		t.Fatalf("unsupported options: %+v", unsupported)
	}
	go func() {
		completed <- send("00000000-0000-4000-8000-000000000097", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask", "model": "changed-model"}})
	}()
	select {
	case result := <-completed:
		t.Fatalf("failed options did not invalidate cached settings: %+v", result)
	case <-time.After(100 * time.Millisecond):
	}
	{
		inject(map[string]any{"kind": "configActivated", "revision": 2, "boundary": "immediate", "effective": map[string]any{"provider": provider, "model": "changed-model", "effort": "high", "options": map[string]any{"codexThreadId": "thread-1"}}})
		select {
		case result := <-completed:
			if payload, ok := result["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != true {
				t.Fatalf("activated options: %+v", result)
			}
		case <-ctx.Done():
			t.Fatal("invalidated settings did not observe activation")
		}
		sawActivation := false
		for _, item := range observed {
			event, _ := item["event"].(map[string]any)
			if event["kind"] == "configActivated" {
				sawActivation = true
			}
		}
		for !sawActivation {
			var item map[string]any
			if err = client.ReadJSON(&item); err != nil {
				t.Fatal(err)
			}
			if item["type"] == "event" {
				event, _ := item["event"].(map[string]any)
				sawActivation = event["kind"] == "configActivated"
			}
		}
		confirmed = send("00000000-0000-4000-8000-000000000094", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask", "model": "changed-model"}})
		if payload, ok := confirmed["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != true {
			t.Fatalf("activated options: %+v", confirmed)
		}
		if err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_config_intents WHERE task_id=? AND revision=2 AND resolved=1 AND activation_verified=1`, fixtureID).Scan(&configIntents); err != nil || configIntents != 1 {
			t.Fatalf("resolved configuration intent: %d %v", configIntents, err)
		}
	}
	var hostSession string
	if err = db.QueryRowContext(ctx, `SELECT runtime_session_id FROM stable_runtime_links WHERE session_id=?`, fixtureID).Scan(&hostSession); err != nil || hostSession != runtime {
		t.Fatalf("admission: %q %v", hostSession, err)
	}
	// A rejected replacement must not retire the current event route.
	opts["computerUseEnabled"] = true
	rejected := send("00000000-0000-4000-8000-000000000044", "00000000-0000-4000-8000-000000000045", map[string]any{"type": "start", "options": opts})
	if rejected["outcome"].(map[string]any)["status"] != "error" {
		t.Fatalf("unsupported start: %+v", rejected)
	}
	attached := send("00000000-0000-4000-8000-000000000046", "00000000-0000-0000-0000-000000000000", map[string]any{"type": "attachSession"})
	if attached["outcome"].(map[string]any)["payload"].(map[string]any)["runtimeId"] != runtime {
		t.Fatalf("failed start retired runtime: %+v", attached)
	}
	approvalID, option, denied := "approval-1", "allow", "deny"
	var approvalSubject any = map[string]any{"toolCall": map[string]any{"toolCallId": "tool-1", "title": "Run command"}, "options": []any{map[string]any{"optionId": "allow", "name": "Allow", "kind": "allow_once"}, map[string]any{"optionId": "deny", "name": "Deny", "kind": "reject_once"}}}
	if provider == "codex" {
		approvalID, option, denied = "42", "accept", "decline"
		approvalSubject = map[string]any{"id": 42, "method": "item/commandExecution/requestApproval", "params": map[string]any{"command": "git status"}}
	}
	inject(map[string]any{"kind": "requestOpened", "requestId": approvalID, "class": "approval", "subject": approvalSubject, "deadlineMs": nil})
	for {
		var event map[string]any
		if err = client.ReadJSON(&event); err != nil {
			t.Fatal(err)
		}
		if event["type"] == "event" && event["event"].(map[string]any)["kind"] == "permission" {
			payload := event["event"].(map[string]any)["payload"].(map[string]any)
			if payload["requestId"] != approvalID {
				t.Fatalf("approval identity: %+v", event)
			}
			if provider == "codex" {
				first := payload["options"].([]any)[0].(map[string]any)
				if payload["title"] != "Command approval" || first["id"] != "accept" || first["labelI18n"].(map[string]any)["key"] != "permission.allow_once" {
					t.Fatalf("Codex approval: %+v", event)
				}
			}
			break
		}
	}
	var savedStatus string
	if err = db.QueryRowContext(ctx, `SELECT status FROM sessions WHERE id=?`, fixtureID).Scan(&savedStatus); err != nil || savedStatus != "waiting" {
		t.Fatalf("permission checkpoint: %q %v", savedStatus, err)
	}
	// Simulate daemon shutdown while leaving the Rust host and provider alive.
	backend.mu.Lock()
	previous := backend.routes[fixtureID].owner.(*storage.ManagedStableAttachment)
	backend.mu.Unlock()
	backend.Unbind(fixtureID, runtime)
	select {
	case exit := <-exits:
		if exit.Err != nil || exit.Terminated {
			t.Fatalf("old pump exit: %+v", exit)
		}
	case <-ctx.Done():
		t.Fatal("old pump did not stop")
	}
	if err = previous.Close(); err != nil {
		t.Fatal(err)
	}
	live2, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	registry2 := &runtimeipc.ControllerRegistry{}
	backend.Sessions = live2
	backend.Start.Manager = storage.NewStableRuntimeManager(live2, registry2)
	opts["computerUseEnabled"] = false
	opts["mode"] = "fullAccess"
	const nextRuntime = "00000000-0000-4000-8000-000000000048"
	mismatch := send("00000000-0000-4000-8000-000000000049", nextRuntime, map[string]any{"type": "start", "options": opts})
	if mismatch["outcome"].(map[string]any)["status"] != "error" {
		t.Fatalf("mismatched policy attached: %+v", mismatch)
	}
	opts["mode"] = "ask"
	observed = nil
	restarted := send("00000000-0000-4000-8000-000000000050", nextRuntime, map[string]any{"type": "start", "options": opts})
	if restarted["outcome"].(map[string]any)["status"] != "ok" {
		t.Fatalf("reattach start: %+v", restarted)
	}
	restored := false
	for _, event := range observed {
		if event["event"].(map[string]any)["kind"] == "permission" {
			restored = true
		}
	}
	for !restored {
		var event map[string]any
		if err = client.ReadJSON(&event); err != nil {
			t.Fatal(err)
		}
		if event["type"] == "event" && event["event"].(map[string]any)["kind"] == "permission" {
			restored = true
		}
	}
	answer := send("00000000-0000-4000-8000-000000000052", nextRuntime, map[string]any{"type": "respond", "requestId": approvalID, "optionId": option})
	if answer["outcome"].(map[string]any)["status"] != "ok" {
		t.Fatalf("approval answer: %+v", answer)
	}
	again := send("00000000-0000-4000-8000-000000000053", nextRuntime, map[string]any{"type": "respond", "requestId": approvalID, "optionId": denied})
	if again["outcome"].(map[string]any)["status"] != "error" {
		t.Fatalf("duplicate answer accepted: %+v", again)
	}
	inject(map[string]any{"kind": "requestAnswered", "requestId": approvalID})
	inject(map[string]any{"kind": "requestOpened", "requestId": "generic-approval", "class": "approval", "subject": map[string]any{"title": "Continue?", "detail": "Generic request", "options": []any{map[string]any{"id": "proceed", "label": "Proceed"}}}, "deadlineMs": nil})
	for {
		var event map[string]any
		if err = client.ReadJSON(&event); err != nil {
			t.Fatal(err)
		}
		if event["type"] != "event" {
			continue
		}
		projected := event["event"].(map[string]any)
		if projected["kind"] == "permission" {
			payload := projected["payload"].(map[string]any)
			if payload["requestId"] == "generic-approval" {
				options := payload["options"].([]any)
				if payload["title"] != "Continue?" || len(options) != 1 || options[0].(map[string]any)["id"] != "proceed" {
					t.Fatalf("generic approval: %+v", event)
				}
				break
			}
		}
	}
	genericAnswer := send("00000000-0000-4000-8000-000000000091", nextRuntime, map[string]any{"type": "respond", "requestId": "generic-approval", "optionId": "proceed"})
	if genericAnswer["outcome"].(map[string]any)["status"] != "ok" {
		t.Fatalf("generic approval answer: %+v", genericAnswer)
	}
	inject(map[string]any{"kind": "requestAnswered", "requestId": "generic-approval"})
	var autoSubject any = map[string]any{"toolCall": map[string]any{"toolCallId": "tool-auto", "title": "Read task", "kind": "execute", "rawInput": map[string]any{"command": "goddard-agent read task"}}, "options": []any{map[string]any{"optionId": "once", "name": "Allow", "kind": "allow_once"}}}
	if provider == "codex" {
		autoSubject = map[string]any{"id": 44, "method": "item/commandExecution/requestApproval", "params": map[string]any{"command": "goddard-agent read task"}}
	}
	inject(map[string]any{"kind": "requestOpened", "requestId": "auto-1", "class": "approval", "subject": autoSubject, "deadlineMs": nil})
	if provider == "devin" {
		inject(map[string]any{"kind": "requestOpened", "requestId": "tool-unknown", "class": "tool", "subject": map[string]any{}, "deadlineMs": nil})
	}
	var inputSubject any = map[string]any{"requestedSchema": map[string]any{"properties": map[string]any{"count": map[string]any{"type": "integer", "title": "Count"}}}}
	if provider == "codex" {
		inputSubject = map[string]any{"id": 43, "method": "item/tool/requestUserInput", "params": map[string]any{"questions": []any{map[string]any{"id": "count", "header": "Count", "question": "How many?"}}}}
	}
	inject(map[string]any{"kind": "requestOpened", "requestId": "input-1", "class": "input", "subject": inputSubject, "deadlineMs": nil})
	toolError := false
	for {
		var event map[string]any
		if err = client.ReadJSON(&event); err != nil {
			t.Fatal(err)
		}
		if event["type"] == "event" {
			projected := event["event"].(map[string]any)
			if projected["kind"] == "error" && projected["payload"] == "provider tool is waiting for the unqualified product bridge" {
				toolError = true
			}
			if projected["kind"] == "permission" && projected["payload"].(map[string]any)["requestId"] == "auto-1" {
				t.Fatalf("read-only approval was presented to user: %+v", event)
			}
			if projected["kind"] == "userInputRequested" {
				break
			}
		}
	}
	if provider == "devin" && !toolError {
		t.Fatal("unsupported Devin tool did not report the bridge error")
	}
	autoController, err := registry2.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	assertAccepted := func(id string) {
		t.Helper()
		checkStream, err := autoController.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		request, err := checkStream.PendingRequest(ctx, autoController.Grant().Epoch, runtimeipc.SessionRef{SessionID: runtime, Generation: 1}, id)
		_ = checkStream.Close()
		if err != nil || request == nil {
			t.Fatalf("automatic approval snapshot: %+v %v", request, err)
		}
		var answerState struct {
			State string `json:"state"`
		}
		if err := json.Unmarshal(request.Answer, &answerState); err != nil || answerState.State != "accepted" {
			t.Fatalf("automatic approval was not delivered: %s %v", request.Answer, err)
		}
	}
	assertAccepted("auto-1")
	if provider == "codex" {
		// A read in the explanation must never let an archive bypass the user.
		open := func(id string, params map[string]any) {
			subject := map[string]any{"id": id, "method": "item/commandExecution/requestApproval", "params": params}
			inject(map[string]any{"kind": "requestOpened", "requestId": id, "class": "approval", "subject": subject, "deadlineMs": nil})
		}
		open("read-1", map[string]any{"command": "goddard-agent history search --text 'earlier work'"})
		open("write-1", map[string]any{"command": "goddard-agent archive task", "reason": "goddard-agent read task"})
		for {
			var event map[string]any
			if err := client.ReadJSON(&event); err != nil {
				t.Fatal(err)
			}
			if event["type"] != "event" {
				continue
			}
			projected := event["event"].(map[string]any)
			if projected["kind"] != "permission" {
				continue
			}
			if projected["payload"].(map[string]any)["requestId"] != "write-1" {
				t.Fatalf("unexpected permission: %+v", projected)
			}
			break
		}
		assertAccepted("read-1")
		decline := send("00000000-0000-4000-8000-000000000123", nextRuntime, map[string]any{"type": "respond", "requestId": "write-1", "optionId": "decline"})
		if decline["outcome"].(map[string]any)["status"] != "ok" {
			t.Fatalf("archive decline: %+v", decline)
		}
		inject(map[string]any{"kind": "requestAnswered", "requestId": "write-1"})
	}
	input := send("00000000-0000-4000-8000-000000000054", nextRuntime, map[string]any{"type": "respondUserInput", "requestId": "input-1", "answers": []any{map[string]any{"questionId": "count", "answers": []string{"42"}}}})
	if input["outcome"].(map[string]any)["status"] != "ok" {
		t.Fatalf("input answer: %+v", input)
	}
	inject(map[string]any{"kind": "requestAnswered", "requestId": "input-1"})
	if provider == "devin" {
		inject(map[string]any{"kind": "requestOpened", "requestId": "empty-input", "class": "input", "subject": map[string]any{"requestedSchema": map[string]any{"type": "object", "properties": map[string]any{}}}, "deadlineMs": nil})
		for {
			var event map[string]any
			if err = client.ReadJSON(&event); err != nil {
				t.Fatal(err)
			}
			if event["type"] != "event" {
				continue
			}
			projected := event["event"].(map[string]any)
			if projected["kind"] == "userInputRequested" {
				payload := projected["payload"].(map[string]any)
				if payload["requestId"] == "empty-input" {
					if questions, ok := payload["questions"].([]any); !ok || len(questions) != 0 {
						t.Fatalf("empty input: %+v", event)
					}
					break
				}
			}
		}
		emptyAnswer := send("00000000-0000-4000-8000-000000000055", nextRuntime, map[string]any{"type": "respondUserInput", "requestId": "empty-input", "answers": []any{}})
		if emptyAnswer["outcome"].(map[string]any)["status"] != "ok" {
			t.Fatalf("empty input answer: %+v", emptyAnswer)
		}
		inject(map[string]any{"kind": "requestAnswered", "requestId": "empty-input"})
	}
	if provider == "codex" {
		const hostTurn = "00000000-0000-4000-8000-000000000056"
		native := func(method string, params map[string]any) {
			params["threadId"] = "thread-1"
			inject(map[string]any{"kind": "turnDelta", "turnId": hostTurn, "delta": map[string]any{"method": method, "params": params}})
		}
		native("turn/started", map[string]any{"turn": map[string]any{"id": "native-turn"}})
		inject(map[string]any{"kind": "turnStarted", "turnId": hostTurn, "deliveryId": "00000000-0000-4000-8000-000000000057"})
		native("turn/plan/updated", map[string]any{"turnId": "native-turn", "plan": []any{}})
		native("item/reasoning/summaryPartAdded", map[string]any{"turnId": "native-turn", "itemId": "reason"})
		native("serverRequest/resolved", map[string]any{"requestId": 43})
		native("thread/name/updated", map[string]any{"threadName": "Provider title"})
		native("thread/goal/updated", map[string]any{"goal": map[string]any{"objective": "Finish task", "status": "active", "tokenBudget": 500}})
		native("account/rateLimits/updated", map[string]any{"rateLimits": map[string]any{"planType": "plus", "primary": map[string]any{"usedPercent": 37.5, "windowDurationMins": 300, "resetsAt": 12345}}})
		native("error", map[string]any{"turnId": "native-turn", "error": map[string]any{"message": "retry 1", "additionalDetails": "disconnected"}, "willRetry": true})
		native("error", map[string]any{"turnId": "native-turn", "error": map[string]any{"message": "retry 2", "additionalDetails": "disconnected"}, "willRetry": true})
		native("warning", map[string]any{"message": "Transport fallback"})
		native("thread/tokenUsage/updated", map[string]any{"tokenUsage": map[string]any{"last": map[string]any{"totalTokens": 321}}})
		native("thread/tokenUsage/updated", map[string]any{"tokenUsage": map[string]any{"modelContextWindow": 4096}})
		tool := map[string]any{"id": "mcp-1", "type": "mcpToolCall", "server": "desktop", "tool": "js", "arguments": map[string]any{"title": "List apps", "code": "list()"}}
		native("item/started", map[string]any{"turnId": "native-turn", "item": tool})
		tool["result"] = map[string]any{"content": []any{map[string]any{"type": "text", "text": "one app"}}}
		native("item/completed", map[string]any{"turnId": "native-turn", "item": tool})
		command := map[string]any{"id": "command-1", "type": "commandExecution", "command": "pwd", "cwd": "/tmp", "status": "inProgress", "commandActions": []any{map[string]any{"type": "listFiles", "path": "/tmp"}}}
		native("item/started", map[string]any{"turnId": "native-turn", "item": command})
		native("item/commandExecution/outputDelta", map[string]any{"turnId": "native-turn", "itemId": "command-1", "delta": "/tmp\n"})
		command["status"], command["aggregatedOutput"], command["exitCode"] = "completed", "/tmp\n", 0
		native("item/completed", map[string]any{"turnId": "native-turn", "item": command})
		fileChange := map[string]any{"id": "patch-1", "type": "fileChange", "status": "inProgress", "changes": []any{map[string]any{"path": "src/app.rs", "kind": map[string]any{"type": "update"}, "diff": "@@ -1 +1 @@\n-old\n+new"}}}
		native("item/started", map[string]any{"turnId": "native-turn", "item": fileChange})
		fileChange["status"] = "completed"
		native("item/completed", map[string]any{"turnId": "native-turn", "item": fileChange})
		patchCommand := map[string]any{"id": "patch-command", "type": "commandExecution", "command": "apply_patch <<'PATCH'\n*** Begin Patch\n*** Update File: src/a.go\n@@\n-old\n+new\n*** End Patch\nPATCH", "cwd": "/tmp", "status": "inProgress"}
		native("item/started", map[string]any{"turnId": "native-turn", "item": patchCommand})
		patchCommand["status"] = "completed"
		patchCommand["aggregatedOutput"] = `{"stdout":"patched"}`
		native("item/completed", map[string]any{"turnId": "native-turn", "item": patchCommand})
		search := map[string]any{"id": "search-1", "type": "webSearch", "action": map[string]any{"type": "search", "query": "cats"}}
		native("item/started", map[string]any{"turnId": "native-turn", "item": search})
		search["results"] = []any{map[string]any{"ref_id": "r1", "url": "https://example.test/cats"}}
		native("item/completed", map[string]any{"turnId": "native-turn", "item": search})
		native("item/agentMessage/delta", map[string]any{"turnId": "native-turn", "itemId": "a", "delta": "alpha"})
		native("item/agentMessage/delta", map[string]any{"turnId": "native-turn", "itemId": "b", "delta": "beta \ue200ci"})
		native("item/agentMessage/delta", map[string]any{"turnId": "native-turn", "itemId": "b", "delta": "te\ue202r1\ue201"})
		native("item/reasoning/textDelta", map[string]any{"turnId": "native-turn", "itemId": "r", "contentIndex": 0, "delta": "first"})
		native("item/reasoning/textDelta", map[string]any{"turnId": "native-turn", "itemId": "r", "contentIndex": 1, "delta": "second"})
		native("error", map[string]any{"message": "stream closed", "willRetry": false})
		inject(map[string]any{"kind": "turnCompleted", "turnId": hostTurn, "result": map[string]any{"status": "done"}})
		var textParts, reasoningParts []string
		starts := 0
		usages := 0
		activities := 0
		commands, background, changes, patches, patchBackground, searches, titles, planUsage, goals, retries, warnings, errorsSeen := 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
		for {
			var event map[string]any
			if err = client.ReadJSON(&event); err != nil {
				t.Fatal(err)
			}
			if event["type"] != "event" {
				continue
			}
			wire := event["event"].(map[string]any)
			switch wire["kind"] {
			case "turnStarted":
				starts++
			case "usageUpdated":
				usages++
				payload := wire["payload"].(map[string]any)
				if (usages == 1 && (payload["contextTokens"] != float64(321) || payload["contextWindow"] != nil)) || (usages == 2 && (payload["contextTokens"] != nil || payload["contextWindow"] != float64(4096))) {
					t.Fatalf("usage update: %+v", wire)
				}
			case "autoTitleUpdated":
				titles++
				if wire["payload"] != "Provider title" {
					t.Fatalf("provider title: %+v", wire)
				}
			case "goalUpdated":
				goals++
				payload := wire["payload"].(map[string]any)
				if payload["objective"] != "Finish task" || payload["status"] != "active" || payload["tokenBudget"] != float64(500) {
					t.Fatalf("provider goal: %+v", wire)
				}
			case "error":
				errorsSeen++
				if wire["payload"] != "stream closed" {
					t.Fatalf("terminal error: %+v", wire)
				}
			case "planUsageUpdated":
				planUsage++
				payload := wire["payload"].(map[string]any)
				windows := payload["windows"].([]any)
				window := windows[0].(map[string]any)
				if payload["planLabel"] != "Plus" || len(windows) != 1 || window["label"] != "5-hour limit" || window["percent"] != 37.5 || window["resetsAt"] != float64(12345) {
					t.Fatalf("plan usage: %+v", wire)
				}
			case "richActivity":
				payload := wire["payload"].(map[string]any)
				if payload["source_id"] == "mcp-1" {
					activities++
					if payload["title"] != "List apps" || payload["tool_name"] != "js" || payload["mcp_server"] != "desktop" || payload["complete"] != (activities == 2) || (activities == 2 && payload["output"] != "one app") {
						t.Fatalf("MCP activity: %+v", wire)
					}
				} else if payload["source_id"] == "command-1" {
					commands++
					if payload["kind"] != "fileList" || payload["title"] != "List files" || payload["display_target"] != "/tmp" || payload["complete"] != (commands == 2) || (commands == 2 && payload["output"] != "/tmp\n\nExit code: 0") {
						t.Fatalf("command activity: %+v", wire)
					}
				} else if payload["source_id"] == "patch-1" {
					changes++
					files := payload["file_changes"].([]any)
					file := files[0].(map[string]any)
					if payload["kind"] != "fileChange" || payload["complete"] != (changes == 2) || len(files) != 1 || file["path"] != "src/app.rs" || file["additions"] != float64(1) || file["deletions"] != float64(1) {
						t.Fatalf("file change: %+v", wire)
					}
				} else if payload["source_id"] == "patch-command" {
					patches++
					files := payload["file_changes"].([]any)
					file := files[0].(map[string]any)
					if payload["kind"] != "fileChange" || payload["complete"] != (patches == 2) || (patches == 2 && payload["output"] != "patched") || len(files) != 1 || file["path"] != "src/a.go" || file["diff"] != "@@\n-old\n+new\n" {
						t.Fatalf("patch command: %+v", wire)
					}
				} else if payload["source_id"] == "search-1" {
					searches++
					if payload["kind"] != "search" || payload["title"] != "Search for cats" || payload["display_target"] != "cats" || payload["complete"] != (searches == 2) {
						t.Fatalf("search activity: %+v", wire)
					}
				} else if payload["source_id"] == "codex-retry:native-turn" {
					retries++
					if payload["complete"] != false || payload["detail"] != fmt.Sprintf("retry %d: disconnected", retries) {
						t.Fatalf("retry activity: %+v", wire)
					}
				} else if payload["source_id"] == "codex-warning:thread-1" {
					warnings++
					if payload["title"] != "Transport fallback" || payload["complete"] != true {
						t.Fatalf("warning activity: %+v", wire)
					}
				} else {
					t.Fatalf("unexpected activity: %+v", wire)
				}
			case "backgroundWork":
				payload := wire["payload"].(map[string]any)
				if payload["key"].(map[string]any)["providerId"] == "patch-command" {
					patchBackground++
					if payload["type"] != "upsert" || (patchBackground == 2 && payload["output"] != `{"stdout":"patched"}`) {
						t.Fatalf("patch work: %+v", wire)
					}
					continue
				}
				background++
				if background == 2 && (payload["type"] != "outputDelta" || payload["delta"] != "/tmp\n") {
					t.Fatalf("command output: %+v", wire)
				}
				if background != 2 && payload["type"] != "upsert" {
					t.Fatalf("command work: %+v", wire)
				}
			case "textDelta":
				textParts = append(textParts, wire["payload"].(string))
			case "reasoningDelta":
				reasoningParts = append(reasoningParts, wire["payload"].(string))
			case "turnFinished":
				if starts != 1 || usages != 2 || activities != 2 || commands != 2 || changes != 2 || patches != 2 || patchBackground != 2 || background != 3 || searches != 2 || titles != 1 || planUsage != 1 || goals != 1 || retries != 2 || warnings != 1 || errorsSeen != 1 || strings.Join(textParts, "") != "alpha\n\nbeta [1](https://example.test/cats)" || strings.Join(reasoningParts, "") != "first\n\nsecond" {
					t.Fatalf("native stream: starts=%d usages=%d activities=%d commands=%d changes=%d patches=%d patchBackground=%d background=%d searches=%d text=%q reasoning=%q", starts, usages, activities, commands, changes, patches, patchBackground, background, searches, textParts, reasoningParts)
				}
				var count int
				var title string
				if err = db.QueryRowContext(ctx, `SELECT title FROM sessions WHERE id=?`, fixtureID).Scan(&title); err != nil || title != "Task" {
					t.Fatalf("explicit title changed: %q %v", title, err)
				}
				if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND content=?`, fixtureID, "alpha\n\nbeta [1](https://example.test/cats)").Scan(&count); err != nil || count != 1 {
					t.Fatalf("native transcript: count=%d err=%v", count, err)
				}
				var tokens, window int
				if err = db.QueryRowContext(ctx, `SELECT json_extract(data,'$.context_usage.tokens'),json_extract(data,'$.context_usage.window') FROM session_details WHERE session_id=?`, fixtureID).Scan(&tokens, &window); err != nil || tokens != 321 || window != 4096 {
					t.Fatalf("native context usage: tokens=%d window=%d err=%v", tokens, window, err)
				}
				var goal string
				if err = db.QueryRowContext(ctx, `SELECT json_extract(data,'$.thread_goal.objective') FROM session_details WHERE session_id=?`, fixtureID).Scan(&goal); err != nil || goal != "Finish task" {
					t.Fatalf("persisted goal: %q %v", goal, err)
				}
				var detail string
				if err = db.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, fixtureID).Scan(&detail); err != nil || strings.Count(detail, `"source_id":"mcp-1"`) != 1 || !strings.Contains(detail, `"output":"one app"`) {
					t.Fatalf("persisted MCP activity: %s err=%v", detail, err)
				}
				if strings.Count(detail, `"source_id":"command-1"`) != 1 || !strings.Contains(detail, `"output":"/tmp\n\nExit code: 0"`) {
					t.Fatalf("persisted command activity: %s", detail)
				}
				if strings.Count(detail, `"source_id":"patch-1"`) != 1 || !strings.Contains(detail, `"path":"src/app.rs"`) {
					t.Fatalf("persisted file change: %s", detail)
				}
				if strings.Count(detail, `"source_id":"patch-command"`) != 1 || !strings.Contains(detail, `"path":"src/a.go"`) || !strings.Contains(detail, `"output":"patched"`) {
					t.Fatalf("persisted patch command: %s", detail)
				}
				if strings.Count(detail, `"source_id":"search-1"`) != 1 {
					t.Fatalf("persisted search activity: %s", detail)
				}
				if strings.Count(detail, `"source_id":"codex-retry:native-turn"`) != 1 || !strings.Contains(detail, `"detail":"retry 2: disconnected"`) {
					t.Fatalf("persisted retry activity: %s", detail)
				}
				if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND content=?`, fixtureID, "stream closed").Scan(&count); err != nil || count != 1 {
					t.Fatalf("persisted terminal error: count=%d %v", count, err)
				}
				goto codexFinished
			}
		}
	codexFinished:
	}

	if err = db.QueryRowContext(ctx, `SELECT runtime_session_id FROM stable_runtime_links WHERE session_id=?`, fixtureID).Scan(&hostSession); err != nil || hostSession != runtime {
		t.Fatalf("replaced surviving host: %q %v", hostSession, err)
	}
	controller, err := registry2.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	stream, err := controller.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	receipt, err := stream.Command(ctx, nextRuntime)
	_ = stream.Close()
	if err != nil || receipt != nil {
		t.Fatalf("reattach created a second admission: %+v %v", receipt, err)
	}
	attached = send("00000000-0000-4000-8000-000000000051", runtime, map[string]any{"type": "attachSession"})
	if attached["outcome"].(map[string]any)["payload"].(map[string]any)["runtimeId"] != nextRuntime {
		t.Fatalf("reattached daemon runtime: %+v", attached)
	}
	inject(map[string]any{"kind": "terminated", "reason": map[string]any{"kind": "requested"}})
	select {
	case exit := <-exits:
		if exit.Err != nil || !exit.Terminated {
			t.Fatalf("pump exit: %+v", exit)
		}
	case <-ctx.Done():
		t.Fatal("pump did not retire runtime")
	}
	attached = send("00000000-0000-4000-8000-000000000047", nextRuntime, map[string]any{"type": "attachSession"})
	if attached["outcome"].(map[string]any)["payload"].(map[string]any)["runtimeId"] != nil {
		t.Fatalf("terminated runtime retained: %+v", attached)
	}
	select {
	case err := <-ingressErrors:
		t.Fatalf("unexpected ingress supervisor failure: %v", err)
	default:
	}
}
