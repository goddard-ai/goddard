//go:build darwin || linux

package backend

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"io"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

type crashAskMessage struct {
	Kind  string `json:"kind"`
	Card  string `json:"card,omitempty"`
	Event string `json:"event,omitempty"`
	Error string `json:"error,omitempty"`
}

// The wrapper pauses the real prepared-card path after its transaction has
// committed but while the publication gate is still held.
type pausePreparedAskOwner struct {
	*storage.ManagedStableAttachment
	marker string
}

type pauseIntentAskOwner struct {
	*storage.ManagedStableAttachment
	marker string
}

type pauseIntentRenameOwner struct {
	*storage.ManagedStableAttachment
	marker string
}

func (o *pauseIntentRenameOwner) RecordAgentRenameAnswerIntent(ctx context.Context, runtime, card, option string) error {
	if err := o.ManagedStableAttachment.RecordAgentRenameAnswerIntent(ctx, runtime, card, option); err != nil {
		return err
	}
	if err := os.WriteFile(o.marker, []byte("intent"), 0600); err != nil {
		return err
	}
	<-ctx.Done()
	return ctx.Err()
}

func (o *pauseIntentAskOwner) RecordAgentAskAnswerIntent(ctx context.Context, turn, card string, outcome json.RawMessage) error {
	if err := o.ManagedStableAttachment.RecordAgentAskAnswerIntent(ctx, turn, card, outcome); err != nil {
		return err
	}
	if err := os.WriteFile(o.marker, []byte("intent"), 0600); err != nil {
		return err
	}
	ticker := time.NewTicker(10 * time.Millisecond)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-ticker.C:
			if _, err := os.Stat(o.marker + ".release"); err == nil {
				return nil
			}
		}
	}
}

func (o *pausePreparedAskOwner) PrepareAgentAskCard(ctx context.Context, request, turn, card string, questions json.RawMessage) error {
	if err := o.ManagedStableAttachment.PrepareAgentAskCard(ctx, request, turn, card, questions); err != nil {
		return err
	}
	if err := os.WriteFile(o.marker, []byte("prepared"), 0600); err != nil {
		return err
	}
	<-ctx.Done()
	return ctx.Err()
}

