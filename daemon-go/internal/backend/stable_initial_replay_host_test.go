package backend

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestStartReplaysClosedInheritedTurnBeforeReturning(t *testing.T) {
	for _, failCheckpoint := range []bool{false, true} {
		name := "complete"
		if failCheckpoint {
			name = "checkpoint failure"
		}
		t.Run(name, func(t *testing.T) { testStartReplaysClosedInheritedTurn(t, failCheckpoint) })
	}
}

func testStartReplaysClosedInheritedTurn(t *testing.T, failCheckpoint bool) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "private")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--root", root, "--namespace", "go-initial-replay", "--enable-fake-devin", "--event-stdin")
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
			if info, e := os.Lstat(s.path); e == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(s.info, info) {
				_ = os.Remove(s.path)
			}
		}
	}()
	deadline := time.Now().Add(10 * time.Second)
	for {
		endpoint, e := runtimeipc.ReadEndpoint(root)
		if e == nil {
			paths := []string{endpoint.Socket}
			if endpoint.EmergencySocket != nil {
				paths = append(paths, *endpoint.EmergencySocket)
			}
			for _, path := range paths {
				if info, e := os.Lstat(path); e == nil {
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
		t.Fatal("invalid identity")
	}
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	configuration := `{"type":"configuration","configuration":{"provider":"devin","options":{"mode":"ask"}},"auto_route":false}`
	if _, err = db.Exec(`UPDATE sessions SET provider='devin',task_configuration=? WHERE id=?`, configuration, fixtureID); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	registry := &runtimeipc.ControllerRegistry{}
	manager := storage.NewStableRuntimeManager(live, registry)
	const runtime = "50000000-0000-4000-8000-000000000001"
	const oldTurn = "50000000-0000-4000-8000-000000000002"
	const delivery = "50000000-0000-4000-8000-000000000003"
	const submit = "50000000-0000-4000-8000-000000000004"
	const productTurn = "50000000-0000-4000-8000-000000000005"
	const message = "50000000-0000-4000-8000-000000000006"
	cwd := t.TempDir()
	owner, err := manager.Admit(ctx, fixtureID, runtime, root, identity.Controller, runtimeipc.CurrentHello(), storage.StableAdmissionOptions{Provider: "devin", Mode: "ask", CWD: cwd, Binary: "/fixture/provider"}, 1)
	if err != nil {
		t.Fatal(err)
	}
	if err = live.RecordPromptSubmitted(ctx, fixtureID, storage.SubmittedPrompt{Message: "old prompt", MessageID: message, TurnID: productTurn}, 2, 2000); err != nil {
		t.Fatal(err)
	}
	host, err := registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	ref := &runtimeipc.SessionRef{SessionID: runtime, Generation: 1}
	receipt, err := host.Execute(ctx, submit, ref, json.RawMessage(`{"op":"submit","deliveryId":"`+delivery+`","turnId":"`+oldTurn+`","input":"old prompt"}`))
	if err != nil || !strings.Contains(string(receipt.Disposition), `"state":"providerAccepted"`) {
		t.Fatalf("host submit: %s %v", receipt.Disposition, err)
	}
	if err = owner.Close(); err != nil {
		t.Fatal(err)
	}
	replies := bufio.NewReader(stdout)
	inject := func(event string) {
		t.Helper()
		if _, err := fmt.Fprintln(stdin, `{"sessionId":"`+runtime+`","event":`+event+`}`); err != nil {
			t.Fatal(err)
		}
		line, err := replies.ReadString('\n')
		if err != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("event injection: %s %v", line, err)
		}
	}
	inject(`{"kind":"turnStarted","turnId":"` + oldTurn + `","deliveryId":"` + delivery + `"}`)
	inject(`{"kind":"requestOpened","requestId":"inherited-read","class":"approval","subject":{"toolCall":{"toolCallId":"old-tool","title":"Read task","kind":"execute","rawInput":{"command":"goddard-agent read task"}},"options":[{"optionId":"once","name":"Allow","kind":"allow_once"}]},"deadlineMs":null}`)
	probe, err := host.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer probe.Close()
	for {
		pending, err := probe.PendingRequest(ctx, host.Grant().Epoch, *ref, "inherited-read")
		if err != nil {
			t.Fatal(err)
		}
		if pending != nil {
			if !strings.Contains(string(pending.Opened), `"turnId":"`+oldTurn+`"`) {
				t.Fatalf("host did not attribute inherited request: %s", pending.Opened)
			}
			break
		}
		if ctx.Err() != nil {
			t.Fatal("host did not record inherited request")
		}
		time.Sleep(10 * time.Millisecond)
	}
	inject(`{"kind":"providerFailed","detail":"inherited provider failure"}`)
	inject(`{"kind":"turnDelta","turnId":"` + oldTurn + `","delta":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"inherited output."}}}`)
	inject(`{"kind":"turnDelta","turnId":"` + oldTurn + `","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"inherited reasoning"}}}`)
	inject(`{"kind":"turnCompleted","turnId":"` + oldTurn + `","result":{"turn":{"status":"completed"}}}`)
	for {
		result, e := probe.Command(ctx, submit)
		if e != nil {
			t.Fatal(e)
		}
		if result != nil && strings.Contains(string(result.Disposition), `"state":"terminal"`) {
			break
		}
		if ctx.Err() != nil {
			t.Fatal("host did not finish inherited turn")
		}
		time.Sleep(10 * time.Millisecond)
	}
	var initial struct {
		Sessions []struct {
			Session      runtimeipc.SessionRef `json:"session"`
			HighWater    uint64                `json:"highWater"`
			Acknowledged uint64                `json:"acknowledged"`
		} `json:"sessions"`
	}
	inventory, err := probe.Reconcile(ctx, host.Grant().Epoch)
	if err != nil || json.Unmarshal(inventory, &initial) != nil {
		t.Fatalf("initial inventory: %s %v", inventory, err)
	}
	var required uint64
	for _, session := range initial.Sessions {
		if session.Session.SessionID == runtime {
			required = session.HighWater
		}
	}
	if required < 3 {
		t.Fatalf("inherited events missing from host: %s", inventory)
	}
	live, err = storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	registry = &runtimeipc.ControllerRegistry{}
	manager = storage.NewStableRuntimeManager(live, registry)
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	subscriber, err := hub.Subscribe(transport.Admission{}, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(subscriber)
	capable, err := hub.Subscribe(transport.Admission{HistoricalTranscriptInvalidation: true}, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(capable)
	select {
	case gap := <-capable.Messages:
		if gap.Type != "replayGap" {
			t.Fatalf("fresh capable subscriber missed resync signal: %s", gap.Type)
		}
	default:
		t.Fatal("fresh capable subscriber missed resync signal")
	}
	exits := make(chan RuntimePumpExit, 1)
	backend := &StableRuntimeBackend{Hub: hub, Sessions: live, Start: &StableStartConfig{Manager: manager, Root: root, Credential: identity.Controller, Hello: runtimeipc.CurrentHello(), Context: ctx, OnExit: func(_ string, _ string, exit RuntimePumpExit) { exits <- exit }}}
	const newRuntime = "50000000-0000-4000-8000-000000000007"
	start, _ := json.Marshal(map[string]any{"type": "start", "options": map[string]any{"provider": "devin", "binary": "/fixture/provider", "cwd": cwd, "mode": "ask", "computerUseEnabled": false}})
	if failCheckpoint {
		if _, err = db.ExecContext(ctx, `CREATE TRIGGER fail_initial_replay BEFORE UPDATE ON stable_runtime_links WHEN NEW.status='live' AND NEW.applied_seq>OLD.applied_seq BEGIN SELECT RAISE(ABORT,'injected initial checkpoint failure'); END`); err != nil {
			t.Fatal(err)
		}
	}
	result, err := backend.handleStart(ctx, transport.Request{SessionID: fixtureID, RuntimeID: newRuntime, Command: start}, "")
	if failCheckpoint {
		if err == nil || !strings.Contains(err.Error(), "injected initial checkpoint failure") {
			t.Fatalf("initial checkpoint failure was not reported: %s %v", result, err)
		}
		backend.mu.Lock()
		remaining := backend.routes[fixtureID]
		backend.mu.Unlock()
		if remaining != nil {
			t.Fatal("failed startup left a usable route")
		}
		row, e := live.StableLinkForSession(ctx, fixtureID)
		if e != nil || row == nil || row.Status != "applying" || row.AppliedSeq >= required {
			t.Fatalf("failed checkpoint lost reconciliation fence: %+v %v", row, e)
		}
		var exists bool
		if e = db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_settled_turns')`).Scan(&exists); e != nil {
			t.Fatal(e)
		}
		if exists {
			var count int
			if e = db.QueryRowContext(ctx, `SELECT COUNT(*) FROM go_stable_settled_turns WHERE task_id=?`, fixtureID).Scan(&count); e != nil || count != 0 {
				t.Fatalf("failed checkpoint retained terminal evidence: %d %v", count, e)
			}
		}
		if e = db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_runtime_turn_products')`).Scan(&exists); e != nil {
			t.Fatal(e)
		}
		if exists {
			var count int
			if e = db.QueryRowContext(ctx, `SELECT COUNT(*) FROM go_stable_runtime_turn_products WHERE task_id=?`, fixtureID).Scan(&count); e != nil || count != 0 {
				t.Fatalf("failed checkpoint retained turn association: %d %v", count, e)
			}
		}
		return
	}
	if err != nil || !strings.Contains(string(result), `"type":"started"`) {
		t.Fatalf("reattach start: %s %v", result, err)
	}
	backend.mu.Lock()
	startedOwner := backend.routes[fixtureID].owner.(*storage.ManagedStableAttachment)
	backend.mu.Unlock()
	pumpExited := false
	defer func() {
		backend.Unbind(fixtureID, newRuntime)
		if !pumpExited {
			select {
			case <-exits:
			case <-time.After(3 * time.Second):
				t.Error("runtime pump did not stop")
			}
		}
		_ = startedOwner.Close()
	}()
	task, err := live.Get(fixtureID)
	if err != nil || !strings.Contains(string(task["messages"]), "inherited output") || !strings.Contains(string(task["messages"]), "inherited provider failure") {
		t.Fatalf("start returned before inherited output and failure: %s %v", task["messages"], err)
	}
	var turns []map[string]json.RawMessage
	if json.Unmarshal(task["turns"], &turns) != nil || len(turns) == 0 || string(turns[len(turns)-1]["status"]) != `"completed"` {
		t.Fatalf("inherited turn not settled before start: %s", task["turns"])
	}
	row, err := live.StableLinkForSession(ctx, fixtureID)
	if err != nil || row == nil || row.AppliedSeq < required {
		t.Fatalf("inherited cursor not committed: %+v %v", row, err)
	}
	var mappedTurn string
	if err = db.QueryRowContext(ctx, `SELECT product_turn_id FROM go_stable_runtime_turn_products WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND runtime_turn_id=?`, fixtureID, row.RuntimeInstance, runtime, 1, oldTurn).Scan(&mappedTurn); err != nil || mappedTurn != productTurn {
		t.Fatalf("inherited turn association: %q %v", mappedTurn, err)
	}
	newHost, err := registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	current, err := newHost.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer current.Close()
	inventory, err = current.Reconcile(ctx, newHost.Grant().Epoch)
	var after struct {
		Sessions []struct {
			Session      runtimeipc.SessionRef `json:"session"`
			Acknowledged uint64                `json:"acknowledged"`
		} `json:"sessions"`
	}
	if err != nil || json.Unmarshal(inventory, &after) != nil {
		t.Fatalf("reattached inventory: %s %v", inventory, err)
	}
	var acknowledged uint64
	for _, session := range after.Sessions {
		if session.Session.SessionID == runtime {
			acknowledged = session.Acknowledged
		}
	}
	if acknowledged < required {
		t.Fatalf("start returned before inherited acknowledgement: %d < %d", acknowledged, required)
	}
	for len(subscriber.Messages) > 0 {
		event := <-subscriber.Messages
		if event.SequencedEvent.Event.Kind == "permission" || event.SequencedEvent.Event.Kind == "userInputRequested" {
			t.Fatalf("closed turn request reached the client: %+v", event)
		}
	}
	pending, err := current.PendingRequest(ctx, newHost.Grant().Epoch, *ref, "inherited-read")
	if err != nil || pending == nil || !strings.Contains(string(pending.Answer), `"state":"pending"`) {
		t.Fatalf("closed turn request was automatically answered: %+v %v", pending, err)
	}
	stop, err := backend.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: newRuntime, Command: json.RawMessage(`{"type":"cancel"}`)}, "")
	if err != nil || !strings.Contains(string(stop), `"status":"ok"`) {
		t.Fatalf("Stop after inherited replay: %s %v", stop, err)
	}
	const successorTurn = "50000000-0000-4000-8000-000000000008"
	prompt := json.RawMessage(`{"type":"prompt","prompt":"successor input","turnId":"` + successorTurn + `","messageId":"50000000-0000-4000-8000-000000000009","runtimeMode":"ask"}`)
	response, err := backend.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: newRuntime, Command: prompt}, "")
	if err != nil || !strings.Contains(string(response), `"status":"ok"`) {
		t.Fatalf("successor prompt: %s %v", response, err)
	}
	if err := startedOwner.ResolvePendingRequest(ctx, "inherited-read", "50000000-0000-4000-8000-000000000010", "respond", "once", nil); err == nil {
		t.Fatal("closed turn request became answerable after the successor")
	}
	task, err = live.Get(fixtureID)
	if err != nil || !strings.Contains(string(task["messages"]), "inherited output") || !strings.Contains(string(task["messages"]), "successor input") {
		t.Fatalf("replay or successor input was lost: %s %v", task["messages"], err)
	}
	turns = nil
	if json.Unmarshal(task["turns"], &turns) != nil || len(turns) == 0 || string(turns[len(turns)-1]["id"]) != `"`+successorTurn+`"` || string(turns[len(turns)-1]["status"]) != `"running"` {
		t.Fatalf("successor turn was changed by old replay: %s", task["turns"])
	}
	backend.Unbind(fixtureID, newRuntime)
	select {
	case <-exits:
	case <-time.After(3 * time.Second):
		t.Fatal("first runtime pump did not stop")
	}
	if err := startedOwner.Close(); err != nil {
		t.Fatal(err)
	}
	result, err = backend.handleStart(ctx, transport.Request{SessionID: fixtureID, RuntimeID: newRuntime, Command: start}, "")
	if err != nil || !strings.Contains(string(result), `"type":"started"`) {
		t.Fatalf("restart with successor: %s %v", result, err)
	}
	backend.mu.Lock()
	startedOwner = backend.routes[fixtureID].owner.(*storage.ManagedStableAttachment)
	backend.mu.Unlock()

	// A host can report a late delta after the attachment's initial high-water
	// mark. Hold the route while locating that exact journal event so the
	// assertion waits for its checkpoint, not for an arbitrary sleep.
	backend.mu.Lock()
	route := backend.routes[fixtureID]
	backend.mu.Unlock()
	route.mu.Lock()
	row, err = live.StableLinkForSession(ctx, fixtureID)
	if err != nil || row == nil {
		route.mu.Unlock()
		t.Fatalf("load cursor before late event: %+v %v", row, err)
	}
	inject(`{"kind":"turnStarted","turnId":"` + oldTurn + `","deliveryId":"` + delivery + `"}`)
	inject(`{"kind":"requestOpened","requestId":"late-read","class":"approval","subject":{"toolCall":{"toolCallId":"late-tool","title":"Read task","kind":"execute","rawInput":{"command":"goddard-agent read task"}},"options":[{"optionId":"once","name":"Allow","kind":"allow_once"}]},"deadlineMs":null}`)
	for {
		pending, e := current.PendingRequest(ctx, newHost.Grant().Epoch, *ref, "late-read")
		if e != nil {
			route.mu.Unlock()
			t.Fatal(e)
		}
		if pending != nil {
			if !strings.Contains(string(pending.Opened), `"turnId":"`+oldTurn+`"`) {
				route.mu.Unlock()
				t.Fatalf("host did not attribute late request: %s", pending.Opened)
			}
			break
		}
		if ctx.Err() != nil {
			route.mu.Unlock()
			t.Fatal("host did not record late request")
		}
		time.Sleep(10 * time.Millisecond)
	}
	inject(`{"kind":"turnDelta","turnId":"` + oldTurn + `","delta":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Late inherited output"}}}`)
	var lateSequence uint64
	for lateSequence == 0 {
		page, err := current.Events(ctx, newHost.Grant().Epoch, runtimeipc.EventCursor{SessionID: runtime, Generation: 1, Applied: row.AppliedSeq}, 100)
		if err != nil {
			route.mu.Unlock()
			t.Fatal(err)
		}
		for _, event := range page.Events {
			if strings.Contains(string(event), "Late inherited output") {
				var envelope struct {
					Sequence uint64 `json:"sequence"`
				}
				if err := json.Unmarshal(event, &envelope); err != nil {
					route.mu.Unlock()
					t.Fatal(err)
				}
				lateSequence = envelope.Sequence
			}
		}
		if ctx.Err() != nil {
			route.mu.Unlock()
			t.Fatal("host did not record late inherited output")
		}
	}
	route.mu.Unlock()
	for {
		// A durable checkpoint commits immediately before its in-memory
		// projection is published. The task gate covers both operations.
		route.mu.Lock()
		row, err = live.StableLinkForSession(ctx, fixtureID)
		route.mu.Unlock()
		if err != nil || row == nil {
			t.Fatalf("load cursor after late event: %+v %v", row, err)
		}
		if row.Status == "live" && row.AppliedSeq >= lateSequence {
			break
		}
		select {
		case exit := <-exits:
			pumpExited = true
			t.Fatalf("late output stopped replay: %+v", exit)
		case <-ctx.Done():
			t.Fatal("late inherited event was not checkpointed")
		case <-time.After(10 * time.Millisecond):
		}
	}
	pending, err = current.PendingRequest(ctx, newHost.Grant().Epoch, *ref, "late-read")
	if err != nil || pending == nil || !strings.Contains(string(pending.Answer), `"state":"pending"`) {
		t.Fatalf("late request was automatically answered: %+v %v", pending, err)
	}
	task, err = live.Get(fixtureID)
	var messages []struct {
		ID      string `json:"id"`
		TurnID  string `json:"turn_id"`
		Content string `json:"content"`
	}
	if err != nil || json.Unmarshal(task["messages"], &messages) != nil {
		t.Fatalf("load updated transcript: %s %v", task["messages"], err)
	}
	oldIndex, successorIndex := -1, -1
	for i, message := range messages {
		if strings.Contains(message.Content, "Late inherited output") && message.TurnID == productTurn {
			oldIndex = i
		}
		if message.Content == "successor input" && message.TurnID == successorTurn {
			successorIndex = i
		}
	}
	if oldIndex < 0 || successorIndex <= oldIndex {
		t.Fatalf("late output was not delivered to the predecessor before the successor: %+v", messages)
	}
	reloaded, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	restored, err := reloaded.Hydrate(ctx, fixtureID)
	if err != nil || !strings.Contains(string(restored["messages"]), "Late inherited output") {
		t.Fatalf("historical output did not survive reload: %s %v", restored["messages"], err)
	}
	var restoredMessages []struct {
		ID     string `json:"id"`
		TurnID string `json:"turn_id"`
	}
	var restoredBlocks []struct {
		After   int             `json:"after_message"`
		TurnID  string          `json:"turn_id"`
		Content json.RawMessage `json:"content"`
	}
	if json.Unmarshal(restored["messages"], &restoredMessages) != nil || len(restoredMessages) <= successorIndex || restoredMessages[oldIndex].ID != messages[oldIndex].ID || restoredMessages[oldIndex].TurnID != productTurn || restoredMessages[successorIndex].ID != messages[successorIndex].ID || json.Unmarshal(restored["transcript_blocks"], &restoredBlocks) != nil {
		t.Fatalf("reloaded transcript lost ordering: %s %s", restored["messages"], restored["transcript_blocks"])
	}
	var foundReasoning bool
	for _, block := range restoredBlocks {
		if block.TurnID == productTurn && block.After == oldIndex && strings.Contains(string(block.Content), "inherited reasoning") {
			foundReasoning = true
		}
	}
	if !foundReasoning {
		t.Fatalf("reloaded reasoning lost its anchor: %s", restored["transcript_blocks"])
	}
	for {
		inventory, err = current.Reconcile(ctx, newHost.Grant().Epoch)
		after.Sessions = nil
		if err != nil || json.Unmarshal(inventory, &after) != nil {
			t.Fatalf("inventory after historical replay: %s %v", inventory, err)
		}
		acknowledged = 0
		for _, session := range after.Sessions {
			if session.Session.SessionID == runtime {
				acknowledged = session.Acknowledged
			}
		}
		if acknowledged >= lateSequence {
			break
		}
		if ctx.Err() != nil {
			t.Fatal("historical output was not acknowledged")
		}
		time.Sleep(10 * time.Millisecond)
	}
	var refreshed bool
	var refreshSequence uint64
	for len(subscriber.Messages) > 0 {
		event := <-subscriber.Messages
		if event.SequencedEvent.Event.Kind == "taskViewSnapshot" && strings.Contains(string(event.SequencedEvent.Event.Payload), "Late inherited output") {
			refreshed = true
			refreshSequence = event.SequencedEvent.Sequence
			if oracle := os.Getenv("GODDARD_DRIVER_WIRE_ORACLE"); oracle != "" {
				input, err := json.Marshal([]transport.DriverEvent{event.SequencedEvent.Event})
				if err != nil {
					t.Fatal(err)
				}
				cmd := exec.CommandContext(ctx, oracle, "events")
				cmd.Stdin = bytes.NewReader(input)
				if output, err := cmd.CombinedOutput(); err != nil {
					t.Fatalf("Rust client rejected historical refresh: %v: %s", err, output)
				}
			}
		}
	}
	if !refreshed {
		t.Fatal("historical transcript update was not published")
	}
	var invalidationSequence uint64
	var transcriptRevision uint64
	if err := db.QueryRowContext(ctx, `SELECT revision FROM transcript_heads WHERE session_id=?`, fixtureID).Scan(&transcriptRevision); err != nil {
		t.Fatal(err)
	}
	for len(capable.Messages) > 0 {
		event := <-capable.Messages
		if event.SequencedEvent.Event.Kind == "transcriptInvalidated" {
			var invalidation struct {
				Revision uint64 `json:"revision"`
				Updates  []struct {
					MessageID string `json:"messageId"`
					TurnID    string `json:"turnId"`
					Inserted  bool   `json:"inserted"`
				} `json:"updates"`
			}
			if json.Unmarshal(event.SequencedEvent.Event.Payload, &invalidation) != nil || invalidation.Revision != transcriptRevision || len(invalidation.Updates) != 1 || invalidation.Updates[0].MessageID != messages[oldIndex].ID || invalidation.Updates[0].TurnID != productTurn || !invalidation.Updates[0].Inserted || strings.Contains(string(event.SequencedEvent.Event.Payload), "Late inherited output") {
				t.Fatalf("invalid bounded historical update: %s", event.SequencedEvent.Event.Payload)
			}
			invalidationSequence = event.SequencedEvent.Sequence
		}
	}
	if invalidationSequence == 0 || invalidationSequence != refreshSequence {
		t.Fatalf("capable and legacy clients did not receive the same ordered refresh: %d != %d", invalidationSequence, refreshSequence)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	anchor := messages[oldIndex].ID
	entryLimit, byteLimit := uint32(1), uint32(4096)
	window, err := storage.ReadTranscriptWindow(ctx, conn, storage.TranscriptWindowRequest{SessionID: fixtureID, Target: storage.TranscriptWindowTarget{Kind: "around", EntryID: &anchor}, MaxEntries: &entryLimit, MaxBytes: &byteLimit, DeferNavigation: true})
	if err != nil || window == nil || window.InvalidCursor || window.Revision < transcriptRevision || len(window.Entries) > int(entryLimit) {
		t.Fatalf("bounded historical entry read: %+v %v", window, err)
	}
	var foundEntry bool
	for _, entry := range window.Entries {
		if entry.Data.Message["id"] == anchor && entry.TurnID != nil && *entry.TurnID == productTurn && entry.AfterMessage == uint32(oldIndex) {
			foundEntry = true
		}
	}
	if !foundEntry {
		t.Fatalf("historical entry is missing or misidentified: %+v", window.Entries)
	}
}
