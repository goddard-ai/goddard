//go:build darwin || linux

package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/gorilla/websocket"
)

// This exercises the production host and its actual Codex adapter with a
// deterministic app-server peer. No provider credentials or network are used.
func TestFixtureProcessWithProductionCodexHost(t *testing.T) {
	t.Run("user steer", func(t *testing.T) { testProductionCodexHost(t, true) })
	t.Run("provider control", func(t *testing.T) { testProductionCodexHost(t, false) })
}

func testProductionCodexHost(t *testing.T, steer bool) {
	hostBinary := os.Getenv("GODDARD_RUNTIME_HOST_BINARY")
	if hostBinary == "" {
		t.Skip("set GODDARD_RUNTIME_HOST_BINARY to the production runtime host")
	}
	t.Setenv("GODDARD_AGENT_TOKEN", "synthetic-agent-token")
	t.Setenv("GODDARD_DAEMON_ADDRESS", "synthetic-daemon-address")
	root, migrations := prepareFixture(t)
	hostRoot := filepath.Join(t.TempDir(), "runtime")
	codexFixture, err := os.ReadFile("../../../crates/waku-runtime-codex/tests/app_server_fixture.py")
	if err != nil {
		t.Fatal(err)
	}
	codexBinary := filepath.Join(root, "codex-fixture")
	if err = os.WriteFile(codexBinary, codexFixture, 0700); err != nil {
		t.Fatal(err)
	}
	drainFixtureHostOnCleanup(t, hostBinary, hostRoot)
	connect := func() (*exec.Cmd, *websocket.Conn) {
		t.Helper()
		cmd, stdout := startFixture(t, root, migrations, hostRoot, "", hostBinary)
		var ready struct {
			Address      string `json:"address"`
			Experimental bool   `json:"experimental"`
		}
		if err := json.NewDecoder(stdout).Decode(&ready); err != nil || !ready.Experimental {
			t.Fatalf("fixture readiness: %+v %v", ready, err)
		}
		client, _, err := websocket.DefaultDialer.Dial("ws://"+ready.Address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		_ = client.SetReadDeadline(time.Now().Add(15 * time.Second))
		if err = client.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
			t.Fatal(err)
		}
		var hello map[string]any
		if err = client.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
			t.Fatalf("hello: %+v %v", hello, err)
		}
		return cmd, client
	}
	const runtime = "00000000-0000-4000-8000-000000000042"
	send := func(client *websocket.Conn, requestID, runtimeID string, command map[string]any) []map[string]any {
		t.Helper()
		var observed []map[string]any
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": runtimeID, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var item map[string]any
			if err := client.ReadJSON(&item); err != nil {
				t.Fatal(err)
			}
			if item["type"] == "event" {
				observed = append(observed, item)
			}
			if item["type"] == "response" && item["requestId"] == requestID {
				outcome, ok := item["outcome"].(map[string]any)
				if !ok || outcome["status"] != "ok" {
					t.Fatalf("command response: %+v", item)
				}
				if command["type"] == "start" || command["type"] == "attachSession" {
					payload, _ := outcome["payload"].(map[string]any)
					if payload["supportsSteer"] != true {
						t.Fatalf("missing user steer capability: %v", payload)
					}
				}
				if command["type"] == "applyOptions" {
					payload, ok := outcome["payload"].(map[string]any)
					if !ok || payload["applied"] != true {
						t.Fatalf("configuration was not accepted: %+v", item)
					}
				}
				return observed
			}
		}
	}
	options := map[string]any{"provider": "codex", "binary": codexBinary, "cwd": root, "mode": "autoAcceptEdits", "computerUseEnabled": false}
	first, client := connect()
	send(client, "00000000-0000-4000-8000-000000000043", runtime, map[string]any{"type": "start", "options": options})
	if steer {
		const submission = "00000000-0000-4000-8000-000000000081"
		const product = "00000000-0000-4000-8000-000000000082"
		call := func(id, rt string, cmd map[string]any) []map[string]any {
			return send(client, "00000000-0000-4000-8000-0000000000"+id, rt, cmd)
		}
		call("70", runtime, map[string]any{"type": "attachSession"})
		wait := func(events []map[string]any, kind string) map[string]any {
			t.Helper()
			for {
				var item map[string]any
				if len(events) > 0 {
					item = events[0]
					events = events[1:]
				} else if err := client.ReadJSON(&item); err != nil {
					t.Fatalf("waiting for %s: %v", kind, err)
				}
				event, _ := item["event"].(map[string]any)
				if event["kind"] == kind {
					payload, _ := event["payload"].(map[string]any)
					return payload
				}
				if event["kind"] == "error" || event["kind"] == "steerRejected" {
					t.Fatalf("unexpected event: %+v", event)
				}
			}
		}
		wait(call("71", runtime, map[string]any{"type": "prompt", "prompt": "cancel", "turnId": product}), "turnStarted")
		rejected := wait(call("72", runtime, map[string]any{"type": "steer", "prompt": "refuse-steer"}), "steerRejected")
		if rejected["message"] != "refuse-steer" {
			t.Fatalf("wrong rejection: %+v", rejected)
		}
		hidden := wait(call("73", runtime, map[string]any{"type": "steer", "prompt": "hidden note", "hidden": true}), "steerAccepted")
		if hidden["hidden"] != true || hidden["submissionId"] != nil {
			t.Fatalf("hidden steer: %+v", hidden)
		}
		visible := map[string]any{"type": "steer", "prompt": "visible note", "queuedMessage": map[string]any{"id": submission, "content": "visible note", "created_at": 4}}
		db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=1000")
		if err != nil {
			t.Fatal(err)
		}
		defer db.Close()
		// Force acceptance to survive exclusively in the host journal.
		if _, err = db.Exec(`CREATE TRIGGER fail_steer_write BEFORE INSERT ON messages WHEN NEW.content='visible note' BEGIN SELECT RAISE(ABORT,'injected steer failure'); END`); err != nil {
			t.Fatal(err)
		}
		call("74", runtime, visible)
		_ = client.Close()
		if err = first.Process.Kill(); err != nil {
			t.Fatal(err)
		}
		_ = first.Wait()
		var queued, persisted int
		if err = db.QueryRow(`SELECT json_array_length(data,'$.queued_messages'),(SELECT count(*) FROM messages WHERE id=?) FROM session_details WHERE session_id=?`, submission, fixtureSession).Scan(&queued, &persisted); err != nil || queued != 2 || persisted != 0 {
			t.Fatalf("before restart: queued=%d persisted=%d err=%v", queued, persisted, err)
		}
		if _, err = db.Exec("DROP TRIGGER fail_steer_write"); err != nil {
			t.Fatal(err)
		}
		_, client = connect()
		defer client.Close()
		const replacement = "00000000-0000-4000-8000-000000000083"
		call("75", replacement, map[string]any{"type": "start", "options": options})
		deadline := time.Now().Add(5 * time.Second)
		for {
			var accepted, hidden int
			err = db.QueryRow(`SELECT count(CASE WHEN id=? AND turn_id=? AND content='visible note' THEN 1 END),count(CASE WHEN content='hidden note' THEN 1 END) FROM messages WHERE session_id=?`, submission, product, fixtureSession).Scan(&accepted, &hidden)
			if err != nil || hidden != 0 || time.Now().After(deadline) {
				t.Fatalf("restored steer rows accepted=%d hidden=%d err=%v", accepted, hidden, err)
			}
			if accepted == 1 {
				break
			}
			time.Sleep(20 * time.Millisecond)
		}
		var kept string
		if err = db.QueryRow(`SELECT json_array_length(data,'$.queued_messages'),json_extract(data,'$.queued_messages[0].content') FROM session_details WHERE session_id=?`, fixtureSession).Scan(&queued, &kept); err != nil || queued != 1 || kept != "refuse-steer" {
			t.Fatalf("queue after replay: %d %q err=%v", queued, kept, err)
		}
		call("76", replacement, visible)
		log, err := os.ReadFile(filepath.Join(root, "received.jsonl"))
		if err != nil || strings.Count(string(log), `"method": "turn/steer"`) != 3 || strings.Count(string(log), `"method": "turn/start"`) != 1 {
			t.Fatal("steer was lost or redelivered")
		}
		return
	}
	var inherited []string
	environment, err := os.ReadFile(filepath.Join(root, "provider-environment.json"))
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(environment, &inherited); err != nil {
		t.Fatal(err)
	}
	names := make(map[string]bool, len(inherited))
	for _, name := range inherited {
		names[name] = true
	}
	if names["GODDARD_AGENT_TOKEN"] || names["GODDARD_DAEMON_ADDRESS"] || names["GODDARD_DAEMON_TOKEN"] {
		t.Fatalf("unexpected provider environment names: %v", inherited)
	}
	turn, message := "00000000-0000-4000-8000-000000000044", "00000000-0000-4000-8000-000000000045"
	badRequest := "00000000-0000-4000-8000-000000000052"
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": badRequest, "sessionId": fixtureSession, "runtimeId": runtime, "command": map[string]any{"type": "promptWithConfiguration", "prompt": "must-not-run", "configuration": map[string]any{"provider": "devin", "options": map[string]any{"mode": "autoAcceptEdits"}}}}); err != nil {
		t.Fatal(err)
	}
	for {
		var item map[string]any
		if err = client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		if item["type"] == "response" && item["requestId"] == badRequest {
			outcome := item["outcome"].(map[string]any)
			detail, _ := outcome["error"].(map[string]any)
			if outcome["status"] != "error" || detail["code"] != "configurationRejected" {
				t.Fatalf("provider mismatch: %+v", item)
			}
			break
		}
	}
	checkDB, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	goal := func(suffix string, operation map[string]any, want string) {
		t.Helper()
		cmd := map[string]any{"type": "goal", "operation": operation}
		var events []map[string]any
		if suffix == "" {
			if err := client.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-0000-0000-000000000000", "sessionId": fixtureSession, "runtimeId": runtime, "command": cmd}); err != nil {
				t.Fatal(err)
			}
		} else {
			events = send(client, "00000000-0000-4000-8000-0000000000"+suffix, runtime, cmd)
		}
		for _, item := range events {
			event, _ := item["event"].(map[string]any)
			if event["kind"] == "error" {
				t.Fatalf("goal command: %v", event["payload"])
			}
		}
		deadline := time.Now().Add(5 * time.Second)
		for {
			var state string
			var turns int
			err := checkDB.QueryRow(`SELECT coalesce(json_extract(data,'$.thread_goal.objective')||':'||json_extract(data,'$.thread_goal.status')||':'||json_extract(data,'$.thread_goal.tokensUsed'),''),
			(SELECT count(*) FROM transcript_turns WHERE session_id=?) FROM session_details WHERE session_id=?`, fixtureSession, fixtureSession).Scan(&state, &turns)
			if err != nil || turns != 0 || time.Now().After(deadline) {
				t.Fatalf("idle goal %s: state=%q want=%q turns=%d err=%v", suffix, state, want, turns, err)
			}
			if state == want {
				break
			}
			time.Sleep(20 * time.Millisecond)
		}
	}
	goal("", map[string]any{"kind": "set", "objective": "first", "replace": false}, "first:active:17")
	goal("", map[string]any{"kind": "set", "status": "paused", "replace": false}, "first:paused:17")
	goal("62", map[string]any{"kind": "refresh"}, "first:paused:42")
	for range 2 {
		goal("63", map[string]any{"kind": "set", "objective": "replacement", "replace": true}, "replacement:active:17")
	}
	goal("64", map[string]any{"kind": "clear"}, "")
	requests, err := os.ReadFile(filepath.Join(root, "received.jsonl"))
	if err != nil || strings.Count(string(requests), `"method": "thread/goal/clear"`) != 2 || strings.Count(string(requests), `"method": "thread/goal/set"`) != 3 {
		t.Fatal("goal replacement was not applied exactly once")
	}
	// The fixture starts with one saved user message. Compact must not add a second.
	send(client, "00000000-0000-4000-8000-000000000053", runtime, map[string]any{"type": "compact"})
	compactDeadline := time.Now().Add(5 * time.Second)
	for {
		var cards, completed, prompts int
		err = checkDB.QueryRow(`SELECT count(*),count(CASE WHEN json_extract(t.data,'$.status')='completed' AND e.compact LIKE '%Compacted context%' THEN 1 END),
			(SELECT count(*) FROM messages WHERE session_id=? AND role='user')
			FROM transcript_entries e JOIN transcript_turns t USING(session_id,turn_id)
			WHERE e.session_id=? AND e.compact LIKE '%compact-item%'`, fixtureSession, fixtureSession).Scan(&cards, &completed, &prompts)
		if err != nil || cards > 1 || prompts != 1 || time.Now().After(compactDeadline) {
			t.Fatalf("native compaction cards=%d completed=%d prompts=%d err=%v", cards, completed, prompts, err)
		}
		if completed == 1 {
			break
		}
		time.Sleep(20 * time.Millisecond)
	}
	// A refused RPC has no native turn/completed notice. It must settle
	// the saved turn and let the configured prompt below run.
	send(client, "00000000-0000-4000-8000-000000000055", runtime, map[string]any{"type": "compact"})
	compactDeadline = time.Now().Add(5 * time.Second)
	for {
		var failed int
		err = checkDB.QueryRow(`SELECT count(*) FROM transcript_turns WHERE session_id=? AND json_extract(data,'$.status')='failed'`, fixtureSession).Scan(&failed)
		if err != nil || time.Now().After(compactDeadline) {
			t.Fatalf("refused compaction did not settle: %d %v", failed, err)
		}
		if failed == 1 {
			break
		}
		time.Sleep(20 * time.Millisecond)
	}
	var rejectedCount int
	err = checkDB.QueryRow(`SELECT count(*) FROM messages WHERE session_id=? AND content=?`, fixtureSession, "must-not-run").Scan(&rejectedCount)
	_ = checkDB.Close()
	if err != nil || rejectedCount != 0 {
		t.Fatalf("rejected prompt was persisted: count=%d err=%v", rejectedCount, err)
	}
	observed := send(client, "00000000-0000-4000-8000-000000000046", runtime, map[string]any{"type": "promptWithConfiguration", "prompt": "callbacks", "turnId": turn, "messageId": message, "configuration": map[string]any{"provider": "codex", "options": map[string]any{"mode": "autoAcceptEdits", "model": "fixture-selected"}}})
	foundError := func(item map[string]any) bool {
		if item["type"] != "event" {
			return false
		}
		event, _ := item["event"].(map[string]any)
		return event["kind"] == "error" && event["payload"] == "provider tool is waiting for the unqualified product bridge"
	}
	seen := false
	for _, item := range observed {
		seen = seen || foundError(item)
	}
	for !seen {
		var item map[string]any
		if err := client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		seen = foundError(item)
	}
	// The callback turn is still open even though its tool failed.
	const busyRequest = "00000000-0000-4000-8000-000000000054"
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": busyRequest, "sessionId": fixtureSession, "runtimeId": runtime, "command": map[string]any{"type": "compact"}}); err != nil {
		t.Fatal(err)
	}
	for {
		var item map[string]any
		if err = client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		if item["type"] == "response" && item["requestId"] == busyRequest {
			if item["outcome"].(map[string]any)["status"] != "error" {
				t.Fatal("compacted an active turn")
			}
			break
		}
	}
	received, err := os.ReadFile(filepath.Join(root, "received.jsonl"))
	if strings.Count(string(received), `"method": "thread/compact/start"`) != 2 || strings.Count(string(received), `"method": "turn/start"`) != 1 {
		t.Fatal("expected two native compact requests and one normal prompt")
	}
	if err != nil || !strings.Contains(string(received), `"model": "fixture-selected"`) {
		t.Fatalf("selected model did not reach provider: %v", err)
	}
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	var savedStatus string
	var savedErrors int
	err = db.QueryRow(`SELECT status, (SELECT count(*) FROM messages WHERE session_id=? AND role='system' AND content=?) FROM sessions WHERE id=?`, fixtureSession, "provider tool is waiting for the unqualified product bridge", fixtureSession).Scan(&savedStatus, &savedErrors)
	_ = db.Close()
	if err != nil || savedStatus != "failed" || savedErrors != 1 {
		t.Fatalf("tool error checkpoint: status=%q messages=%d err=%v", savedStatus, savedErrors, err)
	}
	endpoint, err := runtimeipc.ReadEndpoint(hostRoot)
	if err != nil {
		t.Fatal(err)
	}
	_ = client.Close()
	if err = first.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	_ = first.Wait()
	db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(`CREATE TRIGGER fail_restored_error BEFORE INSERT ON messages WHEN NEW.role='system' BEGIN SELECT RAISE(ABORT, 'injected restored write failure'); END`); err != nil {
		t.Fatal(err)
	}
	_ = db.Close()
	second, nextClient := connect()
	client = nextClient
	defer client.Close()
	const reattached = "00000000-0000-4000-8000-000000000047"
	failedID := "00000000-0000-4000-8000-000000000050"
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": failedID, "sessionId": fixtureSession, "runtimeId": reattached, "command": map[string]any{"type": "start", "options": options}}); err != nil {
		t.Fatal(err)
	}
	for {
		var item map[string]any
		if err = client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		if foundError(item) {
			t.Fatal("restored error was published before the failed checkpoint")
		}
		if item["type"] == "response" && item["requestId"] == failedID {
			outcome, ok := item["outcome"].(map[string]any)
			if !ok || outcome["status"] != "error" {
				t.Fatalf("failed restored checkpoint: %+v", item)
			}
			break
		}
	}
	db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	var routeState, routeRuntime string
	if err = db.QueryRow(`SELECT state,daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, fixtureSession).Scan(&routeState, &routeRuntime); err != nil || routeState != "preparing" || routeRuntime != reattached {
		t.Fatalf("failed replacement route: %q %q %v", routeState, routeRuntime, err)
	}
	if _, err = db.Exec(`DROP TRIGGER fail_restored_error`); err != nil {
		t.Fatal(err)
	}
	_ = db.Close()
	restored := send(client, "00000000-0000-4000-8000-000000000048", reattached, map[string]any{"type": "start", "options": options})
	seen = false
	for _, item := range restored {
		seen = seen || foundError(item)
	}
	for !seen {
		var item map[string]any
		if err := client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		seen = foundError(item)
	}
	db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	err = db.QueryRow(`SELECT status, (SELECT count(*) FROM messages WHERE session_id=? AND role='system' AND content=?) FROM sessions WHERE id=?`, fixtureSession, "provider tool is waiting for the unqualified product bridge", fixtureSession).Scan(&savedStatus, &savedErrors)
	if err == nil {
		err = db.QueryRow(`SELECT state,daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, fixtureSession).Scan(&routeState, &routeRuntime)
		if err == nil && (routeState != "active" || routeRuntime != reattached) {
			t.Fatalf("replacement route: %q %q", routeState, routeRuntime)
		}
	}
	_ = db.Close()
	if err != nil || savedStatus != "failed" || savedErrors != 2 {
		t.Fatalf("restored tool error checkpoint: status=%q messages=%d err=%v", savedStatus, savedErrors, err)
	}
	after, err := runtimeipc.ReadEndpoint(hostRoot)
	if err != nil || after.Instance != endpoint.Instance || after.PID != endpoint.PID {
		t.Fatalf("host changed during reattachment: %+v %v", after, err)
	}
	send(client, "00000000-0000-4000-8000-000000000049", reattached, map[string]any{"type": "cancel"})
	deadline := time.Now().Add(5 * time.Second)
	for {
		received, err := os.ReadFile(filepath.Join(root, "received.jsonl"))
		if err == nil && strings.Contains(string(received), `"method": "turn/interrupt"`) {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("reattached cancellation did not reach the provider")
		}
		time.Sleep(20 * time.Millisecond)
	}
	starts, err := os.ReadFile(filepath.Join(root, "provider-starts.txt"))
	if err != nil || len(strings.Fields(string(starts))) != 1 {
		t.Fatalf("provider was not preserved across restart: %q %v", starts, err)
	}
	if rustBinary := os.Getenv("GODDARD_RUST_DAEMON_BINARY"); rustBinary != "" {
		_ = client.Close()
		if err = second.Process.Kill(); err != nil {
			t.Fatal(err)
		}
		_ = second.Wait()
		db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
		if err != nil {
			t.Fatal(err)
		}
		// Prepare a real task-scoped discussion before the old daemon starts.
		if _, err = db.Exec(`UPDATE projects SET path=? WHERE id=?`, root, fixtureProject); err != nil {
			t.Fatal(err)
		}
		wireframe, err := os.ReadFile("../../../crates/waku-protocol/tests/fixtures/tasks.wireframe.html")
		if err != nil {
			t.Fatal(err)
		}
		if err = os.WriteFile(filepath.Join(root, "design.wireframe.html"), wireframe, 0600); err != nil {
			t.Fatal(err)
		}
		settingsPath := filepath.Join(root, "settings.json")
		settings := map[string]any{}
		if raw, readErr := os.ReadFile(settingsPath); readErr == nil {
			if err = json.Unmarshal(raw, &settings); err != nil {
				t.Fatal(err)
			}
		} else if !os.IsNotExist(readErr) {
			t.Fatal(readErr)
		}
		settings["wireframes_experiment_enabled"] = true
		rawSettings, err := json.Marshal(settings)
		if err != nil {
			t.Fatal(err)
		}
		if err = os.WriteFile(settingsPath, rawSettings, 0600); err != nil {
			t.Fatal(err)
		}
		// Track Rust startup's global writes independently of the route fence.
		if _, err = db.Exec(`CREATE TABLE route_test_boss_writes (n INTEGER)`); err != nil {
			t.Fatal(err)
		}
		for _, table := range []string{"boss_coordinator", "boss_payloads", "boss_records"} {
			for _, op := range []string{"INSERT", "UPDATE", "DELETE"} {
				query := fmt.Sprintf("CREATE TRIGGER route_test_%s_%s AFTER %s ON %s BEGIN INSERT INTO route_test_boss_writes VALUES (1); END", table, op, op, table)
				if _, err = db.Exec(query); err != nil {
					t.Fatal(err)
				}
			}
		}
		// Model the last certified Go binding immediately before rollback.
		if _, err = db.Exec(`UPDATE go_stable_daemon_routes SET state='active' WHERE task_id=?`, fixtureSession); err != nil {
			t.Fatal(err)
		}
		_ = db.Close()
		rustCtx, cancelRust := context.WithTimeout(context.Background(), 20*time.Second)
		defer cancelRust()
		rust := exec.CommandContext(rustCtx, rustBinary, "--bind", "127.0.0.1:0")
		rust.Env = []string{"HOME=" + root, "PATH=/usr/bin:/bin", "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-secret"}
		out, err := rust.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		if err = rust.Start(); err != nil {
			t.Fatal(err)
		}
		defer func() { _ = rust.Process.Kill(); _ = rust.Wait() }()
		var ready struct {
			Address string `json:"address"`
		}
		if err = json.NewDecoder(out).Decode(&ready); err != nil || ready.Address == "" {
			t.Fatalf("Rust rollback readiness: %v", err)
		}
		rollback, _, err := websocket.DefaultDialer.Dial("ws://"+ready.Address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		defer rollback.Close()
		_ = rollback.SetReadDeadline(time.Now().Add(15 * time.Second))
		if err = rollback.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
			t.Fatal(err)
		}
		var hello map[string]any
		if err = rollback.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
			t.Fatalf("rollback hello: %v", err)
		}
		db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
		if err != nil {
			t.Fatal(err)
		}
		err = db.QueryRow(`SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, fixtureSession).Scan(&routeState)
		if err != nil || routeState != "invalid" {
			t.Fatalf("Rust startup retained a valid route: %q %v", routeState, err)
		}
		var bossWrites int
		if err = db.QueryRow(`SELECT count(*) FROM route_test_boss_writes`).Scan(&bossWrites); err != nil || bossWrites == 0 {
			t.Fatalf("Rust startup did not write Boss state: %d %v", bossWrites, err)
		}
		// Re-establish a synthetic certificate for the independent checks below.
		if _, err = db.Exec(`UPDATE go_stable_daemon_routes SET state='active' WHERE task_id=?`, fixtureSession); err != nil {
			t.Fatal(err)
		}
		_ = db.Close()
		// Observe the old daemon's task-table writes separately: this check
		// only proves the project fence if the save leaves those rows alone.
		db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
		if err != nil {
			t.Fatal(err)
		}
		if _, err = db.Exec(`CREATE TABLE route_test_task_writes (n INTEGER)`); err != nil {
			t.Fatal(err)
		}
		for _, table := range []string{"sessions", "session_details", "messages", "transcript_heads", "transcript_entries", "transcript_payloads", "transcript_turns", "stable_runtime_links", "stable_runtime_receipts"} {
			for _, op := range []string{"INSERT", "UPDATE", "DELETE"} {
				query := fmt.Sprintf("CREATE TRIGGER route_test_%s_%s AFTER %s ON %s BEGIN INSERT INTO route_test_task_writes VALUES (1); END", table, op, op, table)
				if _, err = db.Exec(query); err != nil {
					t.Fatal(err)
				}
			}
		}
		_ = db.Close()
		send(rollback, "00000000-0000-4000-8000-000000000053", "00000000-0000-0000-0000-000000000000", map[string]any{"type": "wireframeComments", "path": "design.wireframe.html", "operation": map[string]any{"type": "add", "screen": "tasks", "anchor": "task-sidebar", "body": "Keep this visible", "key": "fixture-comment"}})
		db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
		if err != nil {
			t.Fatal(err)
		}
		var discussionRows, taskWrites int
		if err = db.QueryRow(`SELECT count(*) FROM wireframe_discussions WHERE task_id=?`, fixtureSession).Scan(&discussionRows); err != nil || discussionRows != 1 {
			t.Fatalf("Rust discussion: %d %v", discussionRows, err)
		}
		if err = db.QueryRow(`SELECT count(*) FROM route_test_task_writes`).Scan(&taskWrites); err != nil || taskWrites != 0 {
			t.Fatalf("discussion touched task tables: %d %v", taskWrites, err)
		}
		if err = db.QueryRow(`SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, fixtureSession).Scan(&routeState); err != nil || routeState != "dirty" {
			t.Fatalf("Rust discussion retained active route: %q %v", routeState, err)
		}
		// Re-establish the synthetic certificate to test project writes separately.
		if _, err = db.Exec(`UPDATE go_stable_daemon_routes SET state='active' WHERE task_id=?`, fixtureSession); err != nil {
			t.Fatal(err)
		}
		_ = db.Close()
		project := map[string]any{"id": fixtureProject, "name": "Changed fixture", "path": "/fixture", "created_at": 1}
		send(rollback, "00000000-0000-4000-8000-000000000052", "00000000-0000-0000-0000-000000000000", map[string]any{"type": "saveTaskState", "projects": []any{project}, "liveSessionIds": []string{fixtureSession}, "sessions": []any{}})
		db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
		if err != nil {
			t.Fatal(err)
		}
		var writes int
		var projectName string
		if err = db.QueryRow(`SELECT name FROM projects WHERE id=?`, fixtureProject).Scan(&projectName); err != nil || projectName != "Changed fixture" {
			t.Fatalf("Rust project save: %q %v", projectName, err)
		}
		if err = db.QueryRow(`SELECT count(*) FROM route_test_task_writes`).Scan(&writes); err != nil || writes != 0 {
			t.Fatalf("project save changed task tables: %d %v", writes, err)
		}
		if err = db.QueryRow(`SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, fixtureSession).Scan(&routeState); err != nil || routeState != "dirty" {
			t.Fatalf("Rust project save retained active route: %q %v", routeState, err)
		}
		// Model a separately certified route to retain the existing deletion check.
		if _, err = db.Exec(`UPDATE go_stable_daemon_routes SET state='active' WHERE task_id=?`, fixtureSession); err != nil {
			t.Fatal(err)
		}
		_ = db.Close()
		send(rollback, "00000000-0000-4000-8000-000000000051", "00000000-0000-0000-0000-000000000000", map[string]any{"type": "removeSession"})
		db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
		if err != nil {
			t.Fatal(err)
		}
		err = db.QueryRow(`SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, fixtureSession).Scan(&routeState)
		_ = db.Close()
		if err != nil && err != sql.ErrNoRows {
			t.Fatal(err)
		}
		if err == nil && routeState != "dirty" {
			t.Fatalf("Rust deletion retained active Go route: %q", routeState)
		}
	}
}