func TestAgentAskCrashHelper(t *testing.T) {
	if os.Getenv("GODDARD_ASK_CRASH_HELPER") != "1" {
		return
	}
	root, hostRoot, agentDir, agentBin, runtime := os.Getenv("ASK_TEST_DATA"), os.Getenv("ASK_TEST_HOST"), os.Getenv("ASK_TEST_AGENT_DIR"), os.Getenv("ASK_TEST_AGENT_BIN"), os.Getenv("ASK_TEST_RUNTIME")
	raw, err := os.ReadFile(filepath.Join(hostRoot, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct {
		Controller string `json:"controller"`
	}
	if json.Unmarshal(raw, &identity) != nil || identity.Controller == "" {
		t.Fatal("missing host identity")
	}
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_journal_mode=WAL&_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	registry := &runtimeipc.ControllerRegistry{}
	manager := storage.NewStableRuntimeManager(live, registry)
	rename := os.Getenv("RENAME_TEST_MODE") == "1"
	if rename {
		if _, err = manager.ClaimDaemonRouteEpoch(ctx, hostRoot, identity.Controller, runtimeipc.CurrentHello()); err != nil {
			t.Fatal(err)
		}
	}
	opts := storage.StableAdmissionOptions{Provider: "codex", Mode: "ask", CWD: root, Binary: "/fixture/codex", Agent: true, AgentLaunch: &storage.StableAgentLaunch{HelperPath: agentBin, DescriptorDir: agentDir, DeveloperInstructions: "Use the agent helper."}}
	attachment, _, err := manager.StartOrReattach(ctx, fixtureID, runtime, hostRoot, identity.Controller, runtimeipc.CurrentHello(), opts, 1)
	if err != nil {
		t.Fatal(err)
	}
	defer attachment.Close()
	if rename {
		if err = attachment.PrepareDaemonRoute(ctx, runtime); err != nil {
			t.Fatal(err)
		}
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	backend := &StableRuntimeBackend{Hub: hub, Sessions: live, AgentAskEnabled: func() bool { return true }}
	if rename {
		metadata := &FixtureMetadataBackend{Sessions: live, Hub: hub}
		metadata.RenameApproval = backend.RequestAgentRenameApproval
		backend.Fallback = metadata
	}
	var bindOwner stableStopper = attachment
	if marker := os.Getenv("ASK_TEST_PREPARED_MARKER"); marker != "" {
		bindOwner = &pausePreparedAskOwner{ManagedStableAttachment: attachment, marker: marker}
	}
	if marker := os.Getenv("ASK_TEST_INTENT_MARKER"); marker != "" {
		bindOwner = &pauseIntentAskOwner{ManagedStableAttachment: attachment, marker: marker}
	}
	if marker := os.Getenv("RENAME_TEST_INTENT_MARKER"); marker != "" {
		bindOwner = &pauseIntentRenameOwner{ManagedStableAttachment: attachment, marker: marker}
	}
	if err = backend.Bind(fixtureID, runtime, bindOwner); err != nil {
		t.Fatal(err)
	}
	if rename {
		if err = attachment.ActivateDaemonRoute(ctx, runtime); err != nil {
			t.Fatal(err)
		}
	}
	pump, err := backend.StartRuntimeEvents(ctx, fixtureID, runtime)
	if err != nil {
		t.Fatal(err)
	}
	done, err := attachment.StartIngressService(ctx, runtime, func(ctx context.Context, task, runtime string, forwarded runtimeipc.ForwardedRequest) json.RawMessage {
		if forwarded.DeferredExecution {
			outcome := transport.ExecuteDeferredAgentIngress(ctx, backend, task, runtime, forwarded.RequestID, forwarded.Subject)
			if marker := os.Getenv("RENAME_TEST_APPLIED_MARKER"); rename && marker != "" && (strings.Contains(string(outcome), `"outcome":"completed"`) || strings.Contains(string(outcome), `"outcome":"failed"`)) {
				if err := os.WriteFile(marker, []byte("applied"), 0600); err != nil {
					return json.RawMessage(`{"outcome":"uncertain","detail":"test marker failed"}`)
				}
				ticker := time.NewTicker(10 * time.Millisecond)
				defer ticker.Stop()
				for {
					select {
					case <-ctx.Done():
						return outcome
					case <-ticker.C:
						if _, err := os.Stat(marker + ".release"); err == nil {
							return outcome
						}
					}
				}
			}
			return outcome
		}
		return transport.ExecuteAgentIngress(ctx, backend, task, runtime, forwarded.RequestID, forwarded.Subject)
	})
	if err != nil {
		t.Fatal(err)
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "test-token", Capabilities: transport.HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	enc := json.NewEncoder(os.Stdout)
	if err = enc.Encode(crashAskMessage{Kind: "ready", Error: server.URL}); err != nil {
		t.Fatal(err)
	}
	commands := make(chan string, 1)
	go func() {
		scanner := bufio.NewScanner(os.Stdin)
		for scanner.Scan() {
			commands <- scanner.Text()
		}
		close(commands)
	}()
	for {
		select {
		case event := <-sub.Messages:
			var payload struct {
				RequestID string `json:"requestId"`
			}
			_ = json.Unmarshal(event.Event.Payload, &payload)
			if err = enc.Encode(crashAskMessage{Kind: "event", Event: event.Event.Kind, Card: payload.RequestID}); err != nil {
				return
			}
		case card, ok := <-commands:
			if !ok {
				return
			}
			command, _ := json.Marshal(map[string]any{"type": "cancelUserInput", "requestId": card})
			if rename {
				option := "once"
				if os.Getenv("RENAME_TEST_DENY") == "1" {
					option = "deny"
				}
				command, _ = json.Marshal(map[string]any{"type": "respond", "requestId": card, "optionId": option})
			}
			_, err = backend.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: command}, "")
			if err != nil {
				_ = enc.Encode(crashAskMessage{Kind: "reply", Error: err.Error()})
			} else {
				_ = enc.Encode(crashAskMessage{Kind: "reply"})
			}
		case exit := <-pump:
			_ = enc.Encode(crashAskMessage{Kind: "pumpStopped", Error: fmt.Sprint(exit.Err)})
			return
		case err := <-done:
			_ = enc.Encode(crashAskMessage{Kind: "ingressStopped", Error: fmt.Sprint(err)})
			return
		}
	}
}

func TestAgentAskSurvivesGoOwnerCrash(t *testing.T) {
	for _, phase := range []string{"admitted", "prepared", "published", "intent", "answered", "reported"} {
		t.Run(phase, func(t *testing.T) { testAgentAskSurvivesGoOwnerCrash(t, phase) })
	}
}

func testAgentAskSurvivesGoOwnerCrash(t *testing.T, phase string) {
	t.Helper()
	hostBin, agentBin := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY"), os.Getenv("GODDARD_AGENT_CLI_BINARY")
	if hostBin == "" || agentBin == "" {
		t.Skip("set runtime fixture and agent CLI binaries")
	}
	root := t.TempDir()
	hostRoot := filepath.Join(root, "runtime")
	if err := os.Mkdir(hostRoot, 0700); err != nil {
		t.Fatal(err)
	}
	host := exec.Command(hostBin, "--root", hostRoot, "--namespace", "go-ask-crash", "--enable-fake-codex", "--event-stdin")
	hostIn, err := host.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	hostOut, err := host.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = host.Start(); err != nil {
		t.Fatal(err)
	}
	type ownedSocket struct {
		path string
		info os.FileInfo
	}
	var sockets []ownedSocket
	t.Cleanup(func() {
		_ = host.Process.Kill()
		_ = host.Wait()
		for _, socket := range sockets {
			if info, err := os.Lstat(socket.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(socket.info, info) {
				_ = os.Remove(socket.path)
			}
		}
	})
	deadline := time.Now().Add(15 * time.Second)
	for {
		if endpoint, e := runtimeipc.ReadEndpoint(hostRoot); e == nil {
			paths := []string{endpoint.Socket}
			if endpoint.EmergencySocket != nil {
				paths = append(paths, *endpoint.EmergencySocket)
			}
			for _, path := range paths {
				if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, ownedSocket{path, info})
				}
			}
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("host endpoint unavailable")
		}
		time.Sleep(10 * time.Millisecond)
	}
	db := seedHydrationDB(t, root, true, false, false, false)
	config := `{"type":"configuration","configuration":{"provider":"codex","options":{"mode":"ask"}},"auto_route":false}`
	if _, err = db.Exec(`UPDATE sessions SET task_configuration=? WHERE id=?`, config, fixtureID); err != nil {
		t.Fatal(err)
	}
	if err = db.Close(); err != nil {
		t.Fatal(err)
	}
	agentDir := filepath.Join(root, "agent")
	type child struct {
		cmd    *exec.Cmd
		in     io.WriteCloser
		events <-chan crashAskMessage
	}
	start := func(runtime, pause string) child {
		t.Helper()
		cmd := exec.Command(os.Args[0], "-test.run=^TestAgentAskCrashHelper$")
		cmd.Env = append(os.Environ(), "GODDARD_ASK_CRASH_HELPER=1", "ASK_TEST_DATA="+root, "ASK_TEST_HOST="+hostRoot, "ASK_TEST_AGENT_DIR="+agentDir, "ASK_TEST_AGENT_BIN="+agentBin, "ASK_TEST_RUNTIME="+runtime)
		if pause == "prepared" {
			cmd.Env = append(cmd.Env, "ASK_TEST_PREPARED_MARKER="+filepath.Join(root, "prepared-marker"))
		}
		if pause == "intent" || pause == "answered" {
			cmd.Env = append(cmd.Env, "ASK_TEST_INTENT_MARKER="+filepath.Join(root, "intent-marker"))
		}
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
		t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
		events := make(chan crashAskMessage, 32)
		go func() {
			defer close(events)
			scanner := bufio.NewScanner(out)
			for scanner.Scan() {
				var event crashAskMessage
				if json.Unmarshal(scanner.Bytes(), &event) == nil {
					events <- event
				}
			}
		}()
		return child{cmd, in, events}
	}
	await := func(c child, kind string) crashAskMessage {
		t.Helper()
		timer := time.NewTimer(15 * time.Second)
		defer timer.Stop()
		for {
			select {
			case event, ok := <-c.events:
				if !ok {
					t.Fatalf("owner exited before %s", kind)
				}
				if event.Kind == "ingressStopped" || event.Kind == "pumpStopped" {
					t.Fatalf("owner stopped: %s", event.Error)
				}
				if event.Kind == kind || (event.Kind == "event" && event.Event == kind) {
					return event
				}
			case <-timer.C:
				t.Fatalf("timed out waiting for %s", kind)
			}
		}
	}
	const hostSession = "10000000-0000-4000-8000-000000000041"
	const resumedRuntime = "10000000-0000-4000-8000-000000000042"
	first := start(hostSession, phase)
	await(first, "ready")
	turn := `{"sessionId":"` + hostSession + `","event":{"kind":"turnStarted","turnId":"10000000-0000-4000-8000-000000000043","deliveryId":"10000000-0000-4000-8000-000000000044"}}`
	if _, err = fmt.Fprintln(hostIn, turn); err != nil {
		t.Fatal(err)
	}
	if line, err := bufio.NewReader(hostOut).ReadString('\n'); err != nil || strings.TrimSpace(line) != `{"accepted":true}` {
		t.Fatalf("host event not accepted: %v", err)
	}
	await(first, "turnStarted")
	var publication *os.File
	if phase == "admitted" {
		publication, err = os.OpenFile(filepath.Join(hostRoot, "agent-ask-publication.lock"), os.O_CREATE|os.O_RDWR, 0600)
		if err != nil {
			t.Fatal(err)
		}
		defer publication.Close()
		if err = syscall.Flock(int(publication.Fd()), syscall.LOCK_EX); err != nil {
			t.Fatal(err)
		}
	}
	cliCtx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
	defer cancel()
	cli := exec.CommandContext(cliCtx, agentBin, "ask", "--json", `{"questions":[{"question":"Proceed?"}]}`)
	cli.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + root, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(agentDir, "ingress.json"), "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=10000000-0000-4000-8000-000000000045"}
	type cliResult struct {
		output []byte
		err    error
	}
	cliDone := make(chan cliResult, 1)
	go func() { output, err := cli.CombinedOutput(); cliDone <- cliResult{output, err} }()
	check, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_journal_mode=WAL&_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	defer check.Close()
	const requestID = "10000000-0000-4000-8000-000000000045"
	var priorEpoch string
	var opened crashAskMessage
	if phase == "admitted" || phase == "prepared" {
		deadline := time.Now().Add(10 * time.Second)
		for {
			ready := true
			if phase == "prepared" {
				_, err = os.Stat(filepath.Join(root, "prepared-marker"))
				ready = err == nil
			}
			if ready {
				err = check.QueryRow(`SELECT epoch FROM go_stable_ask_owners WHERE request_id=?`, requestID).Scan(&priorEpoch)
			}
			if ready && err == nil {
				break
			}
			if time.Now().After(deadline) {
				t.Fatal("question admission was not recorded")
			}
			select {
			case result := <-cliDone:
				t.Fatalf("CLI exited before admission: %v", result.err)
			default:
			}
			time.Sleep(10 * time.Millisecond)
		}
		if phase == "admitted" {
			var cardsTable int
			if err = check.QueryRow(`SELECT count(*) FROM sqlite_master WHERE type='table' AND name='go_stable_ask_cards'`).Scan(&cardsTable); err != nil || cardsTable != 0 {
				t.Fatal("question card existed before the publication gate")
			}
		} else {
			if err = check.QueryRow(`SELECT card_id FROM go_stable_ask_cards WHERE request_id=?`, requestID).Scan(&opened.Card); err != nil || opened.Card == "" {
				t.Fatal("prepared card was not committed")
			}
			select {
			case event := <-first.events:
				if event.Kind == "event" && event.Event == "userInputRequested" {
					t.Fatal("prepared card was published before the crash")
				}
			default:
			}
		}
	} else {
		opened = await(first, "userInputRequested")
		if opened.Card == "" {
			t.Fatal("original card missing")
		}
		if err = check.QueryRow(`SELECT epoch FROM go_stable_ask_owners WHERE request_id=?`, requestID).Scan(&priorEpoch); err != nil {
			t.Fatal(err)
		}
	}
	if phase == "intent" || phase == "answered" {
		if _, err = fmt.Fprintln(first.in, opened.Card); err != nil {
			t.Fatal(err)
		}
		deadline := time.Now().Add(10 * time.Second)
		for {
			if _, err = os.Stat(filepath.Join(root, "intent-marker")); err == nil {
				break
			}
			if time.Now().After(deadline) {
				t.Fatal("answer intent was not committed")
			}
			select {
			case result := <-cliDone:
				t.Fatalf("CLI received an answer before the crash: %v", result.err)
			default:
			}
			time.Sleep(10 * time.Millisecond)
		}
	}
	if phase == "answered" {
		if err = syscall.Kill(host.Process.Pid, syscall.SIGSTOP); err != nil {
			t.Fatal(err)
		}
		defer syscall.Kill(host.Process.Pid, syscall.SIGCONT)
		if err = os.WriteFile(filepath.Join(root, "intent-marker.release"), []byte("release"), 0600); err != nil {
			t.Fatal(err)
		}
		if reply := await(first, "reply"); reply.Error != "" {
			t.Fatalf("answer was not committed: %s", reply.Error)
		}
		var receipt, answer string
		if err = check.QueryRow(`SELECT r.outcome,a.outcome_json FROM stable_runtime_receipts r JOIN go_stable_ask_answers a ON a.request_id=r.request_id WHERE r.request_id=?`, requestID).Scan(&receipt, &answer); err != nil || receipt != answer || !strings.Contains(answer, `"cancelled"`) {
			t.Fatalf("answer was not committed before crash: %v", err)
		}
	}
	if phase == "reported" {
		if _, err = fmt.Fprintln(first.in, opened.Card); err != nil {
			t.Fatal(err)
		}
		if reply := await(first, "reply"); reply.Error != "" {
			t.Fatalf("answer rejected: %s", reply.Error)
		}
		select {
		case result := <-cliDone:
			if result.err != nil || !strings.Contains(string(result.output), "cancelled") {
				t.Fatalf("answer not delivered: %v", result.err)
			}
		case <-time.After(15 * time.Second):
			t.Fatal("answer did not reach CLI")
		}
	}
	if err = first.cmd.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	_ = first.cmd.Wait()
	if phase == "answered" {
		if err = syscall.Kill(host.Process.Pid, syscall.SIGCONT); err != nil {
			t.Fatal(err)
		}
	}
	if publication != nil {
		if err = publication.Close(); err != nil {
			t.Fatal(err)
		}
		publication = nil
	}
	if phase != "reported" {
		select {
		case result := <-cliDone:
			t.Fatalf("CLI exited on daemon crash: %v", result.err)
		default:
		}
	}
	second := start(resumedRuntime, "")
	ready := await(second, "ready")
	checkReconnect := func() {
		// Reconnect after the live settlement was already sent. The
		// real task-view path must recover the retained card by ID.
		ws, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(ready.Error, "http")+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		defer ws.Close()
		_ = ws.SetReadDeadline(time.Now().Add(5 * time.Second))
		if err = ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "test-token", "clientId": fixtureID}); err != nil {
			t.Fatal(err)
		}
		var hello map[string]any
		if err = ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
			t.Fatalf("reconnect hello: %v", err)
		}
		if err = ws.WriteJSON(map[string]any{"type": "request", "requestId": "10000000-0000-4000-8000-000000000046", "sessionId": fixtureID, "runtimeId": resumedRuntime, "command": map[string]any{"type": "setTaskView", "detail": true, "generation": 1, "pendingAgentAsk": opened.Card}}); err != nil {
			t.Fatal(err)
		}
		seenSnapshot := false
		for {
			var frame struct {
				Type  string                `json:"type"`
				Event transport.DriverEvent `json:"event"`
			}
			if err = ws.ReadJSON(&frame); err != nil {
				t.Fatalf("reconnect settlement: %v", err)
			}
			if frame.Type != "event" {
				continue
			}
			if frame.Event.Kind == "userInputRequested" {
				t.Fatal("answered question reopened on reconnect")
			}
			if frame.Event.Kind == "taskViewSnapshot" {
				seenSnapshot = true
			}
			if seenSnapshot && frame.Event.Kind == "requestSettled" {
				if string(frame.Event.Payload) != `{"requestId":"`+opened.Card+`"}` {
					t.Fatal("reconnect settled the wrong card")
				}
				break
			}
		}
	}

	if phase == "reported" {
		var receipt, answer string
		if err = check.QueryRow(`SELECT r.outcome,a.outcome_json FROM stable_runtime_receipts r JOIN go_stable_ask_answers a ON a.request_id=r.request_id WHERE r.request_id=?`, requestID).Scan(&receipt, &answer); err != nil || receipt != answer || !strings.Contains(answer, `"cancelled"`) {
			t.Fatalf("reported answer changed: %v", err)
		}
		timer := time.NewTimer(500 * time.Millisecond)
		defer timer.Stop()
		for {
			select {
			case event, ok := <-second.events:
				if !ok || event.Kind == "ingressStopped" || event.Kind == "pumpStopped" {
					t.Fatal("replacement owner stopped")
				}
				if event.Kind == "event" && event.Event == "userInputRequested" {
					t.Fatal("reported question reopened")
				}
			case <-timer.C:
				checkReconnect()
				return
			}
		}
	}
	if phase == "answered" {
		select {
		case result := <-cliDone:
			if result.err != nil || !strings.Contains(string(result.output), "cancelled") {
				t.Fatalf("committed answer was not reported: %v", result.err)
			}
		case <-time.After(15 * time.Second):
			t.Fatal("committed answer was not recovered")
		}
		select {
		case event := <-second.events:
			if event.Kind == "event" && event.Event == "userInputRequested" {
				t.Fatal("answered question reopened")
			}
		default:
		}
		checkReconnect()
		return
	}
	if phase == "intent" {
		select {
		case result := <-cliDone:
			if result.err != nil || !strings.Contains(string(result.output), "cancelled") {
				t.Fatalf("saved answer was not delivered: %v", result.err)
			}
		case <-time.After(15 * time.Second):
			t.Fatal("saved answer was not recovered")
		}
		var nextEpoch, receipt, answer, intent, card string
		if err = check.QueryRow(`SELECT o.epoch,r.outcome,a.outcome_json,i.outcome_json,c.card_id FROM go_stable_ask_owners o JOIN stable_runtime_receipts r ON r.request_id=o.request_id JOIN go_stable_ask_answers a ON a.request_id=o.request_id JOIN go_stable_ask_answer_intents i ON i.request_id=o.request_id JOIN go_stable_ask_cards c ON c.request_id=o.request_id WHERE o.request_id=?`, requestID).Scan(&nextEpoch, &receipt, &answer, &intent, &card); err != nil {
			t.Fatal(err)
		}
		before, e1 := strconv.ParseUint(priorEpoch, 10, 64)
		after, e2 := strconv.ParseUint(nextEpoch, 10, 64)
		if e1 != nil || e2 != nil || after <= before || card != opened.Card || receipt != answer || answer != intent || !strings.Contains(answer, `"cancelled"`) {
			t.Fatal("saved answer or epoch was not durably recorded")
		}
		// A connected desktop may still show the old card. Settlement must
		// follow the durable receipt, without publishing the card again.
		timer := time.NewTimer(5 * time.Second)
		defer timer.Stop()
		for {
			select {
			case event, ok := <-second.events:
				if !ok || event.Kind == "ingressStopped" || event.Kind == "pumpStopped" {
					t.Fatal("replacement owner stopped")
				}
				if event.Kind == "event" && event.Event == "userInputRequested" {
					t.Fatal("answered question reopened")
				}
				if event.Kind == "event" && event.Event == "requestSettled" {
					if event.Card != opened.Card {
						t.Fatal("settled the wrong card")
					}
					checkReconnect()
					return
				}
			case <-timer.C:
				t.Fatal("saved answer did not settle the desktop card")
			}
		}
	}

	restored := await(second, "userInputRequested")
	if restored.Card == "" || (phase != "admitted" && restored.Card != opened.Card) {
		t.Fatalf("card changed across crash: %q != %q", restored.Card, opened.Card)
	}
	if _, err = fmt.Fprintln(second.in, restored.Card); err != nil {
		t.Fatal(err)
	}
	if reply := await(second, "reply"); reply.Error != "" {
		t.Fatalf("answer rejected: %s", reply.Error)
	}
	select {
	case result := <-cliDone:
		if result.err != nil || !strings.Contains(string(result.output), "cancelled") {
			t.Fatalf("agent CLI did not receive the dismissal: %v", result.err)
		}
	case <-time.After(15 * time.Second):
		t.Fatal("agent CLI did not finish")
	}
	var nextEpoch, receipt, answer, intent, savedCard string
	if err = check.QueryRow(`SELECT o.epoch,r.outcome,a.outcome_json,i.outcome_json,c.card_id FROM go_stable_ask_owners o JOIN stable_runtime_receipts r ON r.request_id=o.request_id JOIN go_stable_ask_answers a ON a.request_id=o.request_id JOIN go_stable_ask_answer_intents i ON i.request_id=o.request_id JOIN go_stable_ask_cards c ON c.request_id=o.request_id WHERE o.request_id=?`, requestID).Scan(&nextEpoch, &receipt, &answer, &intent, &savedCard); err != nil {
		t.Fatal(err)
	}
	before, e1 := strconv.ParseUint(priorEpoch, 10, 64)
	after, e2 := strconv.ParseUint(nextEpoch, 10, 64)
	if e1 != nil || e2 != nil || after <= before || savedCard != restored.Card || receipt != answer || answer != intent || !strings.Contains(answer, `"cancelled"`) {
		t.Fatal("restored answer or epoch was not durably recorded")
	}
}
