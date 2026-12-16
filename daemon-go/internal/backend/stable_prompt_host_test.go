package backend

import (
	"context"
	"encoding/json"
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

func TestStablePromptWebSocketThroughRustRuntime(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to Rust runtime fixture")
	}
	hostRoot := filepath.Join(t.TempDir(), "private")
	if err := os.Mkdir(hostRoot, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--root", hostRoot, "--namespace", "go-prompt-e2e", "--enable-fake-devin")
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
	const runtime = "00000000-0000-4000-8000-000000000020"
	attachment, err := manager.Admit(ctx, fixtureID, runtime, hostRoot, identity.Controller, runtimeipc.CurrentHello(), storage.StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: t.TempDir()}, 10)
	if err != nil {
		t.Fatal(err)
	}
	defer attachment.Close()
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &StableStopBackend{Hub: hub, Labels: storage.StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}}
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
	command := map[string]any{"type": "promptWithConfiguration", "prompt": "provider text", "turnId": turn, "messageId": message, "configuration": map[string]any{"provider": "devin", "options": map[string]any{"mode": "ask"}}, "presentation": map[string]any{"content": "human text"}}
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": runtime, "command": command}); err != nil {
		t.Fatal(err)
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
	var content, state, phase, receipt string
	if err = db.QueryRowContext(ctx, `SELECT m.content,i.state,i.phase,i.receipt_json FROM messages m JOIN go_stable_submission_intents i ON i.task_id=m.session_id AND i.message_id=m.id WHERE m.session_id=? AND m.id=?`, fixtureID, message).Scan(&content, &state, &phase, &receipt); err != nil || content != "human text" || state != "recorded" || phase != "attempting" || !strings.Contains(receipt, `"state":"providerAccepted"`) {
		t.Fatalf("saved prompt and intent: content=%q state=%s phase=%s err=%v", content, state, phase, err)
	}
}