// Register before startFixture so its daemon is gone before draining the
// standalone host. A drain response precedes the final journal and socket
// cleanup. Wait for the Rust host to relinquish its namespace lock.
func drainFixtureHostOnCleanup(t *testing.T, binary, root string) {
	t.Helper()
	t.Cleanup(func() {
		ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
		defer cancel()
		drained := false
		for ctx.Err() == nil {
			if !drained {
				cmd := exec.CommandContext(ctx, binary, "drain", "--root", root, "--namespace", "go-process-e2e", "--policy", "forced")
				out, err := cmd.Output()
				drained = err == nil && strings.Contains(string(out), `"report":"drained"`)
			}
			lock, err := os.OpenFile(filepath.Join(root, "runtime.lock"), os.O_RDWR, 0)
			if os.IsNotExist(err) {
				return
			}
			if err != nil {
				t.Error(err)
				return
			}
			err = syscall.Flock(int(lock.Fd()), syscall.LOCK_EX|syscall.LOCK_NB)
			lock.Close()
			if err == nil {
				return
			}
			if err != syscall.EWOULDBLOCK && err != syscall.EINTR {
				t.Error(err)
				return
			}
			time.Sleep(25 * time.Millisecond)
		}
		t.Error("test runtime host did not release runtime.lock")
	})
}
