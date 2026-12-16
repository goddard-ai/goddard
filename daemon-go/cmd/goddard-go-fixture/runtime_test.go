package main

import (
	"bufio"
	"database/sql"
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
	"github.com/gorilla/websocket"
)

func TestFixtureProcessReconnectsStableRuntime(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	hostRoot := filepath.Join(t.TempDir(), "runtime")
	if err := os.Mkdir(hostRoot, 0700); err != nil {
		t.Fatal(err)
	}
	host := exec.Command(binary, "--root", hostRoot, "--namespace", "go-process-e2e", "--enable-fake-codex", "--enable-fake-devin", "--event-stdin")
	stdin, err := host.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := host.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = host.Start(); err != nil {
		t.Fatal(err)
	}
	type socket struct {
		path string
		info os.FileInfo
	}
	var sockets []socket
	t.Cleanup(func() {
		_ = host.Process.Kill()
		_ = host.Wait()
		for _, s := range sockets {
			if info, err := os.Lstat(s.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(s.info, info) {
				_ = os.Remove(s.path)
			}
		}
	})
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
			t.Fatal("runtime fixture did not publish endpoint")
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
		t.Fatal("invalid runtime fixture identity")
	}
	replies := bufio.NewReader(stdout)
	const hostSession = "00000000-0000-4000-8000-000000000042"
	inject := func(event any, selected ...string) {
		t.Helper()
		target := hostSession
		if len(selected) > 0 {
			target = selected[0]
		}
		payload, err := json.Marshal(map[string]any{"sessionId": target, "event": event})
		if err != nil {
			t.Fatal(err)
		}
		if _, err = fmt.Fprintln(stdin, string(payload)); err != nil {
			t.Fatal(err)
		}
		line, err := replies.ReadString('\n')
		if err != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("fixture event: %q %v", line, err)
		}
	}
	root, migrations := prepareFixture(t)
	const parentTask = "00000000-0000-4000-8000-000000000048"
	const switchTask = "00000000-0000-4000-8000-000000000058"
	seed, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := seed.Exec(`INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, parentTask, fixtureProject, "parent", "codex", "idle", 1, 2); err != nil {
		t.Fatal(err)
	}
	parentDetail, err := storage.ProjectSession(storage.SessionColumns{ID: parentTask, ProjectID: fixtureProject, Title: "parent", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2})
	if err != nil {
		t.Fatal(err)
	}
	parentJSON, err := json.Marshal(parentDetail)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := seed.Exec(`INSERT INTO session_details(session_id,data) VALUES(?,?)`, parentTask, string(parentJSON)); err != nil {
		t.Fatal(err)
	}
	if _, err := seed.Exec(`INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, "00000000-0000-4000-8000-000000000054", parentTask, 0, "user", "parent", 1, 0); err != nil {
		t.Fatal(err)
	}
	if _, err := seed.Exec(`INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, switchTask, fixtureProject, "switch", "codex", "idle", 1, 2); err != nil {
		t.Fatal(err)
	}
	switchDetail, err := storage.ProjectSession(storage.SessionColumns{ID: switchTask, ProjectID: fixtureProject, Title: "switch", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2})
	if err != nil {
		t.Fatal(err)
	}
	switchJSON, err := json.Marshal(switchDetail)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = seed.Exec(`INSERT INTO session_details(session_id,data) VALUES(?,?)`, switchTask, string(switchJSON)); err != nil {
		t.Fatal(err)
	}
	if _, err = seed.Exec(`INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, "00000000-0000-4000-8000-000000000059", switchTask, 0, "user", "switch", 1, 0); err != nil {
		t.Fatal(err)
	}
	if _, err := seed.Exec(`UPDATE sessions SET side_chat_of=? WHERE id=?`, parentTask, fixtureSession); err != nil {
		t.Fatal(err)
	}
	if _, err := seed.Exec(`UPDATE session_details SET data=json_set(data,'$.side_chat_of',?) WHERE session_id=?`, parentTask, fixtureSession); err != nil {
		t.Fatal(err)
	}
	if err := seed.Close(); err != nil {
		t.Fatal(err)
	}
	connect := func() (*exec.Cmd, *websocket.Conn) {
		t.Helper()
		cmd, out := startFixture(t, root, migrations, hostRoot, "")
		var ready struct {
			Address      string `json:"address"`
			Experimental bool   `json:"experimental"`
		}
		if err := json.NewDecoder(out).Decode(&ready); err != nil || !ready.Experimental {
			t.Fatalf("fixture readiness: %+v %v", ready, err)
		}
		conn, _, err := websocket.DefaultDialer.Dial("ws://"+ready.Address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		_ = conn.SetReadDeadline(time.Now().Add(10 * time.Second))
		if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
			t.Fatal(err)
		}
		var hello map[string]any
		if err = conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
			t.Fatalf("hello: %+v %v", hello, err)
		}
		return cmd, conn
	}
	sendStart := func(conn *websocket.Conn, requestID, runtime string, selected ...string) {
		t.Helper()
		target := fixtureSession
		if len(selected) > 0 {
			target = selected[0]
		}
		command := map[string]any{"type": "start", "options": map[string]any{"provider": "codex", "binary": "/fixture/provider", "cwd": root, "mode": "autoAcceptEdits", "computerUseEnabled": false}}
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": target, "runtimeId": runtime, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := conn.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == requestID {
				outcome, ok := msg["outcome"].(map[string]any)
				if !ok || outcome["status"] != "ok" {
					t.Fatalf("start: %+v", msg)
				}
				return
			}
		}
	}
	waitActivation := func(conn *websocket.Conn, model string) {
		t.Helper()
		for {
			var msg map[string]any
			if err := conn.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "event" {
				event, _ := msg["event"].(map[string]any)
				if event["kind"] == "configActivated" {
					payload, _ := event["payload"].(map[string]any)
					if payload["model"] != model {
						t.Fatalf("activation: %+v", msg)
					}
					return
				}
			}
		}
	}
	first, client := connect()
	sendStart(client, "00000000-0000-4000-8000-000000000043", hostSession)
	inject(map[string]any{"kind": "configActivated", "revision": 1, "boundary": "immediate", "effective": map[string]any{"provider": "codex", "model": "before-restart", "effort": nil, "options": map[string]any{"codexThreadId": "thread-1"}}})
	waitActivation(client, "before-restart")
	_ = client.Close()
	if err := first.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	_ = first.Wait()
	second, client := connect()
	defer client.Close()
	sendStart(client, "00000000-0000-4000-8000-000000000044", "00000000-0000-4000-8000-000000000045")
	inject(map[string]any{"kind": "configActivated", "revision": 2, "boundary": "immediate", "effective": map[string]any{"provider": "codex", "model": "after-restart", "effort": nil, "options": map[string]any{"codexThreadId": "thread-1"}}})
	waitActivation(client, "after-restart")
	switchExited := false
	request := func(id string, command map[string]any, selected ...string) map[string]any {
		t.Helper()
		target := fixtureSession
		runtime := "00000000-0000-4000-8000-000000000045"
		if len(selected) > 0 {
			target = selected[0]
		}
		if len(selected) > 1 {
			runtime = selected[1]
		}
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": target, "runtimeId": runtime, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := client.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "event" && msg["sessionId"] == switchTask {
				if event, ok := msg["event"].(map[string]any); ok && event["kind"] == "processExited" {
					switchExited = true
				}
			}
			if msg["type"] == "response" && msg["requestId"] == id {
				outcome := msg["outcome"].(map[string]any)
				if outcome["status"] != "ok" {
					t.Fatalf("runtime save request: %+v", outcome)
				}
				return outcome["payload"].(map[string]any)
			}
		}
	}
	snapshot := request("00000000-0000-4000-8000-000000000046", map[string]any{"type": "hydrateSession", "sessionId": fixtureSession})["session"].(map[string]any)
	snapshot["title"] = "runtime save"
	snapshot["updated_at"] = uint64(time.Now().Unix()) + 1
	snapshot["messages"] = []any{}
	saved := request("00000000-0000-4000-8000-000000000047", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{snapshot}})["sessions"].([]any)
	if len(saved) != 1 || len(saved[0].(map[string]any)["messages"].([]any)) == 0 {
		t.Fatal("stable save lost daemon-owned transcript")
	}
	inject(map[string]any{"kind": "configActivated", "revision": 3, "boundary": "immediate", "effective": map[string]any{"provider": "codex", "model": "after-save", "effort": nil, "options": map[string]any{"codexThreadId": "thread-1"}}})
	waitActivation(client, "after-save")
	sendStart(client, "00000000-0000-4000-8000-000000000060", "00000000-0000-4000-8000-000000000061", switchTask)
	const originalRuntime = "00000000-0000-4000-8000-000000000061"
	const originalMessage = "00000000-0000-4000-8000-000000000069"
	request("00000000-0000-4000-8000-000000000070", map[string]any{"type": "prompt", "prompt": "first task", "turnId": "00000000-0000-4000-8000-000000000071", "messageId": originalMessage, "runtimeMode": "autoAcceptEdits"}, switchTask, originalRuntime)
	proofDB, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	var originalJSON string
	if err = proofDB.QueryRow(`SELECT submission_json FROM go_stable_submission_intents WHERE task_id=? AND message_id=?`, switchTask, originalMessage).Scan(&originalJSON); err != nil {
		t.Fatal(err)
	}
	var original storage.StableSubmission
	if err = json.Unmarshal([]byte(originalJSON), &original); err != nil {
		t.Fatal(err)
	}
	inject(map[string]any{"kind": "turnStarted", "turnId": original.RuntimeTurnID, "deliveryId": original.DeliveryID}, originalRuntime)
	inject(map[string]any{"kind": "turnCompleted", "turnId": original.RuntimeTurnID, "result": map[string]any{"turn": map[string]any{"status": "completed"}}}, originalRuntime)
	deadline = time.Now().Add(3 * time.Second)
	for {
		var status string
		var seq int64
		err = proofDB.QueryRow(`SELECT s.status,l.applied_seq FROM sessions s JOIN stable_runtime_links l ON l.session_id=s.id WHERE s.id=?`, switchTask).Scan(&status, &seq)
		if err == nil && status == "idle" && seq >= 2 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("original turn did not checkpoint: %v", err)
		}
		time.Sleep(10 * time.Millisecond)
	}
	switchSession := request("00000000-0000-4000-8000-000000000062", map[string]any{"type": "hydrateSession", "sessionId": switchTask})["session"].(map[string]any)
	history := switchSession["history_generation"]
	if history == nil {
		history = 0
	}
	request("00000000-0000-4000-8000-000000000056", map[string]any{"type": "switchSessionProvider", "request": map[string]any{"source": "codex", "historyGeneration": history, "boundary": map[string]any{"messages": len(switchSession["messages"].([]any)), "blocks": len(switchSession["transcript_blocks"].([]any))}, "configuration": map[string]any{"provider": "devin", "options": map[string]any{"mode": "ask"}}, "handoff": "parent handoff"}}, switchTask)
	for !switchExited {
		var msg map[string]any
		if err := client.ReadJSON(&msg); err != nil {
			t.Fatalf("switch did not publish the runtime exit: %v", err)
		}
		if msg["type"] == "event" && msg["sessionId"] == switchTask {
			if event, ok := msg["event"].(map[string]any); ok && event["kind"] == "processExited" {
				switchExited = true
			}
		}
	}
	checkSwitch, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	var parentLinks int
	if err = checkSwitch.QueryRow(`SELECT count(*) FROM stable_runtime_links WHERE session_id=?`, switchTask).Scan(&parentLinks); err != nil || parentLinks != 0 {
		t.Fatalf("provider switch retained stable link: %d %v", parentLinks, err)
	}
	var proofSeq, eventSeq int64
	if err = proofDB.QueryRow(`SELECT p.applied_seq,json_extract(i.receipt_json,'$.disposition.eventSequence') FROM go_stable_retired_checkpoints p JOIN go_stable_submission_intents i ON i.task_id=p.task_id AND i.runtime_instance=p.runtime_instance AND i.runtime_session_id=p.runtime_session_id AND i.generation=p.generation WHERE i.submit_command_id=?`, original.SubmitCommandID).Scan(&proofSeq, &eventSeq); err != nil || proofSeq < eventSeq || eventSeq == 0 {
		t.Fatalf("completed original turn lacks retirement proof: %d %d %v", proofSeq, eventSeq, err)
	}
	verifyRustRetiredCheckpoint(t, proofDB, switchTask)
	_ = proofDB.Close()
	_ = checkSwitch.Close()
	switchSession = request("00000000-0000-4000-8000-000000000057", map[string]any{"type": "hydrateSession", "sessionId": switchTask})["session"].(map[string]any)
	if switchSession["provider"] != "devin" || switchSession["pending_provider_context"] != "parent handoff" {
		t.Fatalf("provider switch was not saved: %+v", switchSession)
	}
	const newRuntime = "00000000-0000-4000-8000-000000000063"
	const promptID = "00000000-0000-4000-8000-000000000064"
	const turnID = "00000000-0000-4000-8000-000000000065"
	requestRuntime := func(id string, command map[string]any) {
		t.Helper()
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": switchTask, "runtimeId": newRuntime, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := client.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == id {
				if msg["outcome"].(map[string]any)["status"] != "ok" {
					t.Fatalf("new provider request: %+v", msg)
				}
				return
			}
		}
	}
	requestRuntime("00000000-0000-4000-8000-000000000066", map[string]any{"type": "start", "options": map[string]any{"provider": "devin", "binary": "/fixture/provider", "cwd": root, "mode": "ask", "computerUseEnabled": false}})
	requestRuntime("00000000-0000-4000-8000-000000000067", map[string]any{"type": "prompt", "prompt": "continue", "turnId": turnID, "messageId": promptID, "runtimeMode": "ask"})
	checkHandoff, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	var submissionJSON, promptText string
	if err = checkHandoff.QueryRow(`SELECT submission_json FROM go_stable_submission_intents WHERE task_id=? AND message_id=?`, switchTask, promptID).Scan(&submissionJSON); err != nil {
		t.Fatal(err)
	}
	var submission storage.StableSubmission
	if err = json.Unmarshal([]byte(submissionJSON), &submission); err != nil || submission.Input != "parent handoff\n\ncontinue" {
		t.Fatalf("provider handoff was not delivered: %+v %v", submission, err)
	}
	if err = checkHandoff.QueryRow(`SELECT content FROM messages WHERE session_id=? AND id=?`, switchTask, promptID).Scan(&promptText); err != nil || promptText != "continue" {
		t.Fatalf("transcript contains handoff: %q %v", promptText, err)
	}
	before := request("00000000-0000-4000-8000-000000000068", map[string]any{"type": "hydrateSession", "sessionId": switchTask})["session"].(map[string]any)
	if before["pending_provider_context"] != "parent handoff" {
		t.Fatal("handoff cleared before provider accepted the turn")
	}
	inject(map[string]any{"kind": "turnStarted", "turnId": submission.RuntimeTurnID, "deliveryId": submission.DeliveryID}, newRuntime)
	deadline = time.Now().Add(3 * time.Second)
	for {
		var detail string
		err = checkHandoff.QueryRow(`SELECT data FROM session_details WHERE session_id=?`, switchTask).Scan(&detail)
		if err == nil && !strings.Contains(detail, "pending_provider_context") {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("accepted handoff was not cleared: %v", err)
		}
		time.Sleep(10 * time.Millisecond)
	}
	_ = checkHandoff.Close()
	sendStart(client, "00000000-0000-4000-8000-000000000052", "00000000-0000-4000-8000-000000000053", parentTask)
	parent := request("00000000-0000-4000-8000-000000000049", map[string]any{"type": "hydrateSession", "sessionId": parentTask})["session"].(map[string]any)
	parent["archived_at"] = uint64(time.Now().Unix())
	parent["updated_at"] = uint64(time.Now().Unix()) + 2
	archived := request("00000000-0000-4000-8000-000000000050", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{parent}})["sessions"].([]any)
	if len(archived) != 1 {
		t.Fatal("archive reply omitted parent")
	}
	removed := request("00000000-0000-4000-8000-000000000051", map[string]any{"type": "hydrateSession", "sessionId": fixtureSession})["session"]
	if removed != nil {
		t.Fatal("archived side chat remained in catalog")
	}
	cancelID := "00000000-0000-4000-8000-000000000055"
	if err := client.WriteJSON(map[string]any{"type": "request", "requestId": cancelID, "sessionId": fixtureSession, "runtimeId": "00000000-0000-4000-8000-000000000045", "command": map[string]any{"type": "cancel"}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err := client.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] == "response" && response["requestId"] == cancelID {
			if response["outcome"].(map[string]any)["status"] != "error" {
				t.Fatal("archived side chat retained its runtime route")
			}
			break
		}
	}
	// Rust's stable begin_shutdown detaches its controller but leaves the host
	// session alive; provider deletion is a separate explicit operation.
	inject(map[string]any{"kind": "configActivated", "revision": 4, "boundary": "immediate", "effective": map[string]any{"provider": "codex", "model": "after-detach", "effort": nil, "options": map[string]any{"codexThreadId": "thread-1"}}})
	check, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	var linkCount int
	if err := check.QueryRow(`SELECT count(*) FROM stable_runtime_links WHERE session_id=?`, fixtureSession).Scan(&linkCount); err != nil || linkCount != 1 {
		t.Fatalf("stable link after detach: %d %v", linkCount, err)
	}
	_ = check.Close()
	if err := host.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	exited := make(chan error, 1)
	go func() { exited <- second.Wait() }()
	select {
	case err := <-exited:
		if err == nil {
			t.Fatal("fixture stayed successful after losing runtime supervision")
		}
	case <-time.After(10 * time.Second):
		t.Fatal("fixture did not stop after losing runtime supervision")
	}
}
