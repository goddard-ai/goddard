//go:build darwin || linux

package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/gorilla/websocket"
)

// The isolated Go daemon provisions a real scoped CLI during a real
// WebSocket start, using the production host and a deterministic Codex peer.
func TestFixtureProcessStartsAgentIngress(t *testing.T) {
	host, helper := os.Getenv("GODDARD_RUNTIME_HOST_BINARY"), os.Getenv("GODDARD_AGENT_CLI_BINARY")
	if host == "" || helper == "" {
		t.Skip("set runtime host and agent CLI binaries")
	}
	root, migrations := prepareFixture(t)
	setupDB, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err = setupDB.Exec(`UPDATE sessions SET agent_rename_allowed=1 WHERE id=?`, fixtureSession); err != nil {
		t.Fatal(err)
	}
	if err = setupDB.Close(); err != nil {
		t.Fatal(err)
	}
	hostRoot := filepath.Join(t.TempDir(), "runtime")
	fixture, err := os.ReadFile("../../../crates/waku-runtime-codex/tests/app_server_fixture.py")
	if err != nil {
		t.Fatal(err)
	}
	provider := filepath.Join(root, "codex-fixture")
	if err = os.WriteFile(provider, fixture, 0700); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
		defer cancel()
		for ctx.Err() == nil {
			cmd := exec.CommandContext(ctx, host, "drain", "--root", hostRoot, "--namespace", "go-process-e2e", "--policy", "forced")
			out, err := cmd.Output()
			if err == nil && strings.Contains(string(out), `"report":"drained"`) {
				return
			}
			if _, err = runtimeipc.ReadEndpoint(hostRoot); err != nil {
				return
			}
			time.Sleep(50 * time.Millisecond)
		}
		t.Error("test runtime host did not drain")
	})
	first, stdout := startFixture(t, root, migrations, hostRoot, "", host, helper)
	var ready struct {
		Address string `json:"address"`
	}
	if err = json.NewDecoder(stdout).Decode(&ready); err != nil {
		t.Fatal(err)
	}
	ws, _, err := websocket.DefaultDialer.Dial("ws://"+ready.Address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	_ = ws.SetReadDeadline(time.Now().Add(15 * time.Second))
	if err = ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
		t.Fatal(err)
	}
	var response map[string]any
	if err = ws.ReadJSON(&response); err != nil {
		t.Fatal(err)
	}
	id := "00000000-0000-4000-8000-000000000042"
	command := map[string]any{"type": "start", "options": map[string]any{"provider": "codex", "binary": provider, "cwd": root, "mode": "autoAcceptEdits", "computerUseEnabled": false}}
	if err = ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": id, "command": command}); err != nil {
		t.Fatal(err)
	}
	for {
		if err = ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] == "response" && response["requestId"] == id {
			out := response["outcome"].(map[string]any)
			if out["status"] != "ok" {
				t.Fatalf("start: %+v", out)
			}
			break
		}
	}
	link := func() [3]string {
		t.Helper()
		db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
		if err != nil {
			t.Fatal(err)
		}
		defer db.Close()
		var v [3]string
		if err := db.QueryRow(`SELECT runtime_instance, runtime_session_id, CAST(generation AS TEXT) FROM stable_runtime_links WHERE session_id=?`, fixtureSession).Scan(&v[0], &v[1], &v[2]); err != nil {
			t.Fatal(err)
		}
		return v
	}
	originalLink := link()
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	cli := exec.CommandContext(ctx, helper, "read")
	cli.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + t.TempDir(), "GODDARD_TASK_ID=" + fixtureSession, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "agent", fixtureSession, "ingress.json")}
	output, err := cli.Output()
	if err != nil || !strings.Contains(string(output), "hello") {
		t.Fatalf("agent CLI: %s %v", output, err)
	}
	checkDB, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	var state string
	var pending int
	err = checkDB.QueryRow(`SELECT state,checkpoint_pending FROM go_stable_daemon_routes WHERE task_id=?`, fixtureSession).Scan(&state, &pending)
	_ = checkDB.Close()
	if err != nil || state != "active" || pending != 0 {
		t.Fatalf("read left route uncertified: state=%q pending=%d err=%v", state, pending, err)
	}
	rename := exec.CommandContext(ctx, helper, "rename", "Renamed from agent")
	rename.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + t.TempDir(), "GODDARD_TASK_ID=" + fixtureSession, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "agent", fixtureSession, "ingress.json")}
	if output, err := rename.CombinedOutput(); err != nil {
		t.Fatalf("agent rename: %s %v", output, err)
	}
	checkDB, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	var title string
	var allowed int
	err = checkDB.QueryRow(`SELECT title,agent_rename_allowed FROM sessions WHERE id=?`, fixtureSession).Scan(&title, &allowed)
	_ = checkDB.Close()
	if err != nil || title != "Renamed from agent" || allowed != 0 {
		t.Fatalf("agent rename persistence: %q %d %v", title, allowed, err)
	}
	interactive := exec.CommandContext(ctx, helper, "rename", "Approved from desktop")
	interactive.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + t.TempDir(), "GODDARD_TASK_ID=" + fixtureSession, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "agent", fixtureSession, "ingress.json")}
	type cliResult struct {
		output []byte
		err    error
	}
	interactiveDone := make(chan cliResult, 1)
	go func() { output, err := interactive.CombinedOutput(); interactiveDone <- cliResult{output, err} }()
	var cardID, cardRuntime string
	for cardID == "" {
		if err = ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		event, _ := response["event"].(map[string]any)
		if event["kind"] != "permission" {
			continue
		}
		payload, _ := event["payload"].(map[string]any)
		cardID, _ = payload["requestId"].(string)
		cardRuntime, _ = response["runtimeId"].(string)
		if !strings.HasPrefix(cardID, "agent-rename-") || !strings.Contains(payload["title"].(string), "Approved from desktop") {
			t.Fatalf("rename permission: %+v", response)
		}
	}
	answerID := "00000000-0000-4000-8000-000000000044"
	if err = ws.WriteJSON(map[string]any{"type": "request", "requestId": answerID, "sessionId": fixtureSession, "runtimeId": cardRuntime, "command": map[string]string{"type": "respond", "requestId": cardID, "optionId": "once"}}); err != nil {
		t.Fatal(err)
	}
	for {
		if err = ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] == "response" && response["requestId"] == answerID {
			if response["outcome"].(map[string]any)["status"] != "ok" {
				t.Fatalf("rename response: %+v", response)
			}
			break
		}
	}
	select {
	case got := <-interactiveDone:
		if got.err != nil {
			t.Fatalf("interactive rename: %s %v", got.output, got.err)
		}
	case <-ctx.Done():
		t.Fatal("interactive rename did not finish")
	}
	checkDB, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	err = checkDB.QueryRow(`SELECT title,agent_rename_allowed FROM sessions WHERE id=?`, fixtureSession).Scan(&title, &allowed)
	var savedChoice string
	if err == nil {
		err = checkDB.QueryRow(`SELECT option_id FROM go_stable_rename_intents WHERE card_id=?`, cardID).Scan(&savedChoice)
	}
	if err == nil {
		err = checkDB.QueryRow(`SELECT state,checkpoint_pending FROM go_stable_daemon_routes WHERE task_id=?`, fixtureSession).Scan(&state, &pending)
	}
	_ = checkDB.Close()
	if err != nil || title != "Approved from desktop" || allowed != 0 || savedChoice != "once" || state != "active" || pending != 0 {
		t.Fatalf("approved rename persistence: %q %d choice=%q state=%q pending=%d %v", title, allowed, savedChoice, state, pending, err)
	}
	// Kill the daemon while another rename awaits approval. The replacement
	// must restore that same card and wait for the user.
	interrupted := exec.CommandContext(ctx, helper, "rename", "Must remain unapproved")
	interrupted.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + t.TempDir(), "GODDARD_TASK_ID=" + fixtureSession, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "agent", fixtureSession, "ingress.json"), "GODDARD_RUNTIME_REQUEST_ID=00000000-0000-4000-8000-000000000045"}
	interruptedDone := make(chan cliResult, 1)
	go func() { output, err := interrupted.CombinedOutput(); interruptedDone <- cliResult{output, err} }()
	var interruptedCard string
	for {
		if err = ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		event, _ := response["event"].(map[string]any)
		if event["kind"] != "permission" {
			continue
		}
		payload, _ := event["payload"].(map[string]any)
		if value, _ := payload["title"].(string); strings.Contains(value, "Must remain unapproved") {
			interruptedCard, _ = payload["requestId"].(string)
			break
		}
	}
	checkDB, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	var savedCard string
	err = checkDB.QueryRow(`SELECT payload_json FROM go_stable_rename_cards WHERE request_id=?`, "00000000-0000-4000-8000-000000000045").Scan(&savedCard)
	_ = checkDB.Close()
	if err != nil || !strings.Contains(savedCard, "Must remain unapproved") {
		t.Fatalf("pending rename card was not saved: %v", err)
	}
	_ = ws.Close()
	_ = first.Process.Kill()
	_ = first.Wait()
	_, restarted := startFixture(t, root, migrations, hostRoot, "", host, helper)
	if err = json.NewDecoder(restarted).Decode(&ready); err != nil {
		t.Fatal(err)
	}
	ws2, _, err := websocket.DefaultDialer.Dial("ws://"+ready.Address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws2.Close()
	_ = ws2.SetReadDeadline(time.Now().Add(15 * time.Second))
	if err = ws2.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
		t.Fatal(err)
	}
	if err = ws2.ReadJSON(&response); err != nil {
		t.Fatal(err)
	}
	secondID := "00000000-0000-4000-8000-000000000043"
	if err = ws2.WriteJSON(map[string]any{"type": "request", "requestId": secondID, "sessionId": fixtureSession, "runtimeId": secondID, "command": command}); err != nil {
		t.Fatal(err)
	}
	var restoredRuntime string
	for {
		if err = ws2.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if event, ok := response["event"].(map[string]any); response["type"] == "event" && ok && event["kind"] == "permission" {
			if payload, ok := event["payload"].(map[string]any); ok && payload["requestId"] == interruptedCard {
				restoredRuntime, _ = response["runtimeId"].(string)
			}
		}
		if response["type"] == "response" && response["requestId"] == secondID {
			out := response["outcome"].(map[string]any)
			if out["status"] != "ok" {
				t.Fatalf("reattach: %+v", out)
			}
			break
		}
	}
	if got := link(); got != originalLink {
		t.Fatalf("host session changed on reattach: %v != %v", got, originalLink)
	}
	for restoredRuntime == "" {
		if err = ws2.ReadJSON(&response); err != nil {
			db, openErr := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
			var ownerEpoch, routeEpoch, routeState string
			var claims int
			if openErr == nil {
				_ = db.QueryRow(`SELECT epoch FROM go_stable_ask_owners WHERE request_id=?`, "00000000-0000-4000-8000-000000000045").Scan(&ownerEpoch)
				_ = db.QueryRow(`SELECT controller_epoch,state FROM go_stable_daemon_routes WHERE task_id=?`, fixtureSession).Scan(&routeEpoch, &routeState)
				_ = db.QueryRow(`SELECT count(*) FROM go_stable_rename_route_claims WHERE request_id=?`, "00000000-0000-4000-8000-000000000045").Scan(&claims)
				_ = db.Close()
			}
			select {
			case got := <-interruptedDone:
				t.Fatalf("restored card: %v; owner=%q route=%q/%q claims=%d cli=%s %v", err, ownerEpoch, routeEpoch, routeState, claims, got.output, got.err)
			default:
				t.Fatalf("restored card: %v; owner=%q route=%q/%q claims=%d cli=pending", err, ownerEpoch, routeEpoch, routeState, claims)
			}
		}
		event, _ := response["event"].(map[string]any)
		if response["type"] != "event" || event["kind"] != "permission" {
			continue
		}
		payload, _ := event["payload"].(map[string]any)
		if payload["requestId"] != interruptedCard {
			t.Fatalf("restored a different card: %+v", response)
		}
		restoredRuntime, _ = response["runtimeId"].(string)
	}
	select {
	case got := <-interruptedDone:
		t.Fatalf("rename completed without approval: %s %v", got.output, got.err)
	default:
	}
	answerID = "00000000-0000-4000-8000-000000000046"
	if err = ws2.WriteJSON(map[string]any{"type": "request", "requestId": answerID, "sessionId": fixtureSession, "runtimeId": restoredRuntime, "command": map[string]string{"type": "respond", "requestId": interruptedCard, "optionId": "once"}}); err != nil {
		t.Fatal(err)
	}
	for {
		if err = ws2.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] == "response" && response["requestId"] == answerID {
			if response["outcome"].(map[string]any)["status"] != "ok" {
				t.Fatalf("restored answer: %+v", response)
			}
			break
		}
	}
	select {
	case got := <-interruptedDone:
		if got.err != nil {
			t.Fatalf("restored rename: %s %v", got.output, got.err)
		}
	case <-ctx.Done():
		t.Fatal("restored rename did not settle")
	}
	checkDB, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	err = checkDB.QueryRow(`SELECT title FROM sessions WHERE id=?`, fixtureSession).Scan(&title)
	_ = checkDB.Close()
	if err != nil || title != "Must remain unapproved" {
		t.Fatalf("approved restored rename did not persist: %q %v", title, err)
	}
	// A fresh client that missed the live settlement can reconcile the exact
	// retained card through its task view after the receipt has committed.
	ws3, _, err := websocket.DefaultDialer.Dial("ws://"+ready.Address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws3.Close()
	_ = ws3.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err = ws3.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
		t.Fatal(err)
	}
	if err = ws3.ReadJSON(&response); err != nil {
		t.Fatal(err)
	}
	viewID := "00000000-0000-4000-8000-000000000047"
	if err = ws3.WriteJSON(map[string]any{"type": "request", "requestId": viewID, "sessionId": fixtureSession, "runtimeId": restoredRuntime, "command": map[string]any{"type": "setTaskView", "detail": true, "generation": 1, "pendingAgentRename": interruptedCard}}); err != nil {
		t.Fatal(err)
	}
	for {
		var frame struct {
			Type  string `json:"type"`
			Event struct {
				Kind    string `json:"kind"`
				Payload struct {
					RequestID string `json:"requestId"`
				} `json:"payload"`
			} `json:"event"`
		}
		if err = ws3.ReadJSON(&frame); err != nil {
			t.Fatalf("reconnect settlement: %v", err)
		}
		if frame.Type == "event" && frame.Event.Kind == "requestSettled" && frame.Event.Payload.RequestID == interruptedCard {
			break
		}
	}
	cli = exec.CommandContext(ctx, helper, "read")
	cli.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + t.TempDir(), "GODDARD_TASK_ID=" + fixtureSession, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "agent", fixtureSession, "ingress.json")}
	output, err = cli.Output()
	if err != nil || !strings.Contains(string(output), "hello") {
		t.Fatalf("reattached agent CLI: %s %v", output, err)
	}
}
