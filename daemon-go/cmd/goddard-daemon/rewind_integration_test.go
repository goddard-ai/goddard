//go:build darwin || linux

package main

import (
	"context"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestCandidateRewindsAttachedCodexAndResumesReplacement(t *testing.T) {
	host := os.Getenv("GODDARD_RUNTIME_HOST_BINARY")
	if host == "" {
		t.Skip("set GODDARD_RUNTIME_HOST_BINARY to the Rust runtime host")
	}
	root, home, repo := t.TempDir(), t.TempDir(), t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("SHELL", "/bin/sh")
	t.Setenv("GODDARD_DEV_DATA_DIR", root)
	t.Setenv("GODDARD_DAEMON_TOKEN", "isolated-rewind")
	t.Setenv("WAKU_RUNTIME_HOST_BIN", host)
	runtimeRoot := filepath.Join(root, "host")
	t.Setenv("WAKU_STABLE_RUNTIME_ROOT", runtimeRoot)
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	runGit := func(args ...string) {
		t.Helper()
		command := exec.Command("git", append([]string{"-C", repo, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid"}, args...)...)
		if out, err := command.CombinedOutput(); err != nil {
			t.Fatalf("git %v: %v %s", args, err, out)
		}
	}
	runGit("init", "-q", "-b", "main")
	if err := os.WriteFile(filepath.Join(repo, "base.txt"), []byte("baseline\n"), 0600); err != nil {
		t.Fatal(err)
	}
	runGit("add", "base.txt")
	runGit("commit", "-qm", "baseline")

	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer fixture-upstream" {
			http.Error(w, "missing test authorization", http.StatusUnauthorized)
			return
		}
		_, _ = w.Write([]byte("fixture HTTP integration"))
	}))
	t.Cleanup(upstream.Close)

	provider := filepath.Join(root, "codex-fixture")
	const fixture = `#!/usr/bin/env python3
import json, os, pathlib, re, sys, urllib.request
directory = pathlib.Path(__file__).parent
thread = "source-thread"
turns = 0
def emit(v):
    print(json.dumps(v), flush=True)
def notice(method, params):
    emit({"method": method, "params": params})
for line in sys.stdin:
    v = json.loads(line)
    method = v.get("method")
    params = v.get("params", {})
    if method in ("thread/start", "thread/resume"):
        assert 'mcp_servers.goddard_fixture={command="/usr/bin/true",args=["hello world"],env={"EXAMPLE"="fixture value"}}' in sys.argv
        assert any(arg.startswith("mcp_servers.goddard_github=") for arg in sys.argv)
        setting = next(arg for arg in sys.argv if arg.startswith("mcp_servers.goddard_remote="))
        url = re.search(r'url="([^"]+)"', setting).group(1)
        token = os.environ["GODDARD_MCP_PROXY_TOKEN"]
        assert token not in setting and "fixture-upstream" not in setting
        request = urllib.request.Request(url, headers={"Authorization": "Bearer " + token})
        with (directory / "attached-starts").open("a") as file:
            file.write(str(os.getpid()) + "\n")
    if method == "thread/start":
        assert params["ephemeral"] is False
    if method == "thread/resume":
        thread = params["threadId"]
        (directory / "resumed-thread").write_text(thread)
    if method in ("thread/start", "thread/resume"):
        result = {"thread":{"id":thread,"turns":[]}}
    elif method == "thread/goal/get":
        assert params == {"threadId":"rewound-thread"}
        result = {"goal":{"objective":"Resume review","status":"paused"}}
    elif method == "thread/turns/list":
        assert params["threadId"] == "source-thread"
        result = {"data":[{"id":"turn-2"},{"id":"turn-1"}]}
    elif method == "thread/fork":
        assert params["threadId"] == "source-thread" and params["lastTurnId"] == "turn-1"
        result = {"thread":{"id":"rewound-thread"}}
    elif method == "turn/start":
        with urllib.request.urlopen(request, timeout=5) as response:
            assert response.read() == b"fixture HTTP integration"
        with (directory / "http-request-processes").open("a") as file:
            file.write(str(os.getpid()) + "\n")
        assert params["threadId"] == thread
        turns += 1
        turn = "turn-" + str(turns)
        emit({"id":v["id"],"result":{"turn":{"id":turn}}})
        notice("turn/started", {"threadId":thread,"turn":{"id":turn,"status":"inProgress"}})
        notice("item/agentMessage/delta", {"threadId":thread,"turnId":turn,"delta":"answer for " + thread})
        notice("turn/completed", {"threadId":thread,"turn":{"id":turn,"status":"completed"}})
        continue
    else:
        result = {}
    if "id" in v:
        emit({"id":v["id"],"result":result})
`
	if err := os.WriteFile(provider, []byte(fixture), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(filepath.Join(home, ".goddard"), 0700); err != nil {
		t.Fatal(err)
	}
	settings, _ := json.Marshal(map[string]any{
		"provider_binary_overrides": map[string]string{"codex": provider},
		"integrations": []map[string]string{
			{"id": "github", "variantId": "default", "auth": "needsAuth"},
			{"id": "retired-fixture-integration", "variantId": "default", "auth": "needsAuth"},
		},
	})
	if err := os.WriteFile(filepath.Join(home, ".goddard", "settings.json"), settings, 0600); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 40*time.Second)
	defer cancel()
	startOwnedRuntimeHost(t, ctx, host, runtimeRoot)

	ws, stop := connectCandidate(t, ctx)

	const project = "30000000-0000-4000-8000-000000000002"
	const task = "30000000-0000-4000-8000-000000000003"
	runtime := "30000000-0000-4000-8000-000000000004"
	sequence, finished := 100, 0
	var resumedGoal bool
	read := func() (string, json.RawMessage, json.RawMessage) {
		t.Helper()
		var frame struct {
			Type, RequestID string
			Outcome         struct {
				Status         string
				Error, Payload json.RawMessage
			}
			Event struct {
				Kind    string
				Payload json.RawMessage
			}
		}
		if err := ws.ReadJSON(&frame); err != nil {
			t.Fatal(err)
		}
		if frame.Event.Kind == "goalUpdated" && strings.Contains(string(frame.Event.Payload), "Resume review") {
			resumedGoal = true
		}
		if frame.Event.Kind == "turnFinished" {
			finished++
		}
		return frame.RequestID, frame.Outcome.Payload, frame.Outcome.Error
	}
	send := func(command map[string]any) json.RawMessage {
		t.Helper()
		sequence++
		id := fmt.Sprintf("30000000-0000-4000-8000-%012d", sequence)
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": task, "runtimeId": runtime, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			got, payload, err := read()
			if got == id {
				if len(err) != 0 {
					t.Fatalf("%v: %s", command, err)
				}
				return payload
			}
		}
	}
	send(map[string]any{"type": "disconnectIntegration", "id": "retired-fixture-integration"})

	var settingsReply struct {
		Settings map[string]any
	}
	if err := json.Unmarshal(send(map[string]any{"type": "getSettings"}), &settingsReply); err != nil {
		t.Fatal(err)
	}
	configured, _ := settingsReply.Settings["integrations"].([]any)
	if len(configured) != 1 || configured[0].(map[string]any)["id"] != "github" {
		t.Fatal("disconnection did not preserve the other integration")
	}

	settingsReply.Settings["integrations_enabled"] = true
	settingsReply.Settings["mcp_servers"] = []map[string]any{{
		"id": "remote", "transport": "http", "url": upstream.URL,
		"headers": map[string]string{"Authorization": "Bearer fixture-upstream"}, "providers": []string{"codex"},
	}, {
		"id": "fixture", "transport": "stdio", "command": "/usr/bin/true",
		"args": []string{"hello world"}, "env": map[string]string{"EXAMPLE": "fixture value"}, "providers": []string{"codex"},
	}}
	settingsReply.Settings["agent_settings_enabled"] = true
	settingsReply.Settings["custom_commands"] = []map[string]string{{
		"id": "30000000-0000-4000-8000-000000000016", "name": "desktop fixture", "script": "printf desktop",
	}}

	settingsReply.Settings["route_classes"] = map[string]any{"routine": map[string]string{"provider": "codex", "model": "fixture"}}
	send(map[string]any{"type": "updateSettings", "settings": settingsReply.Settings})
	var routes struct {
		Settings struct {
			Classes map[string]storage.RouteTarget `json:"route_classes"`
		}
	}
	if err := json.Unmarshal(send(map[string]any{"type": "getSettings"}), &routes); err != nil || routes.Settings.Classes["easy"].Provider != "codex" {
		t.Fatal("route settings were not normalized")
	}
	var route struct{ Decision storage.RouteDecision }
	if err := json.Unmarshal(send(map[string]any{"type": "routeTask", "prompt": "fixture", "candidates": []map[string]string{{"provider": "claude"}}}), &route); err != nil || route.Decision.Reason != "eval-unconfigured" || route.Decision.Target.Provider != "claude" {
		t.Fatal("unconfigured evaluation failed to use eligible fallback")
	}
	if list := send(map[string]any{"type": "listCustomCommands"}); !strings.Contains(string(list), "desktop fixture") {
		t.Fatal("custom command list did not reflect the desktop settings update")
	}
	send(map[string]any{"type": "upsertCustomCommand", "command": map[string]string{
		"id": "00000000-0000-0000-0000-000000000000", "name": "saved command", "script": "printf saved",
	}})

	send(map[string]any{"type": "setIntegrationProviders", "id": "github", "providers": []string{"codex"}})

	send(map[string]any{
		"type": "saveTaskState", "liveSessionIds": []string{},
		"projects": []map[string]any{{"id": project, "name": "Fixture", "path": repo}},
		"sessions": []map[string]any{{
			"id": task, "project_id": project, "title": "Attached rewind", "provider": "codex",
			"model": "fixture", "runtime_mode": "ask", "status": "idle", "created_at": 1, "updated_at": 2,
			"messages": []map[string]any{{"id": "30000000-0000-4000-8000-000000000005", "role": "user", "content": "Fixture", "created_at": 2, "streaming": false}},
			"turns":    []any{}, "transcript_blocks": []any{},
		}},
	})
	start := map[string]any{"type": "start", "options": map[string]any{
		"provider": "codex", "binary": provider, "cwd": repo, "mode": "ask", "computerUseEnabled": false, "model": "fixture",
	}}
	send(start)
	prompt := func(turn, message, text string) {
		t.Helper()
		target := finished + 1
		send(map[string]any{"type": "prompt", "prompt": text, "runtimeMode": "ask", "turnId": turn, "messageId": message})
		for finished < target {
			read()
		}
	}
	const firstTurn = "30000000-0000-4000-8000-000000000006"
	const secondTurn = "30000000-0000-4000-8000-000000000007"
	prompt(firstTurn, "30000000-0000-4000-8000-000000000008", "first turn")
	send(map[string]any{"type": "workspace", "operation": map[string]any{"type": "captureTurnStart", "cwd": repo, "session_id": task, "turn_count": 2}})
	prompt(secondTurn, "30000000-0000-4000-8000-000000000009", "rewind this turn")
	if err := os.WriteFile(filepath.Join(repo, "discarded.txt"), []byte("second turn edit"), 0600); err != nil {
		t.Fatal(err)
	}
	payload := send(map[string]any{"type": "rewindSessionToMessage", "turn_count": 2})
	if !strings.Contains(string(payload), `"type":"sessionRewound"`) || !strings.Contains(string(payload), "rewound-thread") ||
		strings.Contains(string(payload), secondTurn) {
		t.Fatalf("rewind response: %s", payload)
	}
	if _, err := os.Stat(filepath.Join(repo, "discarded.txt")); !os.IsNotExist(err) {
		t.Fatalf("rewind left a post-checkpoint file: %v", err)
	}
	runtime = "30000000-0000-4000-8000-000000000010"
	start["options"].(map[string]any)["providerCursor"] = map[string]string{"provider": "codex", "threadId": "rewound-thread"}
	send(start)
	prompt("30000000-0000-4000-8000-000000000011", "30000000-0000-4000-8000-000000000012", "replacement turn")
	if !resumedGoal {
		t.Fatal("missing restored Codex goal")
	}
	if data, err := os.ReadFile(filepath.Join(root, "resumed-thread")); err != nil || string(data) != "rewound-thread" {
		t.Fatalf("provider resumed %q, err = %v", data, err)
	}
	if err := ws.Close(); err != nil {
		t.Fatal(err)
	}
	stop()
	ws, _ = connectCandidate(t, ctx)
	if list := send(map[string]any{"type": "listCustomCommands"}); !strings.Contains(string(list), "saved command") {
		t.Fatal("custom command was not retained across daemon restart")
	}
	if list := send(map[string]any{"type": "removeCustomCommand", "name": "saved command"}); strings.Contains(string(list), "saved command") || !strings.Contains(string(list), "desktop fixture") {
		t.Fatal("custom command removal changed the wrong entries")
	}

	runtime = "30000000-0000-4000-8000-000000000013"
	send(start)
	prompt("30000000-0000-4000-8000-000000000014", "30000000-0000-4000-8000-000000000015", "use HTTP integration after crash")
	startLog, err := os.ReadFile(filepath.Join(root, "attached-starts"))
	starts := strings.Fields(string(startLog))
	if err != nil || len(starts) != 2 || starts[0] == starts[1] {
		t.Fatal("the replacement Codex process did not survive the daemon crash")
	}
	requestLog, err := os.ReadFile(filepath.Join(root, "http-request-processes"))
	requests := strings.Fields(string(requestLog))
	if err != nil || len(requests) != 4 || requests[0] != starts[0] || requests[1] != starts[0] ||
		requests[2] != starts[1] || requests[3] != starts[1] {
		t.Fatal("the original replacement process did not reach the HTTP integration after restart")
	}
	receipt := map[string]any{
		"id": "30000000-0000-4000-8000-000000000017", "role": "system",
		"content": "Requesting landing", "created_at": 7, "streaming": false,
	}
	command := map[string]any{"type": "saveLandingReceipt", "historyGeneration": 1, "receipt": receipt, "settled": false}
	send(command)
	receipt["content"] = "Landed on dev"
	receipt["notice"] = map[string]any{"type": "landed", "base": "dev", "ahead": 1, "commits": []any{}}
	command["settled"] = true
	send(command)
	detail := send(map[string]any{"type": "hydrateSession", "sessionId": task})
	if !strings.Contains(string(detail), "Landed on dev") || strings.Contains(string(detail), "Requesting landing") {
		t.Fatal("attached task did not retain its settled landing receipt")
	}

}

func startOwnedRuntimeHost(t *testing.T, ctx context.Context, binary, root string) {
	t.Helper()
	data, err := os.ReadFile(binary)
	if err != nil {
		t.Fatal(err)
	}
	digest := sha256.Sum256(data)
	dir := filepath.Join(root, "artifacts", fmt.Sprintf("%x", digest))
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	pinned := filepath.Join(dir, "waku-runtime-host")
	if err := os.WriteFile(pinned, data, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(pinned, "serve", "--root", root, "--namespace", "goddard")
	cmd.Stderr = os.Stderr
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		drain, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_ = exec.CommandContext(drain, binary, "drain", "--root", root, "--namespace", "goddard", "--policy", "forced").Run()
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
	})
	ticker := time.NewTicker(10 * time.Millisecond)
	defer ticker.Stop()
	for {
		endpoint, err := runtimeipc.ReadEndpoint(root)
		if err == nil && int(endpoint.PID) == cmd.Process.Pid {
			return
		}
		select {
		case <-ctx.Done():
			t.Fatal("owned runtime host did not publish an endpoint")
		case <-ticker.C:
		}
	}
}

func connectCandidate(t *testing.T, ctx context.Context) (*websocket.Conn, func()) {
	t.Helper()
	child := exec.CommandContext(ctx, os.Args[0], "-test.run=^TestCandidateChild$")
	child.Env = append(os.Environ(), "GODDARD_CANDIDATE_TEST_CHILD=1")
	child.Stderr = os.Stderr
	stdout, err := child.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := child.Start(); err != nil {
		t.Fatal(err)
	}
	stop := sync.OnceFunc(func() { _ = child.Process.Kill(); _ = child.Wait() })
	t.Cleanup(stop)
	var ready transport.DaemonReady
	if err := json.NewDecoder(stdout).Decode(&ready); err != nil {
		t.Fatal(err)
	}
	ws, _, err := websocket.DefaultDialer.DialContext(ctx, "ws://"+ready.Address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = ws.Close() })
	deadline, _ := ctx.Deadline()
	_ = ws.SetReadDeadline(deadline)
	if err := ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": ready.ProtocolVersion,
		"token": os.Getenv("GODDARD_DAEMON_TOKEN"), "clientId": "30000000-0000-4000-8000-000000000001"}); err != nil {
		t.Fatal(err)
	}
	var hello struct {
		Type                     string
		LandingReceiptsAvailable bool
	}
	if err := ws.ReadJSON(&hello); err != nil || hello.Type != "hello" || !hello.LandingReceiptsAvailable {
		t.Fatalf("hello response = %q, error = %v", hello.Type, err)
	}
	return ws, stop
}
