//go:build unix

package main

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestCandidatePublishesReadinessAndAcceptsHello(t *testing.T) {
	testCandidate(t, "")
}

func TestCandidateRecoversActiveProviderAfterCrash(t *testing.T) {
	host := os.Getenv("GODDARD_RUNTIME_HOST_BINARY")
	if host == "" {
		t.Skip("set GODDARD_RUNTIME_HOST_BINARY to the Rust runtime host")
	}
	if helper := os.Getenv("GODDARD_AGENT_CLI_BINARY"); helper != "" && os.Getenv("GODDARD_TEST_BOSS_AGENT_HELPER") == "" {
		t.Setenv("GODDARD_TEST_BOSS_AGENT_HELPER", helper)
	}
	testCandidate(t, host)
}

func testCandidate(t *testing.T, host string) {
	t.Helper()
	root, projectDir := t.TempDir(), t.TempDir()
	const task = "20000000-0000-4000-8000-000000000014"
	recovery := filepath.Join(root, "memory-guard", "recovery.json")
	if host != "" {
		if err := os.Mkdir(filepath.Dir(recovery), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(recovery, []byte(`{"`+task+`":{"paused":true,"restarted":true}}`), 0600); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("GODDARD_DEV_DATA_DIR", root)
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("PI_CODING_AGENT_SESSION_DIR", filepath.Join(home, "pi-sessions"))
	t.Setenv("CLAUDE_CONFIG_DIR", filepath.Join(home, ".claude"))
	t.Setenv("XDG_CONFIG_HOME", filepath.Join(home, ".config"))
	t.Setenv("SHELL", "/bin/sh")
	if err := os.Mkdir(filepath.Join(home, ".goddard"), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(home, ".goddard", "settings.json"),
		[]byte(`{"agent_tools_enabled":true,"integrations_proxy_token":"fixture-proxy-token"}`), 0600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("WAKU_RUNTIME_HOST_BIN", host)
	t.Setenv("WAKU_STABLE_RUNTIME_ROOT", "")
	var provider string
	if host != "" {
		runtimeRoot := filepath.Join(root, "runtime", "goddard")
		startup, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		startOwnedRuntimeHost(t, startup, host, runtimeRoot)
		script, err := os.ReadFile("../../../crates/waku-runtime-codex/tests/app_server_fixture.py")
		if err != nil {
			t.Fatal(err)
		}
		automation, err := json.Marshal(map[string]any{"automations": []map[string]any{{
			"id": "20000000-0000-4000-8000-000000000099", "name": "Fixture review", "prompt": "Review", "provider": "codex",
			"projectPath": projectDir, "createdAt": 1, "updatedAt": 1, "enabled": true, "nextRunAt": 4102444800,
			"schedule": map[string]any{"kind": "hourly", "minute": 15}, "timezone": "UTC",
		}}, "runs": []any{}})
		if err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(root, "automations.json"), automation, 0600); err != nil {
			t.Fatal(err)
		}
		provider = filepath.Join(root, "codex-fixture")
		// A provider-side tool can complete without an answer from this
		// controller. The transcript still needs its terminal activity.
		script = []byte(strings.Replace(string(script), "request(77,'item/tool/call')", `notice('item/started',{'threadId':thread,'turnId':turn,'item':{'type':'dynamicToolCall','id':'native-probe','tool':'probe','status':'inProgress'}})
            notice('item/completed',{'threadId':thread,'turnId':turn,'item':{'type':'dynamicToolCall','id':'native-probe','tool':'probe','status':'completed','success':True,'contentItems':[]}})
            request(77,'item/tool/call')`, 1))
		script = []byte(strings.Replace(string(script), "    elif method=='turn/interrupt':", `        if v['params']['input'][0]['text']=='finish reporting':
            notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'completed'}})
    elif method=='turn/interrupt':`, 1))
		script = []byte(strings.Replace(string(script), "if text=='oversize':", `if 'fixture-blocker' in text:
            notice('item/agentMessage/delta',{'threadId':thread,'turnId':turn,'delta':'cold blocker received' if 'cold-fixture-blocker' in text else 'blocker received'})
            notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'completed'}})
        elif 'Human-approved Counsel recommendation: Verify history' in text and 'Inspect the first prompt' in text:
            notice('item/agentMessage/delta',{'threadId':thread,'turnId':turn,'delta':'fixture Boss received advice'})
            notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'completed'}})
        elif 'The human approved recommendation ' in text and 'at revision 2.' in text and '<goddard-counsel>' in text:
            notice('item/agentMessage/delta',{'threadId':thread,'turnId':turn,'delta':'fixture approval received'})
            notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'completed'}})
        elif text.endswith('fixture counsel question') and '<goddard-counsel>' in text and '<goddard-counsel-recent-sessions>' in text and '<boss-persona>' not in text:
            notice('item/agentMessage/delta',{'threadId':thread,'turnId':turn,'delta':'fixture counsel reply'})
            notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'completed'}})
        elif text.endswith('supervisor followup'):
            notice('item/agentMessage/delta',{'threadId':thread,'turnId':turn,'delta':'followup complete'})
            notice('turn/completed',{'threadId':thread,'turn':{'id':turn,'status':'completed'}})
        elif text=='oversize':`, 1))
		script = []byte(strings.Replace(string(script), "elif text=='abandon':", "elif text in ('abandon', 'Always preserve fixture notes until review'):", 1))
		if err := os.WriteFile(provider, script, 0700); err != nil {
			t.Fatal(err)
		}
		settings, _ := json.Marshal(map[string]any{
			"subagents_enabled":      true,
			"provider_route_classes": map[string]any{"codex": map[string]any{"easy": map[string]any{"model": "fixture-fast", "effort": "low"}}},
			"agent_tools_enabled":    true, "integrations_proxy_token": "fixture-proxy-token", "boss_experiment_enabled": true, "counsel_experiment_enabled": true,
			"provider_binary_overrides": map[string]string{"codex": provider, "pi": provider},
			"disabled_providers":        []string{"antigravity", "amp", "claude", "copilot", "cursor", "deepSeek", "devin", "droid", "fx", "openCode", "goose", "grok", "kimi", "muse", "ohMyPi"},
		})
		if err := os.WriteFile(filepath.Join(home, ".goddard", "settings.json"), settings, 0600); err != nil {
			t.Fatal(err)
		}

	}
	t.Setenv("GODDARD_DAEMON_TOKEN", "isolated-test")
	ctx, cancel := context.WithTimeout(context.Background(), 90*time.Second)
	defer cancel()
	connect := func() (*websocket.Conn, func()) {
		t.Helper()
		t.Setenv("GODDARD_DAEMON_TOKEN", "isolated-test")
		var reader io.ReadCloser
		var stop func()
		if host != "" {
			cmd := exec.CommandContext(ctx, os.Args[0], "-test.run=^TestCandidateChild$")
			cmd.Env = append(os.Environ(), "GODDARD_CANDIDATE_TEST_CHILD=1")
			cmd.Stderr = os.Stderr
			var err error
			reader, err = cmd.StdoutPipe()
			if err != nil {
				t.Fatal(err)
			}
			if err := cmd.Start(); err != nil {
				t.Fatal(err)
			}
			stop = func() {
				_ = cmd.Process.Kill()
				_ = cmd.Wait()
			}
		} else {
			daemonCtx, stopDaemon := context.WithCancel(ctx)
			pipe, writer := io.Pipe()
			reader = pipe
			done := make(chan error, 1)
			go func() {
				err := run(daemonCtx, nil, writer, io.Discard)
				_ = writer.CloseWithError(err)
				done <- err
			}()
			stop = func() {
				stopDaemon()
				_ = reader.Close()
				if err := <-done; err != nil {
					t.Errorf("stop daemon: %v", err)
				}
			}
		}
		stopOnce := sync.OnceFunc(stop)
		t.Cleanup(stopOnce)

		var ready transport.DaemonReady
		if err := json.NewDecoder(reader).Decode(&ready); err != nil {
			t.Fatal(err)
		}
		ws, _, err := websocket.DefaultDialer.DialContext(ctx, "ws://"+ready.Address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		deadline, _ := ctx.Deadline()
		_ = ws.SetReadDeadline(deadline)
		if err := ws.WriteJSON(map[string]any{"type": "hello", "token": "isolated-test", "clientId": "20000000-0000-4000-8000-000000000012", "protocolVersion": ready.ProtocolVersion}); err != nil {
			t.Fatal(err)
		}
		var hello struct{ Type string }
		if err := ws.ReadJSON(&hello); err != nil || hello.Type != "hello" {
			t.Fatalf("hello = %q, err = %v", hello.Type, err)
		}
		shutdown := func() {
			_ = ws.Close()
			stopOnce()
		}
		t.Cleanup(shutdown)
		return ws, shutdown
	}
	ws, shutdown := connect()
	if host == "" {
		checkCandidateComputerPermissionsDisabled(t, ws)
		checkCandidateIntegrationCatalog(t, ws, home)
	}
	checkStats := func(restarted bool) {
		t.Helper()
		const id = "20000000-0000-4000-8000-000000000801"
		const nilUUID = "00000000-0000-0000-0000-000000000000"
		if err := ws.WriteJSON(map[string]any{
			"type": "request", "requestId": id, "sessionId": nilUUID, "runtimeId": nilUUID,
			"command": map[string]string{"type": "getDaemonStats"},
		}); err != nil {
			t.Fatal(err)
		}
		type sample struct {
			At          int64
			DaemonRssMb *uint64
		}
		for {
			var reply struct {
				RequestID string
				Outcome   struct {
					Status  string
					Payload struct {
						Type                  string
						Current, PreviousBoot *sample
						PreviousBootClean     bool
					}
				}
			}
			if err := ws.ReadJSON(&reply); err != nil {
				t.Fatal(err)
			}
			if reply.RequestID != id {
				continue
			}
			payload := reply.Outcome.Payload
			if reply.Outcome.Status != "ok" || payload.Type != "daemonStats" ||
				payload.Current == nil || payload.Current.At == 0 || payload.Current.DaemonRssMb == nil ||
				(payload.PreviousBoot != nil) != restarted || payload.PreviousBootClean {
				t.Fatalf("getDaemonStats (restarted=%v): %+v", restarted, reply.Outcome)
			}
			return
		}
	}
	checkStats(false)
	const project = "20000000-0000-4000-8000-000000000013"

	const request = "20000000-0000-4000-8000-000000000015"
	save := map[string]any{
		"type": "saveTaskState", "liveSessionIds": []string{},
		"projects": []map[string]any{{"id": project, "name": "Candidate", "path": projectDir}},
		"sessions": []map[string]any{{
			"id": task, "project_id": project, "title": "Candidate task",
			"provider": "codex", "model": "fixture", "runtime_mode": "ask", "status": "idle",
			"created_at": 1, "updated_at": 2, "messages": []map[string]any{{
				"id": "20000000-0000-4000-8000-000000000016", "role": "user",
				"content": "first prompt", "created_at": 2, "streaming": false,
			}}, "turns": []any{}, "transcript_blocks": []any{},
		}},
	}
	if err := ws.WriteJSON(map[string]any{
		"type": "request", "requestId": request, "sessionId": task,
		"runtimeId": "00000000-0000-0000-0000-000000000000", "command": save,
	}); err != nil {
		t.Fatal(err)
	}
	for {
		var reply struct {
			Type, RequestID string
			Outcome         struct {
				Status  string
				Error   struct{ Message string }
				Payload struct {
					Type     string
					Sessions []struct{ ID string }
				}
			}
		}
		if err := ws.ReadJSON(&reply); err != nil {
			t.Fatal(err)
		}
		if reply.Type != "response" || reply.RequestID != request {
			continue
		}
		if out := reply.Outcome; out.Status != "ok" || out.Payload.Type != "taskStateSaved" || len(out.Payload.Sessions) != 1 || out.Payload.Sessions[0].ID != task {
			t.Fatalf("save task: %+v", out)
		}
		break
	}
	if probe := os.Getenv("GODDARD_RUST_QUEUE_CLIENT"); probe != "" {
		binary := filepath.Join(root, "codex-probe")
		if err := os.WriteFile(binary, []byte("#!/bin/sh\nprintf 'codex-cli 1.2.3\\n'\n"), 0700); err != nil {
			t.Fatal(err)
		}
		if out, err := exec.CommandContext(ctx, probe, "ws://"+ws.RemoteAddr().String()+"/v1", "candidate", task, binary).CombinedOutput(); err != nil {
			t.Fatalf("Rust client candidate compatibility: %v\n%s", err, out)
		}
	}

	if host != "" {
		runtime := "20000000-0000-4000-8000-000000000017"
		var automationEvent json.RawMessage
		sendChecking := func(expectedError, id string, command map[string]any, target ...string) json.RawMessage {
			t.Helper()
			session := task
			if len(target) != 0 {
				session = target[0]
			}
			if err := ws.WriteJSON(map[string]any{
				"type": "request", "requestId": id, "sessionId": session, "runtimeId": runtime, "command": command,
			}); err != nil {
				t.Fatal(err)
			}
			for {
				var reply struct {
					Type, RequestID string
					State           json.RawMessage
					Outcome         struct {
						Status  string
						Error   struct{ Message string }
						Payload json.RawMessage
					}
				}
				if err := ws.ReadJSON(&reply); err != nil {
					t.Fatal(err)
				}
				if reply.Type == "automationsChanged" {
					automationEvent = reply.State
				}
				if reply.Type == "response" && reply.RequestID == id {
					if expectedError != "" {
						if reply.Outcome.Status != "error" || reply.Outcome.Error.Message != expectedError {
							t.Fatalf("%s: expected %q, got %+v", command["type"], expectedError, reply.Outcome)
						}
						return nil
					}
					if reply.Outcome.Status != "ok" {
						t.Fatalf("%s %s: %+v", id, command["type"], reply.Outcome)
					}
					return reply.Outcome.Payload
				}
			}
		}
		send := func(id string, command map[string]any, target ...string) json.RawMessage {
			t.Helper()
			return sendChecking("", id, command, target...)
		}
		const recipient = "21000000-0000-4000-8000-000000000003"
		const clientRecipient = "21000000-0000-4000-8000-000000000015"
		if os.Getenv("GODDARD_AGENT_CLI_BINARY") != "" {
			save["sessions"] = append(save["sessions"].([]map[string]any), map[string]any{
				"id": recipient, "project_id": project, "title": "Prompt recipient", "provider": "codex", "model": "fixture", "runtime_mode": "ask", "status": "idle",
				"created_at": 1, "updated_at": 2, "messages": []map[string]any{{"id": "21000000-0000-4000-8000-000000000004", "role": "user", "content": "prior message", "created_at": 2, "streaming": false}}, "turns": []any{}, "transcript_blocks": []any{},
			})
			save["sessions"] = append(save["sessions"].([]map[string]any), map[string]any{
				"id": clientRecipient, "side_chat_of": task, "project_id": project, "title": "Desktop recipient", "provider": "codex", "model": "fixture", "runtime_mode": "ask", "status": "idle",
				"created_at": 1, "updated_at": 2, "messages": []map[string]any{{"id": "21000000-0000-4000-8000-000000000017", "role": "user", "content": "saved desktop prompt", "created_at": 2, "streaming": false}}, "turns": []any{}, "transcript_blocks": []any{},
			})
			send("21000000-0000-4000-8000-000000000005", save)
		}
		sendChecking("task paused by the memory guard; continue it explicitly after reviewing its interrupted work", "21000000-0000-4000-8000-000000000958", map[string]any{"type": "steer", "prompt": "held"})
		sendChecking("the runtime host has no adapter for this provider", "21000000-0000-4000-8000-000000000118", map[string]any{
			"type": "start", "options": map[string]any{"provider": "claude", "mode": "ask", "cwd": projectDir, "binary": "fixture", "computerUseEnabled": false},
		})
		send("20000000-0000-4000-8000-000000000816", map[string]any{"type": "indexSession"})
		matches := send("20000000-0000-4000-8000-000000000817", map[string]any{"type": "searchSessionMessages", "query": "first prompt", "limit": 1, "sessionIds": []string{task}})
		if !strings.Contains(string(matches), `"message_id":"20000000-0000-4000-8000-000000000016"`) {
			t.Fatal("desktop search missing stored message")
		}
		hits := send("20000000-0000-4000-8000-000000000818", map[string]any{"type": "agentSearchSessions", "query": "first prompt"})
		if !strings.Contains(string(hits), `"taskId":"`+task+`"`) {
			t.Fatal("agent search missing caller's project")
		}
		transcript := send("20000000-0000-4000-8000-000000000819", map[string]any{"type": "agentReadSession", "taskId": task})
		if !strings.Contains(string(transcript), "first prompt") {
			t.Fatal("missing saved transcript")
		}
		history := send("20000000-0000-4000-8000-000000000820", map[string]any{"type": "agentHistorySearch", "query": "first prompt"})
		if !strings.Contains(string(history), `"taskId":"`+task+`"`) {
			t.Fatal("agent history lost saved task")
		}
		nativeDir := filepath.Join(home, "pi-sessions")
		if err := os.Mkdir(nativeDir, 0700); err != nil {
			t.Fatal(err)
		}
		nativeFile := filepath.Join(nativeDir, "fixture.jsonl")
		header, _ := json.Marshal(map[string]string{"type": "session", "id": "native-test", "cwd": projectDir})
		if err := os.WriteFile(nativeFile, append(header, []byte(`
{"type":"message","id":"first","message":{"role":"user","content":"native prompt"}}
`)...), 0600); err != nil {
			t.Fatal(err)
		}
		native := send("20000000-0000-4000-8000-000000000823", map[string]any{"type": "listProviderSessions", "provider": "pi", "limit": 5})
		var catalog struct {
			Sessions []struct{ Cursor json.RawMessage }
		}
		if json.Unmarshal(native, &catalog) != nil || len(catalog.Sessions) != 1 {
			t.Fatal("Pi session discovery failed")
		}
		imported := send("20000000-0000-4000-8000-000000000824", map[string]any{"type": "loadProviderSession", "cursor": catalog.Sessions[0].Cursor, "cwd": projectDir})
		if !strings.Contains(string(imported), "native prompt") {
			t.Fatal("native session history missing")
		}
		skillDir := filepath.Join(home, ".agents", "skills", "fixture")
		if err := os.MkdirAll(skillDir, 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(skillDir, "SKILL.md"), []byte("Fixture instructions"), 0600); err != nil {
			t.Fatal(err)
		}
		send("20000000-0000-4000-8000-000000000814", map[string]any{"type": "setSkillsEnabled", "dirs": []string{skillDir}, "enabled": false})
		send("20000000-0000-4000-8000-000000000810", map[string]any{
			"type": "boss", "operation": map[string]any{"type": "setProjectSubmissions", "project": project, "enabled": true},
		})
		send("20000000-0000-4000-8000-000000000811", map[string]any{
			"type": "boss", "operation": map[string]any{"type": "setProjectQaBranch", "project": project, "branch": " review/dev "},
		})

		unavailable := send("21000000-0000-4000-8000-000000000013", map[string]any{"type": "agentComputerUseRun", "request": map[string]any{"url": "https://example.invalid", "goal": "fixture"}})
		if !strings.Contains(string(unavailable), `"reason":"computer_use_disabled"`) {
			t.Fatalf("disabled computer use: %s", unavailable)
		}
		if raw, err := os.ReadFile(recovery); err != nil || !bytes.Contains(raw, []byte(`"paused":false`)) || !bytes.Contains(raw, []byte(`"restarted":true`)) {
			t.Fatal("human start did not release the saved pause", err)
		}
		startCommand := map[string]any{
			"type": "start", "options": map[string]any{
				"provider": "codex", "binary": provider, "cwd": projectDir, "mode": "ask", "computerUseEnabled": true, "readOwnTranscript": true, "model": "fixture",
			},
		}
		if err := os.WriteFile(filepath.Join(projectDir, "probe.go"), []byte("package probe\nfunc checkProjectMap() {}\n"), 0600); err != nil {
			t.Fatal(err)
		}
		verifyMap := func(request string) {
			t.Helper()
			helper := os.Getenv("GODDARD_AGENT_CLI_BINARY")
			if helper == "" {
				return
			}
			cmd := exec.CommandContext(ctx, helper, "map", "--text", "checkProjectMap", "--path", "probe.go")
			cmd.Env = []string{"HOME=" + home, "PATH=/usr/bin:/bin", "GODDARD_TASK_ID=" + task, "GODDARD_RUNTIME_REQUEST_ID=" + request, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "agent-ingress", task, "ingress.json")}
			if out, err := cmd.CombinedOutput(); err != nil || !strings.Contains(string(out), "probe.go:2") {
				t.Fatalf("agent map: %s %v", out, err)
			}
		}
		send("20000000-0000-4000-8000-000000000018", startCommand)
		verifyMap("21000000-0000-4000-8000-000000000001")
		send("20000000-0000-4000-8000-000000000019", map[string]any{
			"type": "prompt", "prompt": "cancel", "runtimeMode": "ask",
			"turnId": "20000000-0000-4000-8000-000000000020", "messageId": "20000000-0000-4000-8000-000000000021",
		})
		db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=500")
		if err != nil {
			t.Fatal(err)
		}
		defer db.Close()
		waitOutput := func(session, content string) {
			t.Helper()
			ticker := time.NewTicker(20 * time.Millisecond)
			defer ticker.Stop()
			for {
				var count int
				err := db.QueryRowContext(ctx, `SELECT COUNT(*) FROM messages WHERE session_id=? AND role='assistant' AND content=?`, session, content).Scan(&count)
				if err != nil {
					t.Fatal(err)
				}
				if count > 0 {
					break
				}
				select {
				case <-ctx.Done():
					t.Fatalf("provider output %q was not persisted for %s", content, session)
				case <-ticker.C:
				}
			}
		}
		waitOutput(task, "waiting")
		shutdown()
		ws, shutdown = connect()
		var reloaded struct {
			Projects []struct {
				ID       string
				Enabled  bool   `json:"submissions_enabled"`
				QABranch string `json:"qa_branch"`
			}
		}
		if err := json.Unmarshal(send("20000000-0000-4000-8000-000000000812", map[string]any{"type": "loadTaskState"}), &reloaded); err != nil {
			t.Fatal(err)
		}
		found := false
		for _, row := range reloaded.Projects {
			if row.ID == project {
				found = row.Enabled && row.QABranch == "review/dev"
			}
		}
		if !found {
			t.Fatal("project submission settings did not survive restart")
		}

		skills := send("20000000-0000-4000-8000-000000000815", map[string]any{"type": "loadSkills", "projects": [][]string{{"Candidate", projectDir}}})
		var loaded struct {
			Catalog struct {
				Skills []struct {
					Name, Body string
					Enabled    bool
				}
			}
		}
		if json.Unmarshal(skills, &loaded) != nil || len(loaded.Catalog.Skills) != 1 || loaded.Catalog.Skills[0].Name != "fixture" || loaded.Catalog.Skills[0].Enabled || loaded.Catalog.Skills[0].Body != "Fixture instructions" {
			t.Fatal("disabled skill did not survive daemon restart")
		}
		checkStats(true)
		runtime = "20000000-0000-4000-8000-000000000022"
		send("20000000-0000-4000-8000-000000000023", startCommand)
		verifyMap("21000000-0000-4000-8000-000000000002")
		send("20000000-0000-4000-8000-000000000027", map[string]any{"type": "cancel"})
		send("20000000-0000-4000-8000-000000000024", map[string]any{
			"type": "prompt", "prompt": "abandon", "runtimeMode": "ask",
			"turnId": "20000000-0000-4000-8000-000000000025", "messageId": "20000000-0000-4000-8000-000000000026",
		})
		waitOutput(task, "abandoned")
		var toolCount, completed int
		if err := db.QueryRowContext(ctx, `SELECT count(*),coalesce(sum(json_extract(compact,'$.complete')),0) FROM transcript_entries WHERE session_id=? AND kind='activity' AND json_extract(compact,'$.source_id')='native-probe'`, task).Scan(&toolCount, &completed); err != nil || toolCount != 1 || completed != 1 {
			t.Fatalf("dynamic tool rows %d completed %d: %v", toolCount, completed, err)
		}
		received, err := os.ReadFile(filepath.Join(projectDir, "received.jsonl"))
		if err != nil || strings.Count(string(received), `"method": "turn/interrupt"`) != 1 {
			t.Fatalf("surviving provider did not receive exactly one interrupt: %v", err)
		}
		var instructions string
		for _, line := range bytes.Split(received, []byte("\n")) {
			var msg struct {
				Method string
				Params struct{ DeveloperInstructions string }
			}
			if json.Unmarshal(line, &msg) == nil && msg.Method == "thread/start" {
				instructions = msg.Params.DeveloperInstructions
				break
			}
		}
		for _, part := range []string{"goddard-agent", "goddard-fast", "model: `fixture-fast`", "reasoning_effort: `low`"} {
			if !strings.Contains(instructions, part) {
				t.Fatalf("missing developer instruction %q", part)
			}
		}
		starts, err := os.ReadFile(filepath.Join(projectDir, "provider-starts.txt"))
		if err != nil || len(strings.Fields(string(starts))) != 1 {
			t.Fatalf("provider relaunched across restart: starts=%q, err=%v", starts, err)
		}
		var delegatedRepo string
		if helper := os.Getenv("GODDARD_AGENT_CLI_BINARY"); helper != "" {
			previous := runtime
			// Leave the recipient idle. The durable queue must start it without a desktop.
			const promptID = "21000000-0000-4000-8000-000000000008"
			cmd := exec.CommandContext(ctx, helper, "prompt", recipient, "--text", "assistant-answer", "--delivery", "queue")
			cmd.Env = []string{"HOME=" + home, "PATH=/usr/bin:/bin", "GODDARD_TASK_ID=" + task, "GODDARD_RUNTIME_REQUEST_ID=" + promptID, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "agent-ingress", task, "ingress.json")}
			if out, err := cmd.CombinedOutput(); err != nil {
				t.Fatalf("agent prompt: %s %v", out, err)
			}
			// The sender attribution prefix takes the fixture's general tool-call path.
			waitOutput(recipient, "before")
			var input string
			if err := db.QueryRowContext(ctx, `SELECT json_extract(submission_json,'$.Input') FROM go_stable_submission_intents WHERE task_id=? AND message_id=?`, recipient, promptID).Scan(&input); err != nil || !strings.Contains(input, task) || !strings.HasSuffix(input, "\n\nassistant-answer") {
				t.Fatalf("missing attributed agent input: %v", err)
			}
			var n int
			if err := db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND id=? AND role='user' AND content='assistant-answer'`, recipient, promptID).Scan(&n); err != nil || n != 1 {
				t.Fatalf("agent message count %d: %v", n, err)
			}
			if err := db.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, recipient).Scan(&runtime); err != nil {
				t.Fatal(err)
			}
			const steerID = "21000000-0000-4000-8000-000000000921"
			steerCtx, stopSteer := context.WithTimeout(ctx, 10*time.Second)
			defer stopSteer()
			// Retry the exact CLI request after the first process exits.
			for range 2 {
				steer := exec.CommandContext(steerCtx, helper, "prompt", recipient, "--text", "adjust this turn", "--delivery", "steer")
				steer.Env = []string{"HOME=" + home, "PATH=/usr/bin:/bin", "GODDARD_TASK_ID=" + task, "GODDARD_RUNTIME_REQUEST_ID=" + steerID, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "agent-ingress", task, "ingress.json")}
				if out, e := steer.CombinedOutput(); e != nil {
					t.Fatalf("agent steer: %s %v", out, e)
				}
			}
			if e := db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_agent_steer_intents i JOIN messages m ON m.id=i.delivery_id AND m.session_id=i.target_task AND m.turn_id=i.product_turn_id WHERE i.request_id=? AND i.source_task=? AND i.target_task=? AND m.role='user' AND m.sent_by_task=i.source_task AND m.content='adjust this turn'`, steerID, task, recipient).Scan(&n); e != nil || n != 1 {
				t.Fatalf("steer transcript count %d: %v", n, e)
			}
			inputLog, e := os.ReadFile(filepath.Join(projectDir, "received.jsonl"))
			if e != nil || strings.Count(string(inputLog), `"method": "turn/steer"`) != 1 || !strings.Contains(string(inputLog), "adjust this turn") {
				t.Fatalf("missing attributed provider steer: %v", e)
			}
			send("21000000-0000-4000-8000-000000000010", map[string]any{"type": "cancel"}, recipient)
			send("21000000-0000-4000-8000-000000000009", map[string]any{"type": "closeSession"}, recipient)
			// This helper is connected only to the isolated Rust host and fake provider.
			create := exec.CommandContext(ctx, helper, "create", "--project", projectDir, "--text", "assistant-answer", "--title", "Fixture child", "--output", "json")
			create.Env = []string{"HOME=" + home, "PATH=/usr/bin:/bin", "GODDARD_TASK_ID=" + task, "GODDARD_RUNTIME_REQUEST_ID=21000000-0000-4000-8000-000000000011", "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "agent-ingress", task, "ingress.json")}
			out, err := create.CombinedOutput()
			var child struct {
				ID string `json:"task_id"`
			}
			if err != nil || json.Unmarshal(out, &child) != nil || child.ID == "" {
				t.Fatalf("agent create: %s %v", out, err)
			}
			replay := exec.CommandContext(ctx, helper, create.Args[1:]...)
			replay.Env = create.Env
			again, err := replay.CombinedOutput()
			if err != nil || string(again) != string(out) {
				t.Fatalf("create receipt replay changed: %s %v", again, err)
			}
			waitOutput(child.ID, "assistant done")
			if err := db.QueryRowContext(ctx, `SELECT count(*) FROM sessions s JOIN messages m ON s.id=m.session_id WHERE s.id=? AND s.spawn_group_root=? AND s.title='Fixture child' AND s.provider='codex' AND s.model='fixture' AND json_extract(s.task_configuration,'$.configuration.options.mode')='ask' AND m.sent_by_task=? AND m.content='assistant-answer'`, child.ID, task, task).Scan(&n); err != nil || n != 1 {
				t.Fatalf("child did not inherit access, group or sender: count %d: %v", n, err)
			}
			repo := filepath.Join(t.TempDir(), "fixture-project")
			delegatedRepo = repo
			if err := os.Mkdir(repo, 0700); err != nil {
				t.Fatal(err)
			}
			for _, args := range [][]string{{"init", "-b", "main"}, {"-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "--allow-empty", "-m", "fixture"}} {
				git := exec.CommandContext(ctx, "git", args...)
				git.Dir = repo
				if out, err := git.CombinedOutput(); err != nil {
					t.Fatalf("prepare child repository: %v %s", err, out)
				}
			}
			checkout := exec.CommandContext(ctx, helper, "create", "--project", repo, "--model", "auto", "--workspace", "worktree", "--base-branch", "main", "--text", "assistant-answer", "--output", "json")
			checkout.Env = []string{"HOME=" + home, "PATH=/usr/bin:/bin", "GODDARD_TASK_ID=" + child.ID, "GODDARD_RUNTIME_REQUEST_ID=21000000-0000-4000-8000-000000000012", "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "agent-ingress", child.ID, "ingress.json")}
			out, err = checkout.CombinedOutput()
			var nested struct {
				ID string `json:"task_id"`
			}
			if err != nil || json.Unmarshal(out, &nested) != nil || nested.ID == "" {
				t.Fatalf("agent worktree create: %s %v", out, err)
			}
			waitOutput(nested.ID, "assistant done")
			var path string
			if err := db.QueryRowContext(ctx, `SELECT json_extract(workspace,'$.path') FROM sessions WHERE id=? AND spawn_group_root=? AND json_extract(workspace,'$.kind')='worktree' AND json_extract(workspace,'$.baseBranch')='main' AND json_extract(task_configuration,'$.route_decision.reason')='eval-unconfigured'`, nested.ID, task).Scan(&path); err != nil {
				t.Fatal(err)
			}
			if _, err := os.Stat(filepath.Join(path, "provider-starts.txt")); err != nil || path == repo {
				t.Fatalf("nested provider worktree: %v", err)
			}
			runtime = previous
			send("21000000-0000-4000-8000-000000000016", map[string]any{"type": "agentPrompt", "taskId": clientRecipient, "prompt": "assistant-answer"}, "00000000-0000-0000-0000-000000000000")
			waitOutput(clientRecipient, "assistant done")
			env, err := os.ReadFile(filepath.Join(projectDir, "provider-environment.json"))
			if err != nil || !strings.Contains(string(env), "GODDARD_PARENT_TASK_ID") {
				t.Fatalf("side chat missing its parent task: %s %v", env, err)
			}
		}
		// A senderless child inherits autoAcceptEdits. Reject this before
		// allocating a worktree or saving an unlaunchable Devin task.
		sendChecking("stable Devin requires supervised mode", "21000000-0000-4000-8000-000000000117", map[string]any{
			"type": "agentCreateSession", "project": projectDir, "workspace": "worktree", "baseBranch": "main", "prompt": "unlaunchable child", "provider": "devin",
		}, "00000000-0000-0000-0000-000000000000")
		var orphanCount int
		if err := db.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE provider='devin'`).Scan(&orphanCount); err != nil || orphanCount != 0 {
			t.Fatalf("unexpected Devin tasks after refused creation: %d %v", orphanCount, err)
		}
		for _, tc := range []struct {
			requestID, promptID, sender, mode string
		}{
			{"21000000-0000-4000-8000-000000000013", "21000000-0000-4000-8000-000000000113", task, "ask"},
			{"21000000-0000-4000-8000-000000000014", "21000000-0000-4000-8000-000000000114", "00000000-0000-0000-0000-000000000000", "autoAcceptEdits"},
		} {
			command := map[string]any{"type": "agentCreateSession", "project": projectDir, "workspace": "local", "prompt": "assistant-answer"}
			var expected any
			if tc.sender == task {
				expected = task
			} else {
				command["provider"] = "codex"
				command["model"] = "fixture"
			}
			created := send(tc.requestID, command, tc.sender)
			var reply struct{ SessionID string }
			if json.Unmarshal(created, &reply) != nil || reply.SessionID == "" {
				t.Fatal("missing created session")
			}
			waitOutput(reply.SessionID, "assistant done")
			var count int
			if err := db.QueryRowContext(ctx, `SELECT count(*) FROM sessions s JOIN messages m ON s.id=m.session_id WHERE s.id=? AND s.spawn_group_root IS ? AND s.provider='codex' AND s.model='fixture' AND json_extract(s.task_configuration,'$.configuration.options.mode')=? AND m.sent_by_task IS ? AND m.content='assistant-answer'`, reply.SessionID, expected, tc.mode, expected).Scan(&count); err != nil || count != 1 {
				t.Fatalf("desktop agent creation mode %s: count %d, %v", tc.mode, count, err)
			}
			if os.Getenv("GODDARD_AGENT_CLI_BINARY") != "" {
				send(tc.promptID, map[string]any{"type": "agentPrompt", "taskId": reply.SessionID, "prompt": "abandon", "delivery": "queue"}, tc.sender)
				output := "abandoned"
				if expected != nil {
					output = "before"
				}
				waitOutput(reply.SessionID, output)
				if expected != nil {
					sendChecking("the task's provider does not support steering", "21000000-0000-4000-8000-000000000115", map[string]any{"type": "agentPrompt", "taskId": reply.SessionID, "prompt": "must not queue", "delivery": "steer"}, tc.sender)
					send("21000000-0000-4000-8000-000000000116", map[string]any{"type": "agentPrompt", "taskId": reply.SessionID, "prompt": "after turn"}, tc.sender)
					var queued string
					if err := db.QueryRowContext(ctx, `SELECT json_extract(data,'$.queued_messages') FROM session_details WHERE session_id=?`, reply.SessionID).Scan(&queued); err != nil || !strings.Contains(queued, "after turn") || strings.Contains(queued, "must not queue") {
						t.Fatalf("stable interrupt fallback: %q %v", queued, err)
					}
				}
				if err := db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND sent_by_task IS ? AND content='abandon' AND role='user'`, reply.SessionID, expected).Scan(&count); err != nil || count != 1 {
					t.Fatalf("desktop prompt: count %d: %v", count, err)
				}
			}
		}
		openCommand := map[string]any{
			"type": "boss", "operation": map[string]any{
				"type": "open", "provider": "codex", "model": "fixture", "mode": "ask",
			},
		}
		openChat := func(requestID string) string {
			t.Helper()
			opened := send(requestID, openCommand)
			var reply struct {
				Result struct {
					Type    string
					Session struct{ ID string }
					Project struct{ ID string }
				}
			}
			if err := json.Unmarshal(opened, &reply); err != nil || reply.Result.Type != "session" ||
				reply.Result.Session.ID == "" || reply.Result.Project.ID == "" {
				t.Fatalf("Boss open did not return a chat: %s, %v", opened, err)
			}
			return reply.Result.Session.ID
		}
		defaults := send("20000000-0000-4000-8000-000000000845", map[string]any{"type": "boss", "operation": map[string]any{"type": "personaDefault", "action": map[string]any{"type": "inspect"}}})
		if !strings.Contains(string(defaults), `"type":"personaDefaults"`) || strings.Count(string(defaults), `"shippedRevision":`) != 6 {
			t.Fatal("missing persona defaults")
		}
		firstChat := openChat("20000000-0000-4000-8000-000000000034")
		counsel := func(id string, action map[string]any) json.RawMessage {
			t.Helper()
			return send(id, map[string]any{"type": "boss", "operation": map[string]any{"type": "counsel", "action": action}})
		}
		opened := counsel("20000000-0000-4000-8000-000000000971", openCommand["operation"].(map[string]any))
		var advice struct {
			Result struct{ Session struct{ ID, Title string } }
		}
		if err := json.Unmarshal(opened, &advice); err != nil || advice.Result.Session.ID == "" || advice.Result.Session.ID == firstChat || advice.Result.Session.Title != "Counsel" {
			t.Fatalf("Counsel open: %v %s", err, opened)
		}
		counsel("20000000-0000-4000-8000-000000000972", map[string]any{"type": "rename", "name": "Test advisor"})
		counsel("20000000-0000-4000-8000-000000000973", map[string]any{"type": "regenerateAvatar"})
		viewed := counsel("20000000-0000-4000-8000-000000000974", map[string]any{"type": "view"})
		if !strings.Contains(string(viewed), advice.Result.Session.ID) || !strings.Contains(string(viewed), `"name":"Test advisor"`) {
			t.Fatalf("Counsel state: %s", viewed)
		}
		afterOpen := send("20000000-0000-4000-8000-000000000844", map[string]any{"type": "boss", "operation": map[string]any{"type": "personaDefault", "action": map[string]any{"type": "inspect"}}})
		if string(defaults) != string(afterOpen) {
			t.Fatal("opening Boss replaced the initial persona defaults")
		}
		const customPersona = "20000000-0000-4000-8000-000000000849"
		added := send("20000000-0000-4000-8000-000000000846", map[string]any{"type": "boss", "operation": map[string]any{
			"type": "upsertPersona", "persona": map[string]any{"id": customPersona, "name": "Fixture Reviewer", "permissions": map[string]any{}, "markdown": "review fixture only"},
		}})
		if !strings.Contains(string(added), customPersona) {
			t.Fatal("custom persona missing from roster")
		}
		doc := send("20000000-0000-4000-8000-000000000847", map[string]any{"type": "boss", "operation": map[string]any{"type": "readFile", "path": "personas/" + customPersona + "/PERSONA.md"}})
		if !strings.Contains(string(doc), "review fixture only") {
			t.Fatal("missing persona file")
		}
		removed := send("20000000-0000-4000-8000-000000000848", map[string]any{"type": "boss", "operation": map[string]any{"type": "deletePersona", "personaId": customPersona}})
		if strings.Contains(string(removed), customPersona) {
			t.Fatal("custom persona remained in roster")
		}
		bossHistory := send("20000000-0000-4000-8000-000000000821", map[string]any{"type": "boss", "operation": map[string]any{"type": "historySearch", "query": "first prompt"}})
		if !strings.Contains(string(bossHistory), `"taskId":"`+task+`"`) || !strings.Contains(string(bossHistory), `"type":"historySearch"`) {
			t.Fatal("Boss history missed ordinary task")
		}
		bossTranscript := send("20000000-0000-4000-8000-000000000822", map[string]any{"type": "boss", "operation": map[string]any{"type": "transcript", "sessionId": task}})
		if !strings.Contains(string(bossTranscript), "first prompt") || !strings.Contains(string(bossTranscript), `"type":"transcript"`) {
			t.Fatal("Boss transcript did not open history hit")
		}
		if reopened := openChat("20000000-0000-4000-8000-000000000035"); reopened != firstChat {
			t.Fatalf("Boss reopen replaced %s with %s", firstChat, reopened)
		}

		runtime = "20000000-0000-4000-8000-000000000037"
		bossWorkspace := filepath.Join(root, "boss", "workspace")
		startBossChat := map[string]any{
			"type": "start", "options": map[string]any{
				"provider": "codex", "binary": provider, "cwd": bossWorkspace,
				"mode": "ask", "model": "fixture", "computerUseEnabled": false,
			},
		}
		// Production settings can change while the scheduler is running.
		settingsPath := filepath.Join(home, ".goddard", "settings.json")
		savedSettings, err := os.ReadFile(settingsPath)
		if err != nil {
			t.Fatal(err)
		}
		var disabled map[string]json.RawMessage
		if err = json.Unmarshal(savedSettings, &disabled); err != nil {
			t.Fatal(err)
		}
		disabled["boss_experiment_enabled"] = json.RawMessage("false")
		disabledSettings, err := json.Marshal(disabled)
		if err != nil {
			t.Fatal(err)
		}
		if err = os.WriteFile(settingsPath, disabledSettings, 0600); err != nil {
			t.Fatal(err)
		}
		const off = "Boss is disabled by the experiment setting"
		sendChecking(off, "20000000-0000-4000-8000-000000000896", map[string]any{"type": "boss", "operation": map[string]any{"type": "view"}})
		sendChecking(off, "20000000-0000-4000-8000-000000000897", map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": firstChat, "action": map[string]any{"type": "stop"}}})
		sendChecking(off, "20000000-0000-4000-8000-000000000898", map[string]any{"type": "employeeComposerPrompt", "viewedEmployeeId": task, "submissionId": "20000000-0000-4000-8000-000000000899", "prompt": "disabled", "delivery": "queue"})
		sendChecking(off, "20000000-0000-4000-8000-000000000900", map[string]any{"type": "boss", "operation": map[string]any{"type": "summon", "jobTitle": "Disabled", "prompt": "blocked", "project": projectDir, "workGoal": "actor"}})
		if err = os.WriteFile(settingsPath, savedSettings, 0600); err != nil {
			t.Fatal(err)
		}
		summoned := send("20000000-0000-4000-8000-000000000032", map[string]any{
			"type": "boss", "operation": map[string]any{
				"type": "summon", "jobTitle": " Candidate Boss Actor ", "icon": "brain", "project": projectDir,
				"provider": "codex", "model": "fixture", "workGoal": "actor", "purpose": "building", "prompt": "cancel",
				"permissions": map[string]any{"integrationIds": []string{"fixture-only"}, "summonEmployees": true},
				"newOutcome":  map[string]string{"outcome": "Verify candidate dispatch"},
			},
		})
		var bossReply struct{ Result struct{ SessionID string } }
		if err := json.Unmarshal(summoned, &bossReply); err != nil || bossReply.Result.SessionID == "" {
			t.Fatalf("Boss summon produced no task: %s, %v", summoned, err)
		}
		waitOutput(bossReply.Result.SessionID, "waiting")
		identityRaw, _, err := boss.ReadSnapshot(ctx, db)
		var names struct {
			NameCursor uint64
			Identity   boss.EmployeeIdentity
			Employees  []struct {
				SessionID, Icon, JobTitle string
				Identity                  boss.EmployeeIdentity
			}
		}
		if err != nil || json.Unmarshal(identityRaw, &names) != nil || names.NameCursor == 0 {
			t.Fatal("missing employee identity", err)
		}
		var title string
		if err = db.QueryRowContext(ctx, "SELECT title FROM sessions WHERE id=?", bossReply.Result.SessionID).Scan(&title); err != nil {
			t.Fatal(err)
		}
		matched := false
		for _, e := range names.Employees {
			if e.SessionID == bossReply.Result.SessionID {
				matched = e.Identity.ID == e.SessionID && e.Identity.Name == title && e.Identity.AvatarStyle == names.Identity.AvatarStyle && e.Icon == "brain" && e.JobTitle == "Candidate Boss Actor"
			}
		}
		if !matched {
			t.Fatal("session title, role or icon differs from assigned identity")
		}
		received, err = os.ReadFile(filepath.Join(projectDir, "received.jsonl"))
		if err != nil {
			t.Fatal(err)
		}
		sawRole := false
		for _, line := range strings.Split(strings.TrimSpace(string(received)), "\n") {
			var call struct {
				Method string
				Params struct{ Input []struct{ Text string } }
			}
			if json.Unmarshal([]byte(line), &call) != nil || call.Method != "turn/start" || len(call.Params.Input) != 1 {
				continue
			}
			text := call.Params.Input[0].Text
			if strings.Contains(text, "whose job title is Candidate Boss Actor") && strings.Contains(text, "Your supervisor is task "+firstChat) && strings.Contains(text, "Advance your assigned outcome.") && strings.HasSuffix(text, "</boss-persona>\n\ncancel") {
				sawRole = true
			}
		}
		if !sawRole {
			t.Fatal("provider did not receive the employee role")
		}
		var employeePrompt string
		if err = db.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=? AND role='user' AND COALESCE(hidden,0)=0`, bossReply.Result.SessionID).Scan(&employeePrompt); err != nil || employeePrompt != "cancel" {
			t.Fatal("employee transcript changed", err)
		}
		for index, delivery := range []string{"steer", "interrupt"} {
			submission := fmt.Sprintf("20000000-0000-4000-8000-%012d", 911+index)
			prompt := "redirect running employee via " + delivery
			for attempt := 0; attempt < 2; attempt++ {
				request := fmt.Sprintf("20000000-0000-4000-8000-%012d", 913+index*2+attempt)
				send(request, map[string]any{"type": "employeeComposerPrompt", "viewedEmployeeId": bossReply.Result.SessionID, "submissionId": submission, "prompt": prompt, "delivery": delivery}, bossReply.Result.SessionID)
			}
			for deadline := time.Now().Add(10 * time.Second); ; time.Sleep(25 * time.Millisecond) {
				var count int
				if err := db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND id=? AND role='user' AND content=? AND turn_id IS NOT NULL`, bossReply.Result.SessionID, submission, prompt).Scan(&count); err != nil {
					t.Fatal(err)
				}
				if count == 1 {
					break
				}
				if time.Now().After(deadline) {
					t.Fatal("employee composer steer missing", delivery)
				}
			}
			log, err := os.ReadFile(filepath.Join(projectDir, "received.jsonl"))
			if err != nil || strings.Count(string(log), prompt) != 1 {
				t.Fatal("employee steer delivery count", delivery, err)
			}
		}
		helper := os.Getenv("GODDARD_TEST_BOSS_AGENT_HELPER")
		runEmployee := func(employee string, args ...string) ([]byte, error) {
			command := exec.CommandContext(ctx, helper, args...)
			command.Dir = projectDir
			command.Env = []string{"HOME=" + home, "PATH=" + os.Getenv("PATH"), "GODDARD_TASK_ID=" + employee, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "boss", "agent-ingress", employee, "ingress.json")}
			return command.CombinedOutput()
		}
		employeeCommand := func(args ...string) ([]byte, error) { return runEmployee(bossReply.Result.SessionID, args...) }
		reportBlocker := func(message, output string, want int) {
			t.Helper()
			employee := bossReply.Result.SessionID
			if output, err := employeeCommand("boss", "report-blocker", "--text", message); err != nil {
				t.Fatalf("scoped report: %v %s", err, output)
			}
			var queued int
			if err := db.QueryRowContext(ctx, `SELECT count(*) FROM session_details d,json_each(d.data,'$.queued_messages') q
				WHERE d.session_id=? AND json_extract(q.value,'$.report_trigger.employee')=?`, firstChat, employee).Scan(&queued); err != nil || queued != 1 {
				t.Fatal("employee report did not wait for sender settlement", queued, err)
			}
			send(fmt.Sprintf("20000000-0000-4000-8000-%012d", 920+want), map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": employee, "action": map[string]string{"type": "steer", "prompt": "finish reporting"}}})
			waitOutput(firstChat, output)
			var count int
			if err := db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND hidden=1 AND sent_by_task=? AND json_extract(report_trigger,'$.kind')='blocker' AND json_extract(report_trigger,'$.eventId')=id`, firstChat, employee).Scan(&count); err != nil || count != want {
				t.Fatalf("Boss report count %d: %v", count, err)
			}
			send(fmt.Sprintf("20000000-0000-4000-8000-%012d", 930+want), map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": employee, "action": map[string]string{"type": "prompt", "delivery": "queue", "prompt": "cancel"}}})
			for deadline := time.Now().Add(10 * time.Second); ; time.Sleep(25 * time.Millisecond) {
				var running bool
				if err := db.QueryRowContext(ctx, `SELECT json_extract(data,'$.turns[#-1].status')='running' FROM session_details WHERE session_id=?`, employee).Scan(&running); err != nil {
					t.Fatal(err)
				}
				if running {
					break
				}
				if time.Now().After(deadline) {
					t.Fatal("employee did not start another turn")
				}
			}
		}

		for i, op := range []map[string]any{
			{"type": "markGoalsViewed"},
			{"type": "setEmployeeAttention", "sessionId": bossReply.Result.SessionID, "needsAttention": true},
			{"type": "markEmployeeViewed", "sessionId": bossReply.Result.SessionID},
			{"type": "setEmployeeAttention", "sessionId": bossReply.Result.SessionID, "needsAttention": false},
		} {
			payload := send(fmt.Sprintf("20000000-0000-4000-8000-%012d", 946+i), map[string]any{"type": "boss", "operation": op})
			var saved struct{ Result struct{ Type string } }
			if err := json.Unmarshal(payload, &saved); err != nil || saved.Result.Type != "saved" {
				t.Fatal(op, string(payload), err)
			}
		}

		if helper != "" {
			path := filepath.Join(projectDir, "fixture-report.md")
			if err := os.WriteFile(path, []byte("fixture report"), 0600); err != nil {
				t.Fatal(err)
			}
			out, err := employeeCommand("boss", "deliverable", "publish", path, "--name", "Report", "--output", "json")
			if err != nil {
				t.Fatalf("deliverable publish %v %s", err, out)
			}
			var published struct {
				Type, Reference string
				Deliverable     struct{ ID, Name, Path, SourcePath string }
			}
			if json.Unmarshal(out, &published) != nil || published.Type != "deliverablePublished" || published.Deliverable.Name != "Report" || published.Deliverable.SourcePath != path || published.Reference != "deliverable:"+published.Deliverable.ID {
				t.Fatal("Rust CLI could not decode deliverable", string(out))
			}
			if err := os.Remove(path); err != nil {
				t.Fatal(err)
			}
			if data, err := os.ReadFile(published.Deliverable.Path); err != nil || string(data) != "fixture report" {
				t.Fatal("missing deliverable copy", err)
			}
			send("20000000-0000-4000-8000-000000000945", map[string]any{"type": "boss", "operation": map[string]any{"type": "dismissDeliverable", "id": published.Deliverable.ID}})
			if _, err := os.Stat(published.Deliverable.Path); !os.IsNotExist(err) {
				t.Fatal("dismissed copy retained", err)
			}
			const plan = "plans/candidate.md"
			send("20000000-0000-4000-8000-000000000835", map[string]any{"type": "boss", "operation": map[string]any{"type": "writeFile", "path": plan, "content": "candidate plan body"}})
			if out, err := employeeCommand("boss", "file", "list", "plans"); err != nil || !strings.Contains(string(out), "candidate.md") {
				t.Fatalf("employee list: %v %s", err, out)
			}
			if out, err := employeeCommand("boss", "file", "write", plan, "--text", "unexpected"); err == nil {
				t.Fatalf("employee write succeeded: %s", out)
			}
			if out, err := employeeCommand("boss", "file", "read", plan); err != nil || !strings.Contains(string(out), "candidate plan body") {
				t.Fatalf("employee read: %v %s", err, out)
			}
			reportBlocker("cold-fixture-blocker", "cold blocker received", 1)
			runtime = "00000000-0000-0000-0000-000000000000"
			send("20000000-0000-4000-8000-000000000836", map[string]any{"type": "closeSession"}, firstChat)
			runtime = "20000000-0000-4000-8000-000000000037"
		}
		send("20000000-0000-4000-8000-000000000036", startBossChat, firstChat)
		if os.Getenv("GODDARD_TEST_BOSS_AGENT_HELPER") != "" {
			env, err := os.ReadFile(filepath.Join(bossWorkspace, "provider-environment.json"))
			if err != nil || !strings.Contains(string(env), `"GODDARD_RUNTIME_INGRESS"`) {
				t.Fatalf("Boss provider did not receive scoped CLI provisioning: %v", err)
			}
		}
		send("20000000-0000-4000-8000-000000000038", map[string]any{"type": "closeSession"}, firstChat)
		runtime = "20000000-0000-4000-8000-000000000039"
		send("20000000-0000-4000-8000-000000000040", startBossChat, firstChat)
		bossStarts, err := os.ReadFile(filepath.Join(bossWorkspace, "provider-starts.txt"))
		if err != nil || len(strings.Fields(string(bossStarts))) != 1 {
			t.Fatalf("Boss chat provider relaunched on reattach: starts=%q, err=%v", bossStarts, err)
		}

		if helper != "" {
			reportBlocker("fixture-blocker", "blocker received", 2)
			project := projectDir
			if delegatedRepo != "" {
				project = delegatedRepo
			}
			args := []string{"boss", "act", "--title", "Delegated fixture", "--text", "Delegated review", "--purpose", "helping", "--project", project, "--new-outcome-json", `{"outcome":"Review delegated task"}`, "--permissions-json", `{"integrationIds":["other","fixture-only"],"computerUse":true}`, "--output", "json"}
			if delegatedRepo != "" {
				args = append(args, "--workspace", "worktree", "--base-branch", "main")
			}
			if _, err := employeeCommand(append(args, "--boss-authority")...); err == nil {
				t.Fatal("employee minted Boss authority")
			}
			out, err := employeeCommand(args...)
			if err != nil {
				t.Fatalf("delegated summon: %v %s", err, out)
			}
			var child struct{ ID string }
			if json.Unmarshal(out, &child) != nil || child.ID == "" {
				t.Fatal("missing delegated employee ID")
			}
			waitOutput(child.ID, "before")
			var checkout, delegatedOutcome string
			if delegatedRepo != "" {
				if err = db.QueryRowContext(ctx, `SELECT json_extract(workspace,'$.path') FROM sessions WHERE id=? AND json_extract(workspace,'$.kind')='worktree' AND json_extract(workspace,'$.baseBranch')='main'`, child.ID).Scan(&checkout); err != nil {
					t.Fatal("missing delegated checkout", err)
				}
				if _, err = os.Stat(filepath.Join(checkout, "provider-starts.txt")); err != nil || checkout == delegatedRepo {
					t.Fatal("delegated provider ran outside its worktree", err)
				}
				if out, err := employeeCommand("boss", "act", "--title", "Invalid takeover", "--text", "review", "--purpose", "helping", "--project", delegatedRepo, "--workspace", "adopt", "--adopt-worktree", checkout, "--new-outcome-json", `{"outcome":"Invalid takeover"}`); err == nil || !strings.Contains(string(out), "still active") {
					t.Fatalf("live worktree adoption: %s %v", out, err)
				}
			}
			raw, _, err := boss.ReadSnapshot(ctx, db)
			var roster struct {
				Employees []struct {
					SessionID, SupervisorID string
					Ticket                  struct{ Provider, Model, OutcomeID string }
					Permissions             struct {
						ComputerUse    bool
						IntegrationIDs []string
					}
				}
			}
			if err != nil || json.Unmarshal(raw, &roster) != nil {
				t.Fatal("missing delegated roster", err)
			}
			verified := false
			for _, e := range roster.Employees {
				if e.SessionID == child.ID {
					delegatedOutcome = e.Ticket.OutcomeID
					verified = e.Ticket.Provider == "codex" && e.Ticket.Model == "fixture" && e.SupervisorID == bossReply.Result.SessionID && !e.Permissions.ComputerUse && len(e.Permissions.IntegrationIDs) == 1 && e.Permissions.IntegrationIDs[0] == "fixture-only"
				}
			}
			if !verified {
				t.Fatal("delegation exceeded supervisor grants")
			}
			if out, err := employeeCommand("boss", "prompt", child.ID, "--text", "change delegated direction", "--delivery", "steer"); err != nil {
				t.Fatalf("supervisor steer: %v %s", err, out)
			}
			for deadline := time.Now().Add(10 * time.Second); ; time.Sleep(25 * time.Millisecond) {
				var count int
				if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND role='user' AND sent_by_task=? AND content='change delegated direction' AND turn_id IS NOT NULL`, child.ID, bossReply.Result.SessionID).Scan(&count); err != nil {
					t.Fatal(err)
				}
				if count == 1 {
					break
				}
				if time.Now().After(deadline) {
					t.Fatal("supervisor steer lost sender or original prompt")
				}
			}
			providerDir := project
			if checkout != "" {
				providerDir = checkout
			}
			providerLog, err := os.ReadFile(filepath.Join(providerDir, "received.jsonl"))
			if err != nil || !strings.Contains(string(providerLog), "task id "+bossReply.Result.SessionID+")") || strings.Count(string(providerLog), "change delegated direction") != 1 {
				t.Fatal("provider did not receive supervisor envelope", err)
			}
			send("20000000-0000-4000-8000-000000000917", map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": child.ID, "action": map[string]string{"type": "steer", "prompt": "finish delegated review", "jobTitle": "  Reviewer  "}}})
			var title string
			if err = db.QueryRowContext(ctx, `SELECT json_extract(data,'$.jobTitle') FROM boss_records WHERE collection='employees' AND json_extract(data,'$.sessionId')=?`, child.ID).Scan(&title); err != nil || title != "Reviewer" {
				t.Fatal("steer retitle", title, err)
			}
			if out, err := employeeCommand("boss", "prompt", child.ID, "--text", "supervisor followup", "--delivery", "queue"); err != nil {
				t.Fatalf("queue supervisor prompt: %v %s", err, out)
			}
			var sender string
			if err = db.QueryRowContext(ctx, `SELECT json_extract(q.value,'$.source.agent.sentBy') FROM session_details d, json_each(d.data,'$.queued_messages') q WHERE d.session_id=? AND json_extract(q.value,'$.content')='supervisor followup'`, child.ID).Scan(&sender); err != nil || sender != bossReply.Result.SessionID {
				t.Fatal("missing supervisor attribution", err)
			}
			if out, err := runEmployee(child.ID, "boss", "report-blocker", "--text", "delegated blocker"); err != nil {
				t.Fatalf("delegated blocker: %v %s", err, out)
			}
			send("20000000-0000-4000-8000-000000000918", map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": child.ID, "action": map[string]string{"type": "steer", "prompt": "finish reporting"}}})
			// The queued follow-up can start before the supervisor checks the
			// report. Let it settle too, so either ordering permits delivery.
			waitOutput(child.ID, "followup complete")
			for deadline := time.Now().Add(12 * time.Second); ; time.Sleep(30 * time.Millisecond) {
				var count int
				if err := db.QueryRowContext(ctx, `SELECT count(*) FROM messages m JOIN session_details d ON d.session_id=m.session_id
					WHERE m.session_id=? AND m.sent_by_task=? AND m.hidden=1 AND m.content LIKE '%delegated blocker'
					AND json_extract(m.report_trigger,'$.boundary')='steer' AND json_extract(m.report_trigger,'$.eventId')=m.id
					AND m.turn_id=json_extract(d.data,'$.turns[#-1].id') AND json_extract(d.data,'$.turns[#-1].status')='running'
					AND NOT EXISTS(SELECT 1 FROM json_each(d.data,'$.queued_messages') q WHERE json_extract(q.value,'$.id')=m.id)`, bossReply.Result.SessionID, child.ID).Scan(&count); err != nil {
					t.Fatal(err)
				}
				if count == 1 {
					break
				}
				if time.Now().After(deadline) {
					for _, task := range []string{child.ID, bossReply.Result.SessionID} {
						var status string
						var queue, receipts, reports int
						if err := db.QueryRowContext(ctx, `SELECT json_extract(d.data,'$.turns[#-1].status'),coalesce(json_array_length(d.data,'$.queued_messages'),0),
	(SELECT count(*) FROM boss_records r,json_each(r.data,'$.ticket.composerReceipts') j WHERE json_extract(r.data,'$.sessionId')=d.session_id AND json_extract(j.value,'$.report') IS NOT NULL),
	(SELECT count(*) FROM messages m WHERE m.session_id=d.session_id AND m.report_trigger IS NOT NULL)
	FROM session_details d WHERE d.session_id=?`, task).Scan(&status, &queue, &receipts, &reports); err != nil {
							t.Fatal(err)
						}
						t.Logf("child=%t status=%s queue=%d receipts=%d reports=%d", task == child.ID, status, queue, receipts, reports)
					}
					t.Fatal("delegated blocker did not join open supervisor turn")
				}
			}
			send("20000000-0000-4000-8000-000000000885", map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": child.ID, "action": map[string]string{"type": "stop"}}})
			if checkout != "" {
				note := filepath.Join(checkout, "prior-work.txt")
				if err = os.WriteFile(note, []byte("keep"), 0600); err != nil {
					t.Fatal(err)
				}
				out, err = employeeCommand("boss", "act", "--title", "Take over", "--text", "Delegated review", "--purpose", "helping", "--project", delegatedRepo, "--workspace", "adopt", "--adopt-worktree", checkout, "--outcome-id", delegatedOutcome, "--output", "json")
				var successor struct{ ID string }
				if err != nil || json.Unmarshal(out, &successor) != nil || successor.ID == "" {
					t.Fatalf("adopt expired checkout: %s %v", out, err)
				}
				waitOutput(successor.ID, "before")
				var adoptedBy, path string
				if err = db.QueryRowContext(ctx, `SELECT json_extract(old.workspace,'$.adoptedBy'),json_extract(next.workspace,'$.path') FROM sessions old, sessions next WHERE old.id=? AND next.id=?`, child.ID, successor.ID).Scan(&adoptedBy, &path); err != nil || adoptedBy != successor.ID || path != checkout {
					t.Fatal("worktree ownership did not transfer", err)
				}
				if data, err := os.ReadFile(note); err != nil || string(data) != "keep" {
					t.Fatal("adoption changed uncommitted work", err)
				}
				correct := exec.CommandContext(ctx, helper, "boss", "prompt", successor.ID, "--text", "coordinator correction", "--delivery", "queue")
				correct.Dir = bossWorkspace
				correct.Env = []string{"HOME=" + home, "PATH=" + os.Getenv("PATH"), "GODDARD_TASK_ID=" + firstChat, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "boss", "agent-ingress", firstChat, "ingress.json")}
				if out, err := correct.CombinedOutput(); err != nil {
					t.Fatalf("coordinator prompt: %s %v", out, err)
				}
				deadline := time.Now().Add(10 * time.Second)
				for {
					var n int
					if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND sent_by_task=? AND content='coordinator correction' AND role='user'`, successor.ID, firstChat).Scan(&n); err != nil {
						t.Fatal(err)
					}
					if n == 1 {
						break
					}
					if time.Now().After(deadline) {
						t.Fatalf("coordinator correction deliveries: %d", n)
					}
					time.Sleep(20 * time.Millisecond)
				}
				for index, kind := range []string{"local", "worktree"} {
					action := map[string]string{"type": "setWorkspace", "workspace": kind}
					if kind == "worktree" {
						action["baseBranch"] = "main"
					}
					request := map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": successor.ID, "action": action}}
					var prepared string
					if kind == "local" {
						send("20000000-0000-4000-8000-000000000901", request)
					} else {
						if _, err = db.ExecContext(ctx, `CREATE TRIGGER reject_move BEFORE UPDATE ON sessions WHEN OLD.workspace IS NULL AND json_extract(NEW.workspace,'$.kind')='worktree' BEGIN SELECT RAISE(ABORT,'move interrupted'); END`); err != nil {
							t.Fatal(err)
						}
						sendChecking("move interrupted", "20000000-0000-4000-8000-000000000902", request)
						pending, err := boss.PendingWorkspaceChange(ctx, db, successor.ID)
						if err != nil || pending == nil || pending.From != path || pending.Path == "" {
							t.Fatal("lost prepared workspace", pending, err)
						}
						prepared = pending.Path
						if _, err = db.ExecContext(ctx, "DROP TRIGGER reject_move"); err != nil {
							t.Fatal(err)
						}
					}
					deadline = time.Now().Add(15 * time.Second)
					for {
						var hidden int
						var target string
						err = db.QueryRowContext(ctx, `SELECT coalesce(json_extract(s.workspace,'$.path'),p.path),(SELECT count(*) FROM messages WHERE session_id=s.id AND hidden=1 AND content='Continue the job you were assigned.') FROM sessions s JOIN projects p ON s.project_id=p.id JOIN boss_records r ON s.id=json_extract(r.data,'$.sessionId') WHERE s.id=? AND r.collection='employees' AND r.lifecycle='working'`, successor.ID).Scan(&target, &hidden)
						if err == nil && hidden == index+1 {
							root, err := filepath.EvalSymlinks(delegatedRepo)
							if err != nil {
								t.Fatal(err)
							}
							if (kind == "local") != (root == target) || target == checkout || prepared != "" && target != prepared {
								t.Fatal("wrong employee checkout", target)
							}
							input, err := os.ReadFile(filepath.Join(target, "received.jsonl"))
							if err == nil && strings.Contains(string(input), "your working directory is now "+target) && strings.Contains(string(input), "in before, "+path+", still exists") {
								path = target
								break
							}
						}
						if time.Now().After(deadline) {
							t.Fatal("workspace continuation did not run", kind, target, hidden, err)
						}
						time.Sleep(20 * time.Millisecond)
					}
					if data, err := os.ReadFile(note); err != nil || string(data) != "keep" {
						t.Fatal("workspace move disturbed prior work", err)
					}
				}
				send("20000000-0000-4000-8000-000000000887", map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": successor.ID, "action": map[string]string{"type": "stop"}}})
			}

		}
		send("20000000-0000-4000-8000-000000000886", map[string]any{"type": "boss", "operation": map[string]any{
			"type": "control", "sessionId": bossReply.Result.SessionID, "action": map[string]any{"type": "setResources", "resources": map[string]any{"exclusive": []string{"fixture-tool"}}},
		}})
		resourceDeadline := time.Now().Add(10 * time.Second)
		for {
			raw, _, err := boss.ReadSnapshot(ctx, db)
			var roster struct {
				Employees []struct {
					SessionID, State string
					Ticket           struct {
						Reservation, PendingReservation string
						Resources                       struct{ Exclusive []string }
					}
				}
			}
			if err != nil || json.Unmarshal(raw, &roster) != nil {
				t.Fatal("resource roster unavailable", err)
			}
			updated := false
			for _, e := range roster.Employees {
				if e.SessionID == bossReply.Result.SessionID {
					updated = e.State == "working" && e.Ticket.Reservation != "" && e.Ticket.PendingReservation == "" && strings.Join(e.Ticket.Resources.Exclusive, ",") == "fixture-tool"
				}
			}
			if updated {
				break
			}
			if time.Now().After(resourceDeadline) {
				t.Fatal("live employee resource grant did not settle", roster.Employees)
			}
			time.Sleep(20 * time.Millisecond)
		}
		if helper != "" {
			if output, err := employeeCommand("resource", "run", "--json", `{"resources":{"exclusive":["fixture-tool"]},"purpose":"borrow the replacement","wait_seconds":1}`, "--", "/usr/bin/true"); err != nil {
				t.Fatalf("employee failed to borrow updated grant: %v %s", err, output)
			}
		}
		send("20000000-0000-4000-8000-000000000884", map[string]any{"type": "boss", "operation": map[string]any{
			"type": "control", "sessionId": bossReply.Result.SessionID, "action": map[string]any{"type": "setPermissions", "permissions": map[string]any{"integrationIds": []string{}}},
		}})
		waitOutput(bossReply.Result.SessionID, "before")
		var restarts int
		if err = db.QueryRowContext(ctx, `SELECT COUNT(*) FROM messages WHERE session_id=? AND role='user' AND content LIKE 'Your supervisor updated your permissions.%'`, bossReply.Result.SessionID).Scan(&restarts); err != nil || restarts != 1 {
			t.Fatal("missing permission continuation", restarts, err)
		}
		waitGeneration := func(after int) int {
			t.Helper()
			deadline := time.Now().Add(12 * time.Second)
			for {
				var generation int
				err := db.QueryRowContext(ctx, `SELECT json_extract(r.data,'$.ticket.generation') FROM boss_records r JOIN session_details d ON d.session_id=json_extract(r.data,'$.sessionId') JOIN sessions s ON s.id=d.session_id WHERE r.collection='employees' AND d.session_id=? AND json_extract(r.data,'$.state')='working' AND json_extract(d.data,'$.turns[#-1].status')='running' AND s.model=json_extract(r.data,'$.ticket.model') AND s.reasoning_effort IS json_extract(r.data,'$.ticket.reasoningEffort')`, bossReply.Result.SessionID).Scan(&generation)
				if err == nil && generation > after {
					return generation
				}
				if time.Now().After(deadline) {
					var observed string
					inspectErr := db.QueryRowContext(ctx, `SELECT json_object(
                        'generation',json_extract(r.data,'$.ticket.generation'),
                        'state',r.lifecycle,'session',s.status,'turn',json_extract(d.data,'$.turns[#-1].status'),
                        'modelMatches',s.model=json_extract(r.data,'$.ticket.model'),
                        'effortMatches',s.reasoning_effort IS json_extract(r.data,'$.ticket.reasoningEffort'))
                        FROM boss_records r LEFT JOIN sessions s ON s.id=json_extract(r.data,'$.sessionId')
                        LEFT JOIN session_details d ON d.session_id=s.id
                        WHERE r.collection='employees' AND json_extract(r.data,'$.sessionId')=?`, bossReply.Result.SessionID).Scan(&observed)
					t.Fatalf("employee generation after %d did not start: %v, observed %s (inspection error %v)", after, err, observed, inspectErr)
				}
				time.Sleep(20 * time.Millisecond)
			}
		}
		generation := waitGeneration(0)
		// Fail after retirement but before the replacement is visible.
		if _, err = db.ExecContext(ctx, `CREATE TRIGGER reject_model BEFORE UPDATE ON sessions WHEN NEW.model='gpt-5.5' AND OLD.model='fixture' BEGIN SELECT RAISE(ABORT,'model write interrupted'); END`); err != nil {
			t.Fatal(err)
		}
		sendChecking("model write interrupted", "20000000-0000-4000-8000-000000000888", map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": bossReply.Result.SessionID, "action": map[string]string{"type": "setModel", "provider": "codex", "model": "gpt-5.5-extra-high"}}})
		pending, err := boss.PendingModelChange(ctx, db, bossReply.Result.SessionID)
		if err != nil || pending == nil || pending.Generation != uint64(generation) {
			t.Fatal("lost model retirement", pending, err)
		}
		if _, err = db.ExecContext(ctx, "DROP TRIGGER reject_model"); err != nil {
			t.Fatal(err)
		}
		if next := waitGeneration(generation); next != generation+1 {
			t.Fatal("unexpected replacement generation", next)
		}
		if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages m JOIN sessions s ON s.id=m.session_id WHERE m.session_id=? AND s.model='gpt-5.5' AND s.reasoning_effort='xhigh' AND m.role='user' AND m.content LIKE 'You were interrupted — your supervisor changed your model configuration to Codex CLI gpt-5.5 at xhigh effort.%'`, bossReply.Result.SessionID).Scan(&restarts); err != nil || restarts != 1 {
			t.Fatal("model continuation", restarts, err)
		}
		send("20000000-0000-4000-8000-000000000033", map[string]any{
			"type": "boss", "operation": map[string]any{
				"type": "control", "sessionId": bossReply.Result.SessionID, "action": map[string]string{"type": "stop"},
			},
		})
		snapshot, _, err := boss.ReadSnapshot(ctx, db)
		if err != nil || !strings.Contains(string(snapshot), `"state":"expired"`) {
			t.Fatalf("Boss employee was not settled: %s, %v", snapshot, err)
		}
		send("20000000-0000-4000-8000-000000000882", map[string]any{
			"type": "boss", "operation": map[string]any{"type": "control", "sessionId": bossReply.Result.SessionID, "action": map[string]string{"type": "setPurpose", "purpose": "helping"}},
		})
		snapshot, _, err = boss.ReadSnapshot(ctx, db)
		if err != nil || !strings.Contains(string(snapshot), `"purpose":"helping"`) || !strings.Contains(string(snapshot), `"state":"expired"`) {
			t.Fatal("purpose edit lost or employee revived", err)
		}
		send("20000000-0000-4000-8000-000000000889", map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": bossReply.Result.SessionID, "action": map[string]string{"type": "setModel", "provider": "codex", "model": "gpt-5.5", "reasoningEffort": "medium"}}})
		if next := waitGeneration(generation + 1); next != generation+2 {
			t.Fatal("unexpected resumed generation", next)
		}
		if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages m JOIN sessions s ON s.id=m.session_id WHERE m.session_id=? AND s.reasoning_effort='medium' AND m.role='user' AND m.content LIKE 'Your supervisor changed your model configuration to Codex CLI gpt-5.5. Verify%'`, bossReply.Result.SessionID).Scan(&restarts); err != nil || restarts != 1 {
			t.Fatal("expired model continuation", restarts, err)
		}
		// The failed write must not duplicate the notice and changing effort
		// on the same model must not append another one.
		var notice string
		if err = db.QueryRowContext(ctx, `SELECT count(*),coalesce(max(content),'') FROM messages WHERE session_id=? AND role='system' AND json_extract(notice,'$.kind')='modelSwitched'`, bossReply.Result.SessionID).Scan(&restarts, &notice); err != nil || restarts != 1 || notice != "Switched model: fixture → gpt-5.5" {
			t.Fatal("model notice", restarts, notice, err)
		}
		send("20000000-0000-4000-8000-000000000890", map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": bossReply.Result.SessionID, "action": map[string]string{"type": "stop"}}})
		// Let the employee finish a turn before changing its grants. This
		// retires the host without scheduling an interruption continuation.
		employeeControl := func(id string, action map[string]any) {
			t.Helper()
			send("20000000-0000-4000-8000-000000000"+id, map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": bossReply.Result.SessionID, "action": action}})
		}
		employeeControl("891", map[string]any{"type": "prompt", "prompt": "assistant-answer"})
		idleDeadline := time.Now().Add(12 * time.Second)
		for {
			var ready int
			if err = db.QueryRowContext(ctx, `SELECT count(*) FROM sessions s JOIN messages m ON m.session_id=s.id JOIN boss_records r ON json_extract(r.data,'$.sessionId')=s.id WHERE s.id=? AND s.status='idle' AND m.role='assistant' AND m.content='assistant done' AND r.collection='employees' AND r.lifecycle='working'`, bossReply.Result.SessionID).Scan(&ready); err != nil {
				t.Fatal(err)
			}
			if ready == 1 {
				break
			}
			if time.Now().After(idleDeadline) {
				t.Fatal("employee did not settle after revival")
			}
			time.Sleep(20 * time.Millisecond)
		}
		employeeControl("892", map[string]any{"type": "setPermissions", "permissions": map[string]any{"integrationIds": []string{"fixture-only"}}})
		employeeControl("895", map[string]any{"type": "setModel", "provider": "codex", "model": "gpt-5.5", "reasoningEffort": "high"})
		var idleGeneration int
		if err = db.QueryRowContext(ctx, `SELECT json_extract(r.data,'$.ticket.generation') FROM sessions s JOIN boss_records r ON s.id=json_extract(r.data,'$.sessionId') WHERE s.id=? AND r.collection='employees' AND r.lifecycle='working' AND s.status='idle' AND s.reasoning_effort='high' AND json_extract(r.data,'$.ticket.reasoningEffort')='high' AND json_extract(r.data,'$.modelTransition') IS NULL`, bossReply.Result.SessionID).Scan(&idleGeneration); err != nil || idleGeneration != generation+3 {
			t.Fatal("idle effort change moved the assignment", idleGeneration, err)
		}
		var turns int
		if err = db.QueryRowContext(ctx, `SELECT json_array_length(data,'$.turns') FROM session_details WHERE session_id=?`, bossReply.Result.SessionID).Scan(&turns); err != nil {
			t.Fatal(err)
		}
		// Interrupt publication after the idle runtime has been bound. Recovery
		// must verify that route without looking for a provider turn receipt.
		if _, err = db.ExecContext(ctx, `CREATE TRIGGER reject_idle BEFORE INSERT ON boss_records WHEN NEW.collection='employees' AND NEW.lifecycle='working' AND json_extract(NEW.data,'$.ticket.model')='gpt-5.4' BEGIN SELECT RAISE(ABORT,'idle launch interrupted'); END`); err != nil {
			t.Fatal(err)
		}
		employeeControl("950", map[string]any{"type": "setModel", "provider": "codex", "model": "gpt-5.4", "reasoningEffort": "medium"})
		for deadline := time.Now().Add(12 * time.Second); ; time.Sleep(25 * time.Millisecond) {
			if _, err := os.Stat(filepath.Join(root, "idle-launch-interrupted")); err == nil {
				break
			}
			if time.Now().After(deadline) {
				t.Fatal("idle launch did not reach the injected write failure")
			}
		}
		if _, err = db.ExecContext(ctx, "DROP TRIGGER reject_idle"); err != nil {
			t.Fatal(err)
		}
		for deadline := time.Now().Add(12 * time.Second); ; time.Sleep(20 * time.Millisecond) {
			var current int
			err = db.QueryRowContext(ctx, `SELECT json_array_length(d.data,'$.turns') FROM sessions s JOIN session_details d ON d.session_id=s.id JOIN boss_records r ON s.id=json_extract(r.data,'$.sessionId') WHERE s.id=? AND r.collection='employees' AND r.lifecycle='working' AND s.status='idle' AND s.model='gpt-5.4' AND json_extract(r.data,'$.ticket.model')=s.model AND json_extract(r.data,'$.ticket.generation')=?`, bossReply.Result.SessionID, idleGeneration+1).Scan(&current)
			if err == nil {
				if current != turns {
					t.Fatal("idle model change started a turn", current, turns)
				}
				break
			}
			if time.Now().After(deadline) {
				t.Fatal("idle model change not admitted", err)
			}
		}
		// Retuning just effort drops the idle runtime. The next prompt
		// must cold-start without replaying the earlier brief.
		employeeControl("951", map[string]any{"type": "setModel", "provider": "codex", "model": "gpt-5.4", "reasoningEffort": "high"})
		employeeControl("893", map[string]any{"type": "prompt", "prompt": "cancel"})
		if next := waitGeneration(idleGeneration + 1); next != idleGeneration+2 {
			t.Fatal("unexpected cold prompt generation", next)
		}
		employeeControl("894", map[string]any{"type": "stop"})
		resume := map[string]any{"type": "boss", "operation": map[string]any{"type": "resume", "sessionId": bossReply.Result.SessionID}}
		send("20000000-0000-4000-8000-000000000952", resume)
		if next := waitGeneration(idleGeneration + 2); next != idleGeneration+3 {
			t.Fatal("unexpected resume generation", next)
		}
		sendChecking("employee "+bossReply.Result.SessionID+" is still live — prompt it instead of resuming", "20000000-0000-4000-8000-000000000953", resume)
		if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND role='user' AND content='You were interrupted — a supervisor stopped it. Verify the state of your partial work before continuing where it left off.'`, bossReply.Result.SessionID).Scan(&restarts); err != nil || restarts != 1 {
			t.Fatal("explicit resume prompt", restarts, err)
		}
		employeeControl("954", map[string]any{"type": "stop"})
		send("20000000-0000-4000-8000-000000000041", map[string]any{
			"type": "promptWithConfiguration", "prompt": "Always preserve fixture notes until review",
			"configuration": map[string]any{"provider": "codex", "options": map[string]any{"mode": "ask", "model": "fixture-updated"}},
			"turnId":        "20000000-0000-4000-8000-000000000042", "messageId": "20000000-0000-4000-8000-000000000043",
		}, firstChat)
		waitOutput(firstChat, "abandoned")
		var humanPrompt string
		err = db.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=? AND role='user' AND COALESCE(hidden,0)=0`, firstChat).Scan(&humanPrompt)
		if err != nil || humanPrompt != "Always preserve fixture notes until review" {
			t.Fatalf("Boss transcript did not preserve the original human prompt: content=%q, err=%v", humanPrompt, err)
		}
		bossReceived, err := os.ReadFile(filepath.Join(bossWorkspace, "received.jsonl"))
		if err != nil {
			t.Fatal(err)
		}
		var configuredTurns, reportTurns int
		for _, line := range strings.Split(strings.TrimSpace(string(bossReceived)), "\n") {
			var call struct {
				Method string
				Params struct {
					Model string
					Input []struct{ Text string }
				}
			}
			if err := json.Unmarshal([]byte(line), &call); err != nil {
				t.Fatal(err)
			}
			if call.Method == "turn/start" && len(call.Params.Input) == 1 && strings.Contains(call.Params.Input[0].Text, "fixture-blocker") {
				reportTurns++
				text := call.Params.Input[0].Text
				if !strings.HasPrefix(text, "<goddard-boss-context>") || !strings.Contains(text, boss.DelegationContext) || !strings.Contains(text, "<boss-persona>") || !strings.Contains(text, "</boss-persona>\n\nThe message below is from") {
					t.Fatal("missing coordinator context on queued report")
				}
			}
			if call.Method == "turn/start" && call.Params.Model == "fixture-updated" {
				configuredTurns++
				if len(call.Params.Input) != 1 || !strings.Contains(call.Params.Input[0].Text, "<boss-persona>\n") ||
					!strings.HasSuffix(call.Params.Input[0].Text, "</boss-persona>\n\nAlways preserve fixture notes until review") {
					t.Fatal("provider input is missing the Boss persona or the human prompt")
				}
				input := call.Params.Input[0].Text
				open := 1
				if helper != "" {
					open++
				} // The delegated Actor created its own outcome.
				if !strings.HasPrefix(input, "<goddard-boss-context>\nWork overview") ||
					!strings.Contains(input, fmt.Sprintf("tasks: %d open (0 handoffs awaiting a decision)", open)) {
					t.Fatal("provider input is missing the current Boss work overview")
				}
			}
		}
		if helper != "" && reportTurns != 2 {
			t.Fatalf("provider received %d reports, want 2", reportTurns)
		}
		if configuredTurns != 1 {
			t.Fatalf("provider received %d turns with the updated Boss chat model, want 1", configuredTurns)
		}

		if helper != "" {
			var candidateID string
			deadline := time.Now().Add(5 * time.Second)
			for candidateID == "" {
				raw, _, err := boss.ReadSnapshot(ctx, db)
				var state struct {
					InstructionPins []struct{ ID, State, Instruction string }
				}
				if err != nil || json.Unmarshal(raw, &state) != nil {
					t.Fatal("cannot load instruction candidates", err)
				}
				for _, item := range state.InstructionPins {
					if item.State == "candidate" && item.Instruction == humanPrompt {
						candidateID = item.ID
					}
				}
				if time.Now().After(deadline) {
					t.Fatal("human instruction was not proposed for review")
				}
				if candidateID == "" {
					time.Sleep(10 * time.Millisecond)
				}
			}
			pin := exec.CommandContext(ctx, helper, "boss", "instructions", "pin", "--text", "Preserve fixture notes", "--retire-when", "After review", "--source-session", firstChat, "--source-message", "20000000-0000-4000-8000-000000000043", "--output", "json")
			pin.Dir = bossWorkspace
			pin.Env = []string{"HOME=" + home, "PATH=" + os.Getenv("PATH"), "GODDARD_TASK_ID=" + firstChat, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "boss", "agent-ingress", firstChat, "ingress.json")}
			if out, err := pin.CombinedOutput(); err != nil || !strings.Contains(string(out), candidateID) || !strings.Contains(string(out), "Preserve fixture notes") || !strings.Contains(string(out), "Always preserve fixture notes until review") {
				t.Fatalf("scoped instruction pin: %v %s", err, out)
			}
		}
		send("20000000-0000-4000-8000-000000000044", map[string]any{
			"type": "prompt", "prompt": "cancel", "runtimeMode": "ask",
			"turnId": "20000000-0000-4000-8000-000000000045", "messageId": "20000000-0000-4000-8000-000000000046",
		}, firstChat)
		waitOutput(firstChat, "waiting")
		if helper := os.Getenv("GODDARD_TEST_BOSS_AGENT_HELPER"); helper != "" {
			received, err := os.ReadFile(filepath.Join(bossWorkspace, "received.jsonl"))
			if err != nil || !strings.Contains(string(received), "Preserve fixture notes") || !strings.Contains(string(received), "Retire when: After review") {
				t.Fatal("provider did not receive the scoped pin", err)
			}
			command := exec.CommandContext(ctx, helper, "boss", "assist", "--title", "Candidate Boss Assistant",
				"--text", "assistant-answer", "--project", projectDir, "--model", "fixture", "--output", "json")
			command.Dir = bossWorkspace
			command.Env = []string{
				"HOME=" + home, "PATH=" + os.Getenv("PATH"), "GODDARD_TASK_ID=" + firstChat,
				"GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "boss", "agent-ingress", firstChat, "ingress.json"),
			}
			list := exec.CommandContext(ctx, helper, "boss", "projects", "list", "--output", "json")
			list.Dir, list.Env = command.Dir, command.Env
			catalog, err := list.CombinedOutput()
			if err != nil || !strings.Contains(string(catalog), projectDir) {
				t.Fatalf("scoped Boss CLI did not discover the registered project: %v: %s", err, catalog)
			}
			automationList := exec.CommandContext(ctx, helper, "boss", "automation", "list", "--output", "json")
			automationList.Dir, automationList.Env = command.Dir, command.Env
			automationOutput, err := automationList.CombinedOutput()
			if err != nil || !strings.Contains(string(automationOutput), "Fixture review") {
				t.Fatalf("scoped Boss CLI did not read the stored automation: %v: %s", err, automationOutput)
			}
			pause := exec.CommandContext(ctx, helper, "boss", "automation", "pause", "20000000-0000-4000-8000-000000000099", "--output", "json")
			pause.Dir, pause.Env = command.Dir, command.Env
			pauseOutput, err := pause.CombinedOutput()
			if err != nil {
				t.Fatalf("scoped Boss CLI could not pause the automation: %v: %s", err, pauseOutput)
			}
			savedAutomation, err := os.ReadFile(filepath.Join(root, "automations.json"))
			if err != nil || !strings.Contains(string(savedAutomation), `"enabled": false`) {
				t.Fatalf("scoped Boss CLI did not persist its pause: %v", err)
			}
			digest := exec.CommandContext(ctx, helper, "boss", "context", "--output", "json")
			digest.Dir, digest.Env = command.Dir, command.Env
			contextOutput, err := digest.CombinedOutput()
			if err != nil || !strings.Contains(string(contextOutput), projectDir) || (!strings.Contains(string(contextOutput), "· employee "+title) || !strings.Contains(string(contextOutput), "Verify candidate dispatch") || !strings.Contains(string(contextOutput), "1 configured")) {
				t.Fatalf("scoped Boss context did not include the project and task: %v: %s", err, contextOutput)
			}
			resolve := exec.CommandContext(ctx, helper, "boss", "projects", "resolve", "--path", projectDir, "--output", "json")
			resolve.Dir, resolve.Env = command.Dir, command.Env
			resolved, err := resolve.CombinedOutput()
			if err != nil || !strings.Contains(string(resolved), projectDir) {
				t.Fatalf("scoped Boss CLI did not resolve the registered project: %v: %s", err, resolved)
			}
			out, err := command.CombinedOutput()
			if err != nil {
				t.Fatalf("scoped Boss CLI summon failed: %v: %s", err, out)
			}
			var reply struct{ ID string }
			if err := json.Unmarshal(out, &reply); err != nil || reply.ID == "" {
				t.Fatalf("scoped Boss CLI returned no Assistant ID: %s, %v", out, err)
			}
			bossReply.Result.SessionID = reply.ID
		} else {
			assistantReply := send("20000000-0000-4000-8000-000000000047", map[string]any{
				"type": "boss", "operation": map[string]any{
					"type": "summon", "jobTitle": "Candidate Boss Assistant", "project": projectDir,
					"provider": "codex", "model": "fixture", "workGoal": "assistant", "prompt": "assistant-answer", "permissions": map[string]any{"computerUse": true, "summonEmployees": true, "integrationIds": []string{"unavailable"}},
				},
			})
			bossReply.Result.SessionID = ""
			if err := json.Unmarshal(assistantReply, &bossReply); err != nil || bossReply.Result.SessionID == "" {
				t.Fatalf("Boss Assistant summon produced no task: %s, %v", assistantReply, err)
			}
		}
		waitOutput(bossReply.Result.SessionID, "assistant done")
		ticker := time.NewTicker(20 * time.Millisecond)
		defer ticker.Stop()
		for {
			var count int
			err := db.QueryRowContext(ctx, `SELECT COUNT(*) FROM messages WHERE session_id=? AND id=? AND turn_id IS NULL
				AND json_extract(notice,'$.type')='bossAnswer' AND json_extract(notice,'$.prompt')=?`,
				firstChat, bossReply.Result.SessionID, "20000000-0000-4000-8000-000000000046").Scan(&count)
			if err != nil {
				t.Fatal(err)
			}
			if count == 1 {
				break
			}
			select {
			case <-ctx.Done():
				t.Fatal("Assistant reply did not land in Boss chat")
			case <-ticker.C:
			}
		}
		snapshot, _, err = boss.ReadSnapshot(ctx, db)
		if err != nil || !strings.Contains(string(snapshot), `"assistantPrompt":"20000000-0000-4000-8000-000000000046"`) {
			t.Fatalf("Boss Assistant origin was not recorded: %v", err)
		}
		var assistantRoster struct {
			Employees, RetiredEmployees []struct {
				SessionID, AssignmentKind string
				Permissions               struct {
					ComputerUse, SummonEmployees bool
					BucketIDs, IntegrationIDs    []string
				}
			}
		}
		if err = json.Unmarshal(snapshot, &assistantRoster); err != nil {
			t.Fatal(err)
		}
		foundAssistant := false
		for _, entry := range append(assistantRoster.Employees, assistantRoster.RetiredEmployees...) {
			if entry.SessionID != bossReply.Result.SessionID {
				continue
			}
			foundAssistant = true
			p := entry.Permissions
			if entry.AssignmentKind != "research" || p.ComputerUse || p.SummonEmployees || len(p.BucketIDs)+len(p.IntegrationIDs) != 0 {
				t.Fatal("Assistant inherited extra grants")
			}
		}
		if !foundAssistant {
			t.Fatal("Assistant missing from roster")
		}
		waitRetired := func(task, cause string) {
			for {
				snapshot, _, err := boss.ReadSnapshot(ctx, db)
				if err != nil {
					t.Fatal(err)
				}
				var roster struct {
					Employees []struct {
						SessionID, State string
						Cancelled        bool
						Expiry           struct{ Cause string }
						Ticket           struct{ Reservation string }
					}
				}
				if err := json.Unmarshal(snapshot, &roster); err != nil {
					t.Fatal(err)
				}
				settled := false
				for _, employee := range roster.Employees {
					if employee.SessionID == task && employee.State == "expired" {
						if employee.Cancelled || employee.Expiry.Cause != cause || employee.Ticket.Reservation != "" {
							t.Fatal("Assistant retirement did not release its admission as a clean finish")
						}
						settled = true
					}
				}
				if settled {
					break
				}
				select {
				case <-ctx.Done():
					t.Fatal("Assistant did not retire after answer delivery")
				case <-ticker.C:
				}
			}
		}
		waitRetired(bossReply.Result.SessionID, "finished")
		failedReply := send("20000000-0000-4000-8000-000000000049", map[string]any{
			"type": "boss", "operation": map[string]any{
				"type": "summon", "jobTitle": "Failing Boss Assistant", "project": projectDir,
				"provider": "codex", "model": "fixture", "workGoal": "assistant", "prompt": "assistant-failure",
			},
		})
		bossReply.Result.SessionID = ""
		if err := json.Unmarshal(failedReply, &bossReply); err != nil || bossReply.Result.SessionID == "" {
			t.Fatalf("Failing Assistant summon produced no task: %s, %v", failedReply, err)
		}
		waitRetired(bossReply.Result.SessionID, "failed")
		planCommand := func(task string, args ...string) ([]byte, error) {
			command := exec.CommandContext(ctx, helper, append(args, "--output", "json")...)
			command.Dir = bossWorkspace
			command.Env = []string{"HOME=" + home, "PATH=" + os.Getenv("PATH"), "GODDARD_TASK_ID=" + task, "GODDARD_RUNTIME_INGRESS=" + filepath.Join(root, "boss", "agent-ingress", task, "ingress.json")}
			return command.CombinedOutput()
		}
		var created json.RawMessage
		if helper != "" {
			if err := os.WriteFile(filepath.Join(bossWorkspace, "design.go"), []byte("package design\nfunc mapDesignGoal() {}\n"), 0600); err != nil {
				t.Fatal(err)
			}
			out, err := planCommand(firstChat, "boss", "plan", "create", "--plan-file", "design.md", "--title", " Design ", "--text", "Plan a fixture", "--model", "fixture")
			if err != nil {
				t.Fatalf("scoped plan create: %v %s", err, out)
			}
			created, err = json.Marshal(map[string]json.RawMessage{"result": out})
			if err != nil {
				t.Fatal(err)
			}
		} else {
			created = send("20000000-0000-4000-8000-000000000871", map[string]any{"type": "boss", "operation": map[string]any{"type": "createPlan", "planFile": "design.md", "title": " Design ", "prompt": "Plan a fixture", "model": "fixture"}})
		}
		var planning struct {
			Result struct {
				Session struct {
					ID, Title string
					Planning  struct{ PlanFile string }
					Mode      string `json:"runtime_mode"`
				}
			}
		}
		if err := json.Unmarshal(created, &planning); err != nil || planning.Result.Session.Planning.PlanFile != "plans/design.md" || planning.Result.Session.Title != "Design" || planning.Result.Session.Mode != "ask" {
			t.Fatalf("planning session: %s %v", created, err)
		}
		planner := planning.Result.Session.ID
		waitOutput(planner, "before")
		var body, sender string
		if err := db.QueryRowContext(ctx, `SELECT MIN(content),MIN(sent_by_task) FROM messages WHERE session_id=? AND role='user' AND COALESCE(hidden,0)=0 HAVING COUNT(*)=1`, planner).Scan(&body, &sender); err != nil || sender != firstChat || !strings.HasPrefix(body, "Plan a fixture\n\n") || strings.Contains(body, "<boss-persona>") || !strings.Contains(body, "plans/design.md") {
			t.Fatalf("planning seed: %v %s %s", err, sender, body)
		}
		if received, err := os.ReadFile(filepath.Join(bossWorkspace, "received.jsonl")); err != nil || !strings.Contains(string(received), "your role is product designer. Draft and revise the design doc at plans/design.md") {
			t.Fatalf("planner context missing: %v", err)
		}
		writeDesign := map[string]any{"type": "boss", "operation": map[string]any{"type": "writeFile", "path": "plans/design.md", "content": "Reviewed design"}}
		if helper != "" {
			if out, err := planCommand(firstChat, "map", "--text", "mapDesignGoal", "--path", "design.go"); err == nil || !strings.Contains(string(out), "delegates codebase research") {
				t.Fatalf("coordinator map: %v %s", err, out)
			}
			if out, err := planCommand(planner, "map", "--text", "mapDesignGoal", "--path", "design.go"); err != nil || !strings.Contains(string(out), "design.go") {
				t.Fatalf("planner map: %v %s", err, out)
			}
			if out, err := planCommand(planner, "boss", "file", "write", "plans/design.md", "--text", "Reviewed design"); err != nil {
				t.Fatalf("scoped planning write: %v %s", err, out)
			}
		} else {
			send("20000000-0000-4000-8000-000000000873", writeDesign)
		}
		send("20000000-0000-4000-8000-000000000872", map[string]any{"type": "closeSession"}, planner)

		previousRuntime := runtime
		runtime = "20000000-0000-4000-8000-000000000975"
		adviser := advice.Result.Session.ID
		send("20000000-0000-4000-8000-000000000976", startBossChat, adviser)
		send("20000000-0000-4000-8000-000000000977", map[string]any{"type": "prompt", "prompt": "fixture counsel question", "runtimeMode": "ask", "turnId": "20000000-0000-4000-8000-000000000978", "messageId": "20000000-0000-4000-8000-000000000979"}, adviser)
		waitOutput(adviser, "fixture counsel reply")
		var question string
		if err := db.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=? AND role='user'`, adviser).Scan(&question); err != nil || question != "fixture counsel question" {
			t.Fatalf("Counsel transcript: %q %v", question, err)
		}
		if helper != "" {
			if out, err := planCommand(adviser, "read", task); err != nil || !strings.Contains(string(out), "first prompt") {
				t.Fatalf("Counsel read: %v %.180s", err, out)
			}
			if out, err := planCommand(adviser, "boss", "context"); err != nil || len(out) == 0 {
				t.Fatalf("Counsel context: %v %.180s", err, out)
			}
			proposal := `{"title":"Verify history","reason":"Task has evidence","instruction":"Inspect the first prompt","sources":["` + task + `"]}`
			for range 2 {
				if out, err := planCommand(adviser, "boss", "counsel", "propose", "--json", proposal); err != nil {
					t.Fatalf("Counsel proposal: %v %.240s", err, out)
				}
			}
			cards := counsel("20000000-0000-4000-8000-000000000981", map[string]any{"type": "view"})
			var proposals struct {
				Result struct {
					State struct {
						Recommendations []struct {
							ID, Anchor, Instruction, Status string
							Revision                        uint64
						}
					}
				}
			}
			if err = json.Unmarshal(cards, &proposals); err != nil || len(proposals.Result.State.Recommendations) != 1 {
				t.Fatalf("Counsel proposal retry: %v %s", err, cards)
			}
			card := proposals.Result.State.Recommendations[0]
			if card.Anchor == "" || card.Instruction != "Inspect the first prompt" || card.Status != "proposed" || card.Revision != 1 {
				t.Fatalf("invalid recommendation: %+v", card)
			}
			later := counsel("20000000-0000-4000-8000-000000000982", map[string]any{"type": "decide", "decision": "later", "id": card.ID, "expectedRevision": 1})
			if !strings.Contains(string(later), `"status":"later"`) {
				t.Fatal("did not save Counsel recommendation for later")
			}
			approved := counsel("20000000-0000-4000-8000-000000000983", map[string]any{"type": "decide", "decision": "approve", "id": card.ID, "expectedRevision": 2})
			if !strings.Contains(string(approved), `"approvedRevision":2`) || !strings.Contains(string(approved), `"status":"approved"`) {
				t.Fatal("approval did not bind displayed revision")
			}
			waitOutput(adviser, "fixture approval received")
			var resumes, delivered int
			if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND role='user' AND hidden=1 AND content LIKE 'The human approved recommendation %'`, adviser).Scan(&resumes); err != nil || resumes != 1 {
				t.Fatalf("Counsel resumes=%d %v", resumes, err)
			}
			if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND id=?`, firstChat, card.ID).Scan(&delivered); err != nil || delivered != 0 {
				t.Fatalf("early delivery=%d %v", delivered, err)
			}
			if _, err := planCommand(adviser, "boss", "counsel", "send", card.ID, "--revision", "3"); err == nil {
				t.Fatal("Counsel substituted bookkeeping revision for human approval")
			}
			if out, err := planCommand(adviser, "boss", "counsel", "send", card.ID, "--revision", "2"); err != nil {
				t.Fatalf("send: %v %.300s", err, out)
			}
			waitOutput(firstChat, "fixture Boss received advice")
			waitOutput(adviser, "Sent to [Boss](goddard://task/"+firstChat+"): Verify history\n\nInspect the first prompt")
			if out, err := planCommand(adviser, "boss", "counsel", "send", card.ID, "--revision", "2"); err != nil {
				t.Fatalf("replay: %v %.240s", err, out)
			}
			if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND sent_by_task=? AND content LIKE 'Human-approved Counsel recommendation:%'`, firstChat, adviser).Scan(&delivered); err != nil || delivered != 1 {
				t.Fatalf("deliveries=%d %v", delivered, err)
			}
			if out, err := planCommand(adviser, "boss", "counsel", "complete", card.ID, "--revision", "5", "--evidence", "Fixture acknowledged"); err != nil {
				t.Fatalf("complete: %v %.240s", err, out)
			}
			disabled["boss_experiment_enabled"] = json.RawMessage("true")
			disabled["counsel_experiment_enabled"] = json.RawMessage("false")
			counselOff, err := json.Marshal(disabled)
			if err != nil {
				t.Fatal(err)
			}
			if err = os.WriteFile(settingsPath, counselOff, 0600); err != nil {
				t.Fatal(err)
			}
			if _, err := planCommand(adviser, "read", task); err == nil {
				t.Fatal("disabled Counsel retained transcript access")
			}
			if err = os.WriteFile(settingsPath, savedSettings, 0600); err != nil {
				t.Fatal(err)
			}
			if _, err := planCommand(adviser, "boss", "file", "write", "plans/design.md", "--text", "unauthorized"); err == nil {
				t.Fatal("Counsel obtained Boss write access")
			}
		}
		send("20000000-0000-4000-8000-000000000980", map[string]any{"type": "closeSession"}, adviser)
		runtime = previousRuntime
		previewDesign := map[string]any{"type": "boss", "operation": map[string]any{"type": "previewPlan", "plan": "design.md"}}
		var preview struct {
			Result struct{ Reviewed json.RawMessage }
		}
		if err = json.Unmarshal(send("20000000-0000-4000-8000-000000000874", previewDesign), &preview); err != nil {
			t.Fatal(err)
		}
		approve := map[string]any{"type": "boss", "operation": map[string]any{"type": "finalizePlan", "planFile": "design.md", "reviewed": preview.Result.Reviewed, "items": []string{"Build the design"}}}
		for i, op := range []map[string]any{
			{"type": "finalizePlan", "planFile": "design.md"},
			{"type": "finalizePlan", "planFile": "design.md", "reviewed": preview.Result.Reviewed},
		} {
			if i == 1 {
				if err = os.WriteFile(filepath.Join(root, "boss", "files", "plans", "design.md"), []byte("Changed after review"), 0600); err != nil {
					t.Fatal(err)
				}
			}
			rejected := send([]string{"20000000-0000-4000-8000-000000000878", "20000000-0000-4000-8000-000000000879"}[i], map[string]any{"type": "boss", "operation": op})
			if !strings.Contains(string(rejected), `"type":"planRejected"`) || !strings.Contains(string(rejected), `"kind":"contentChanged"`) {
				t.Fatalf("stale review: %s", rejected)
			}
		}
		send("20000000-0000-4000-8000-000000000880", writeDesign)
		frozen := send("20000000-0000-4000-8000-000000000875", approve)
		if !strings.Contains(string(frozen), planner) || !strings.Contains(string(frozen), "planFinalized") {
			t.Fatalf("approval: %s", frozen)
		}
		sendChecking("this plan is finalized — its document is frozen", "20000000-0000-4000-8000-000000000876", writeDesign)
		var badge int64
		if err = db.QueryRowContext(ctx, `SELECT json_extract(planning,'$.finalizedAt') FROM sessions WHERE id=?`, planner).Scan(&badge); err != nil || badge == 0 {
			t.Fatalf("approval marker %d: %v", badge, err)
		}
		if err = os.WriteFile(filepath.Join(root, "boss", "files", "plans", "design.md"), []byte("External change"), 0600); err != nil {
			t.Fatal(err)
		}
		if saved := send("20000000-0000-4000-8000-000000000877", previewDesign); !strings.Contains(string(saved), "Reviewed design") || strings.Contains(string(saved), "External change") {
			t.Fatalf("approved snapshot: %s", saved)
		}
		if helper != "" {
			assigned := send("20000000-0000-4000-8000-000000000881", map[string]any{"type": "boss", "operation": map[string]any{
				"type": "summon", "jobTitle": "Implement approved design", "project": projectDir, "provider": "codex", "model": "fixture", "workGoal": "actor", "purpose": "building", "prompt": "Implement fixture now", "permissions": map[string]any{"computerUse": false, "summonEmployees": false}, "plan": "design.md", "newOutcome": map[string]string{"outcome": "Deliver reviewed design"},
			}})
			var implementation struct{ Result struct{ SessionID string } }
			if err = json.Unmarshal(assigned, &implementation); err != nil || implementation.Result.SessionID == "" {
				t.Fatalf("plan assignment: %v %s", err, assigned)
			}
			actor := implementation.Result.SessionID
			waitOutput(actor, "before")
			var attempt string
			for attempt == "" {
				raw, _, err := boss.ReadSnapshot(ctx, db)
				var roster struct {
					Employees []struct {
						SessionID     string
						PlanReadiness struct {
							Attempt, Phase string
							Delivered      bool
						}
					}
				}
				if err != nil || json.Unmarshal(raw, &roster) != nil {
					t.Fatal("missing plan delivery", err)
				}
				for _, employee := range roster.Employees {
					if employee.SessionID == actor && employee.PlanReadiness.Delivered && employee.PlanReadiness.Phase == "delivered" {
						attempt = employee.PlanReadiness.Attempt
					}
				}
				select {
				case <-ctx.Done():
					t.Fatal("unconfirmed plan delivery")
				case <-ticker.C:
				}
			}
			send("20000000-0000-4000-8000-000000000883", map[string]any{"type": "boss", "operation": map[string]any{
				"type": "control", "sessionId": actor, "action": map[string]any{"type": "setPlan", "plan": "design.md"},
			}})
			artifact := filepath.Join(root, "agent", actor, "approved-plans", attempt, "approved-plan.md")
			if data, err := os.ReadFile(artifact); err != nil || string(data) != "Reviewed design" {
				t.Fatal("incorrect plan artifact", err)
			}
			data, err := os.ReadFile(filepath.Join(projectDir, "received.jsonl"))
			if err != nil || !strings.Contains(string(data), "Reviewed design") || !strings.Contains(string(data), "Implement fixture now") || strings.Contains(string(data), "External change") {
				t.Fatal("wrong approved input", err)
			}
			if err = db.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=? AND role='user'`, actor).Scan(&body); err != nil || strings.Contains(body, "Reviewed design") || !strings.Contains(body, "Implement fixture now") {
				t.Fatal("incorrect implementation transcript", err)
			}
			retry := map[string]any{"type": "boss", "operation": map[string]any{"type": "retryPlanReview", "sessionId": actor}}
			sendChecking("required-plan attempt is not blocked", "20000000-0000-4000-8000-000000000955", retry)
			send("20000000-0000-4000-8000-000000000956", map[string]any{"type": "boss", "operation": map[string]any{"type": "control", "sessionId": actor, "action": map[string]any{"type": "setPermissions", "permissions": map[string]any{"summonEmployees": true}}}})
			send("20000000-0000-4000-8000-000000000957", retry)
			for deadline := time.Now().Add(12 * time.Second); ; time.Sleep(20 * time.Millisecond) {
				var replacement string
				err = db.QueryRowContext(ctx, `SELECT json_extract(data,'$.planReadiness.attempt') FROM boss_records WHERE collection='employees' AND lifecycle='working' AND json_extract(data,'$.sessionId')=? AND json_extract(data,'$.planReadiness.phase')='delivered'`, actor).Scan(&replacement)
				if err == nil && replacement != "" && replacement != attempt {
					contents, err := os.ReadFile(filepath.Join(root, "agent", actor, "approved-plans", replacement, "approved-plan.md"))
					if err != nil || string(contents) != "Reviewed design" {
						t.Fatal("plan retry changed approved content", err)
					}
					break
				}
				if time.Now().After(deadline) {
					t.Fatal("plan not redelivered", err)
				}
			}

		}
		paused := send("20000000-0000-4000-8000-000000000050", map[string]any{
			"type": "boss", "operation": map[string]any{
				"type": "automation", "action": map[string]any{"type": "pause", "automationId": "20000000-0000-4000-8000-000000000099"},
			},
		})
		saved, err := os.ReadFile(filepath.Join(root, "automations.json"))
		if err != nil || !strings.Contains(string(paused), `"enabled":false`) || !strings.Contains(string(saved), `"nextRunAt": null`) {
			t.Fatalf("automation pause did not persist the disabled state: %v", err)
		}
		resumed := send("20000000-0000-4000-8000-000000000051", map[string]any{
			"type": "boss", "operation": map[string]any{
				"type": "automation", "action": map[string]any{"type": "resume", "automationId": "20000000-0000-4000-8000-000000000099"},
			},
		})
		var result struct {
			Result struct {
				State struct {
					Automations []struct {
						Enabled   bool
						NextRunAt int64
					}
				}
			}
		}
		if err := json.Unmarshal(resumed, &result); err != nil {
			t.Fatal(err)
		}
		entries := result.Result.State.Automations
		if len(entries) != 1 || !entries[0].Enabled || entries[0].NextRunAt <= time.Now().Unix() ||
			time.Unix(entries[0].NextRunAt, 0).UTC().Minute() != 15 {
			t.Fatal("automation resume did not compute the next hourly occurrence")
		}
		edited := send("20000000-0000-4000-8000-000000000052", map[string]any{
			"type": "upsertAutomation", "input": map[string]any{
				"id": "20000000-0000-4000-8000-000000000099", "name": "Edited review", "prompt": "Review changes", "provider": "codex",
				"projectPath": projectDir, "enabled": true, "timezone": "UTC",
				"schedule": map[string]any{"kind": "cron", "expression": "30 * * * *"},
			},
		})
		var edit struct {
			Automation struct {
				Name                 string
				CreatedAt, NextRunAt int64
			}
		}
		if err := json.Unmarshal(edited, &edit); err != nil || edit.Automation.Name != "Edited review" ||
			edit.Automation.CreatedAt != 1 || time.Unix(edit.Automation.NextRunAt, 0).UTC().Minute() != 30 {
			t.Fatalf("desktop automation edit did not preserve identity and calculate the next cron run: %v", err)
		}
		for !strings.Contains(string(automationEvent), "Edited review") {
			var event struct {
				Type  string
				State json.RawMessage
			}
			if err := ws.ReadJSON(&event); err != nil {
				t.Fatalf("automation edit did not reach the desktop event stream: %v", err)
			}
			if event.Type == "automationsChanged" {
				automationEvent = event.State
			}
		}

		var failedAnswers int
		if err := db.QueryRowContext(ctx, "SELECT COUNT(*) FROM messages WHERE id=?", bossReply.Result.SessionID).Scan(&failedAnswers); err != nil || failedAnswers != 0 {
			t.Fatalf("Assistant failure appeared as a reply: count=%d, err=%v", failedAnswers, err)
		}

		send("20000000-0000-4000-8000-000000000053", map[string]any{
			"type": "upsertAutomation", "input": map[string]any{
				"id": "20000000-0000-4000-8000-000000000099", "name": "Manual review", "prompt": "assistant-answer",
				"provider": "codex", "model": "fixture", "projectPath": projectDir, "enabled": true, "workspace": "existing", "sessionId": task,
				"schedule": map[string]any{"kind": "hourly", "minute": 15}, "timezone": "UTC",
			},
		})
		startsBeforeAutomation, err := os.ReadFile(filepath.Join(projectDir, "provider-starts.txt"))
		if err != nil {
			t.Fatal(err)
		}
		bossRuntime := runtime
		runtime = "20000000-0000-4000-8000-000000000022"
		send("20000000-0000-4000-8000-000000000056", map[string]any{"type": "closeSession"})
		runtime = bossRuntime
		manual := send("20000000-0000-4000-8000-000000000054", map[string]any{
			"type": "runAutomationNow", "automationId": "20000000-0000-4000-8000-000000000099",
		})
		var accepted struct {
			Run struct{ ID, Status, Error string }
		}
		if err := json.Unmarshal(manual, &accepted); err != nil || accepted.Run.Status != "pending" {
			t.Fatalf("manual automation did not dispatch: %+v, %v", accepted.Run, err)
		}
		waitOutput(task, "assistant done")
		starts, err = os.ReadFile(filepath.Join(projectDir, "provider-starts.txt"))
		if err != nil || string(starts) != string(startsBeforeAutomation) {
			t.Fatalf("automation reattachment relaunched the provider: %v", err)
		}
		for {
			raw, err := os.ReadFile(filepath.Join(root, "automations.json"))
			if err != nil {
				t.Fatal(err)
			}
			var document struct{ Runs []struct{ ID, Status string } }
			if err := json.Unmarshal(raw, &document); err != nil {
				t.Fatal(err)
			}
			if len(document.Runs) == 1 && document.Runs[0].ID == accepted.Run.ID && document.Runs[0].Status == "completed" {
				break
			}
			select {
			case <-ctx.Done():
				t.Fatalf("manual automation run was not settled: %+v", document.Runs)
			case <-ticker.C:
			}
		}

		occurrence := time.Now().UTC().Truncate(time.Second).Add(3 * time.Second)
		expression := fmt.Sprintf("%d %d %d %d %d * %d", occurrence.Second(), occurrence.Minute(),
			occurrence.Hour(), occurrence.Day(), occurrence.Month(), occurrence.Year())
		send("20000000-0000-4000-8000-000000000055", map[string]any{
			"type": "upsertAutomation", "input": map[string]any{
				"id": "20000000-0000-4000-8000-000000000099", "name": "Scheduled review", "prompt": "assistant-answer",
				"provider": "codex", "model": "fixture", "projectPath": projectDir, "enabled": true, "workspace": "existing", "sessionId": task,
				"schedule": map[string]any{"kind": "cron", "expression": expression}, "timezone": "UTC", "missedRunGraceMinutes": 1,
			},
		})
		for {
			raw, err := os.ReadFile(filepath.Join(root, "automations.json"))
			if err != nil {
				t.Fatal(err)
			}
			var document struct {
				Runs []struct {
					Trigger, Status, Error, TurnID string
					ScheduledFor                   int64
				}
			}
			if err := json.Unmarshal(raw, &document); err != nil {
				t.Fatal(err)
			}
			done := false
			for _, run := range document.Runs {
				if run.Trigger != "scheduled" {
					continue
				}
				if run.ScheduledFor != occurrence.Unix() || len(document.Runs) != 2 {
					t.Fatal("scheduler recorded an unexpected or duplicate occurrence")
				}
				switch run.Status {
				case "failed", "skippedMissed":
					t.Fatalf("scheduled automation did not execute: %s", run.Error)
				case "completed":
					var count int
					err := db.QueryRowContext(ctx, `SELECT COUNT(*) FROM messages WHERE session_id=? AND turn_id=?
						AND role='assistant' AND content='assistant done'`, task, run.TurnID).Scan(&count)
					if err != nil || count != 1 {
						t.Fatalf("scheduled provider reply count = %d, error = %v", count, err)
					}
					done = true
				}
			}
			if done {
				break
			}
			select {
			case <-ctx.Done():
				t.Fatal("clock-triggered automation did not settle")
			case <-ticker.C:
			}
		}

		freshProject, err := filepath.EvalSymlinks(t.TempDir())
		if err != nil {
			t.Fatal(err)
		}
		freshDefinition := send("20000000-0000-4000-8000-000000000057", map[string]any{
			"type": "boss", "operation": map[string]any{
				"type": "automation", "action": map[string]any{
					"type": "create", "input": map[string]any{
						"name": "Fresh review", "prompt": "assistant-answer",
						"provider": "codex", "model": "fixture", "projectPath": freshProject, "enabled": true, "workspace": "local", "reuseSession": true,
						"schedule": map[string]any{"kind": "daily", "hour": 0, "minute": 0}, "timezone": "UTC",
					},
				},
			},
		})
		var freshDefinitions struct {
			Result struct {
				State struct{ Automations []struct{ ID, Name string } }
			}
		}
		if err := json.Unmarshal(freshDefinition, &freshDefinitions); err != nil {
			t.Fatal(err)
		}
		freshAutomationID := ""
		for _, definition := range freshDefinitions.Result.State.Automations {
			if definition.Name == "Fresh review" {
				freshAutomationID = definition.ID
			}
		}
		if freshAutomationID == "" {
			t.Fatal("Boss automation definition was not saved")
		}

		fresh := send("20000000-0000-4000-8000-000000000058", map[string]any{
			"type": "runAutomationNow", "automationId": freshAutomationID,
		})
		var freshRun struct {
			Run struct{ SessionID, Status, Error string }
		}
		if err := json.Unmarshal(fresh, &freshRun); err != nil || freshRun.Run.Status != "pending" || freshRun.Run.SessionID == "" || freshRun.Run.SessionID == task {
			t.Fatalf("local automation did not create a fresh task: %+v, %v", freshRun.Run, err)
		}
		waitOutput(freshRun.Run.SessionID, "assistant done")
		var savedProject string
		err = db.QueryRowContext(ctx, `SELECT p.path FROM projects p JOIN sessions s ON s.project_id=p.id WHERE s.id=? AND p.temporary=0`, freshRun.Run.SessionID).Scan(&savedProject)
		if err != nil || savedProject != freshProject {
			t.Fatalf("fresh automation did not register its project: %v", err)
		}

		for {
			var idle bool
			if err := db.QueryRowContext(ctx, "SELECT status='idle' FROM sessions WHERE id=?", freshRun.Run.SessionID).Scan(&idle); err != nil {
				t.Fatal(err)
			}
			if idle {
				break
			}
			select {
			case <-ctx.Done():
				t.Fatal("fresh automation task did not become idle")
			case <-ticker.C:
			}
		}
		reused := send("20000000-0000-4000-8000-000000000061", map[string]any{
			"type": "runAutomationNow", "automationId": freshAutomationID,
		})
		var repeat struct {
			Run struct{ SessionID, Status, Error string }
		}
		if err := json.Unmarshal(reused, &repeat); err != nil || repeat.Run.Status != "pending" || repeat.Run.SessionID != freshRun.Run.SessionID {
			t.Fatalf("automation did not reuse its previous task: %+v, %v", repeat.Run, err)
		}

		for _, args := range [][]string{
			{"init", "-b", "main"},
			{"-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "--allow-empty", "-m", "fixture"},
		} {
			git := exec.CommandContext(ctx, "git", args...)
			git.Dir = projectDir
			if out, err := git.CombinedOutput(); err != nil {
				t.Fatalf("prepare automation worktree fixture: %v: %s", err, out)
			}
		}
		backupProject := send("20000000-0000-4000-8000-000000000813", map[string]any{"type": "inspectMergeSubmitBackup", "projectId": project})
		var inspected struct {
			Type    string
			Project struct {
				QABranch string
				Remotes  []json.RawMessage
			}
		}
		if json.Unmarshal(backupProject, &inspected) != nil || inspected.Type != "mergeSubmitBackupProject" || inspected.Project.QABranch != "review/dev" || inspected.Project.Remotes == nil || len(inspected.Project.Remotes) != 0 {
			t.Fatalf("unexpected backup inspection type=%q branch=%q remotes=%d", inspected.Type, inspected.Project.QABranch, len(inspected.Project.Remotes))
		}
		send("20000000-0000-4000-8000-000000000059", map[string]any{
			"type": "upsertAutomation", "input": map[string]any{
				"id": "20000000-0000-4000-8000-000000000099", "name": "Worktree review", "prompt": "assistant-answer",
				"provider": "codex", "model": "fixture", "projectPath": projectDir, "enabled": true, "workspace": "worktree", "baseBranch": "main",
				"schedule": map[string]any{"kind": "daily", "hour": 0, "minute": 0}, "timezone": "UTC",
			},
		})
		worktree := send("20000000-0000-4000-8000-000000000060", map[string]any{
			"type": "runAutomationNow", "automationId": "20000000-0000-4000-8000-000000000099",
		})
		if err := json.Unmarshal(worktree, &freshRun); err != nil || freshRun.Run.Status != "pending" || freshRun.Run.SessionID == "" {
			t.Fatalf("worktree automation did not dispatch: %+v, %v", freshRun.Run, err)
		}
		waitOutput(freshRun.Run.SessionID, "assistant done")
		var worktreePath string
		err = db.QueryRowContext(ctx, `SELECT json_extract(workspace,'$.path') FROM sessions WHERE id=? AND json_extract(workspace,'$.kind')='worktree'`, freshRun.Run.SessionID).Scan(&worktreePath)
		if err != nil || worktreePath == projectDir || !filepath.IsAbs(worktreePath) {
			t.Fatalf("worktree automation did not save a separate checkout: %v", err)
		}
		if _, err := os.Stat(filepath.Join(worktreePath, "provider-starts.txt")); err != nil {
			t.Fatalf("automation provider did not launch in the saved worktree: %v", err)
		}

		armed := send("20000000-0000-4000-8000-000000000062", map[string]any{
			"type": "upsertAutomation", "input": map[string]any{
				"name": "Webhook review", "prompt": "assistant-answer", "provider": "codex", "model": "fixture",
				"projectPath": freshProject, "enabled": true, "workspace": "local", "webhook": true,
				"precheck": map[string]any{"command": "exit 0"},
			},
		})
		var webhook struct {
			Automation struct{ ID, WebhookSecret string }
		}
		if err := json.Unmarshal(armed, &webhook); err != nil || webhook.Automation.ID == "" || webhook.Automation.WebhookSecret == "" {
			t.Fatal("automation webhook was not armed")
		}
		postWebhook := func(key string) (int, string) {
			t.Helper()
			endpoint := url.URL{Scheme: "http", Host: ws.RemoteAddr().String(), Path: "/automations/" + webhook.Automation.ID + "/trigger"}
			endpoint.RawQuery = url.Values{"key": []string{key}}.Encode()
			req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint.String(), nil)
			if err != nil {
				t.Fatal("could not construct webhook request")
			}
			response, err := http.DefaultClient.Do(req)
			if err != nil {
				t.Fatal("webhook request did not reach the candidate")
			}
			defer response.Body.Close()
			var result struct{ RunID, Status string }
			if err := json.NewDecoder(response.Body).Decode(&result); err != nil {
				t.Fatal("webhook returned invalid JSON")
			}
			if response.StatusCode == http.StatusOK && result.Status != "pending" {
				t.Fatalf("webhook acceptance status = %q, want pending", result.Status)
			}
			return response.StatusCode, result.RunID
		}
		if status, run := postWebhook("invalid-fixture-key"); status != http.StatusNotFound || run != "" {
			t.Fatalf("unauthorized webhook returned status %d", status)
		}
		status, run := postWebhook(webhook.Automation.WebhookSecret)
		if status != http.StatusOK || run == "" {
			t.Fatalf("authorized webhook returned status %d", status)
		}
		waitOutput(run, "assistant done")

		send("20000000-0000-4000-8000-000000000063", map[string]any{
			"type": "boss", "operation": map[string]any{
				"type": "automation", "action": map[string]any{
					"type": "update", "input": map[string]any{
						"id": webhook.Automation.ID, "name": "Blocked review", "prompt": "assistant-answer",
						"provider": "codex", "model": "fixture", "projectPath": freshProject, "enabled": true, "workspace": "local", "webhook": true,
						"precheck": map[string]any{"command": "printf 'fixture precheck'; exit 7"},
					},
				},
			},
		})
		status, skipped := postWebhook(webhook.Automation.WebhookSecret)
		if status != http.StatusOK || skipped == "" {
			t.Fatalf("webhook with a precheck returned status %d", status)
		}
		for {
			raw, err := os.ReadFile(filepath.Join(root, "automations.json"))
			if err != nil {
				t.Fatal(err)
			}
			var document struct {
				Runs []struct {
					ID, Status string
					Precheck   *struct {
						Passed   bool
						ExitCode int
						Detail   string
					}
				}
			}
			if err := json.Unmarshal(raw, &document); err != nil {
				t.Fatal(err)
			}
			done := false
			for _, result := range document.Runs {
				if result.ID == skipped && result.Status == "skippedPrecheck" {
					if result.Precheck == nil || result.Precheck.Passed || result.Precheck.ExitCode != 7 || result.Precheck.Detail != "fixture precheck" {
						t.Fatal("automation did not save its failing precheck result")
					}
					done = true
				}
			}
			if done {
				var count int
				if err := db.QueryRowContext(ctx, "SELECT COUNT(*) FROM sessions WHERE id=?", skipped).Scan(&count); err != nil || count != 0 {
					t.Fatalf("automation created a task after a failed precheck: %v", err)
				}
				break
			}
			select {
			case <-ctx.Done():
				t.Fatal("automation did not settle its failed precheck")
			case <-ticker.C:
			}
		}

		send("20000000-0000-4000-8000-000000000064", map[string]any{
			"type": "removeAutomation", "automationId": webhook.Automation.ID,
		})
		stored, err := os.ReadFile(filepath.Join(root, "automations.json"))
		if err != nil || strings.Contains(string(stored), webhook.Automation.ID) || strings.Contains(string(stored), skipped) {
			t.Fatalf("deleted automation or its run history remains: %v", err)
		}
		var savedReply int
		if err := db.QueryRowContext(ctx, "SELECT COUNT(*) FROM messages WHERE session_id=? AND role='assistant'", run).Scan(&savedReply); err != nil || savedReply == 0 {
			t.Fatalf("automation deletion did not preserve the task transcript: %v", err)
		}

	}
	shutdown()
}

// Wait for the actual failed confirmation before removing the trigger.
// A visible runtime route alone can precede the first confirmation attempt.
type candidateStderr struct{ io.Writer }

func (w candidateStderr) Write(p []byte) (int, error) {
	if bytes.Contains(p, []byte("idle launch interrupted")) {
		if err := os.WriteFile(filepath.Join(os.Getenv("GODDARD_DEV_DATA_DIR"), "idle-launch-interrupted"), nil, 0600); err != nil {
			return 0, err
		}
	}
	return w.Writer.Write(p)
}

// TestCandidateChild is the process entry point for the crash test.
func TestCandidateChild(t *testing.T) {
	if os.Getenv("GODDARD_CANDIDATE_TEST_CHILD") != "1" {
		return
	}
	var args []string
	if helper := os.Getenv("GODDARD_AGENT_CLI_BINARY"); helper != "" {
		args = append(args, "--agent-helper", helper)
	}
	if helper := os.Getenv("GODDARD_TEST_BOSS_AGENT_HELPER"); helper != "" {
		args = append(args, "--boss-agent-helper", helper)
	}
	if err := run(context.Background(), args, os.Stdout, candidateStderr{os.Stderr}); err != nil {
		t.Fatal(err)
	}
}

func TestCandidateHonorsProviderIntegrationSettings(t *testing.T) {
	home, data := t.TempDir(), t.TempDir()
	settings := filepath.Join(home, ".goddard")
	if err := os.Mkdir(settings, 0700); err != nil {
		t.Fatal(err)
	}
	legacy := filepath.Join(data, "settings.json")
	if err := os.WriteFile(legacy, []byte(`{"integrations_enabled":true,"mcp_servers":[{"providers":["codex"]}]}`), 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := providerLaunchMCP(home, data, "codex", false, "", ""); err == nil {
		t.Fatal("launch ignored integrations in the legacy settings")
	}
	if _, err := providerLaunchMCP(home, data, "devin", false, "", ""); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(settings, "settings.json"), []byte(`{"integrations_enabled":false}`), 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := providerLaunchMCP(home, data, "codex", false, "", ""); err != nil {
		t.Fatal(err)
	}
}

func checkCandidateIntegrationCatalog(t *testing.T, ws *websocket.Conn, home string) {
	t.Helper()
	path := filepath.Join(home, ".goddard", "settings.json")
	doc := `{"agent_tools_enabled":true,"integrations_proxy_token":"fixture-secret","integrations":[{"id":"github","variantId":"default","providers":["openCode2"]}]}`
	if err := os.WriteFile(path, []byte(doc), 0600); err != nil {
		t.Fatal(err)
	}
	const id = "20000000-0000-4000-8000-000000000802"
	const nilID = "00000000-0000-0000-0000-000000000000"
	if err := ws.WriteJSON(map[string]any{
		"type": "request", "requestId": id, "sessionId": nilID, "runtimeId": nilID,
		"command": map[string]string{"type": "listIntegrations"},
	}); err != nil {
		t.Fatal(err)
	}
	for {
		var reply struct {
			RequestID string
			Outcome   json.RawMessage
		}
		if err := ws.ReadJSON(&reply); err != nil {
			t.Fatal(err)
		}
		if reply.RequestID != id {
			continue
		}
		var outcome struct {
			Status  string
			Payload struct {
				Type      string
				Snapshots []struct {
					ID         string
					Configured *struct {
						VariantID string
						Auth      string
						Providers []string
					}
				}
			}
		}
		if err := json.Unmarshal(reply.Outcome, &outcome); err != nil {
			t.Fatal(err)
		}
		if outcome.Status != "ok" || outcome.Payload.Type != "integrations" || strings.Contains(string(reply.Outcome), "fixture-secret") {
			t.Fatal("integration catalog failed or disclosed private settings")
		}
		for _, item := range outcome.Payload.Snapshots {
			if item.ID == "github" && item.Configured != nil && item.Configured.VariantID == "default" &&
				item.Configured.Auth == "needsAuth" && len(item.Configured.Providers) == 1 && item.Configured.Providers[0] == "openCode" {
				return
			}
		}
		t.Fatal("catalog did not report the saved GitHub configuration")
	}
}

func checkCandidateComputerPermissionsDisabled(t *testing.T, ws *websocket.Conn) {
	t.Helper()
	const id = "20000000-0000-4000-8000-000000000803"
	const nilID = "00000000-0000-0000-0000-000000000000"
	if err := ws.WriteJSON(map[string]any{
		"type": "request", "requestId": id, "sessionId": nilID, "runtimeId": nilID,
		"command": map[string]any{"type": "probeComputerPermissions", "prompt": false},
	}); err != nil {
		t.Fatal(err)
	}
	for {
		var reply struct {
			RequestID string
			Outcome   json.RawMessage
		}
		if err := ws.ReadJSON(&reply); err != nil {
			t.Fatal(err)
		}
		if reply.RequestID != id {
			continue
		}
		if !strings.Contains(string(reply.Outcome), "Goddard Computer Use is not enabled in this daemon's settings") {
			t.Fatalf("unexpected permission response: %s", reply.Outcome)
		}
		return
	}
}

func TestCandidateParentShutdown(t *testing.T) {
	t.Run("direct", func(t *testing.T) { testParentShutdown(t, false) })
	t.Run("idle", func(t *testing.T) { testParentShutdown(t, true) })
}
func testParentShutdown(t *testing.T, idle bool) {
	t.Setenv("GODDARD_DEV_DATA_DIR", t.TempDir())
	t.Setenv("HOME", t.TempDir())
	t.Setenv("GODDARD_DAEMON_TOKEN", "parent-test")
	t.Setenv("WAKU_RUNTIME_HOST_BIN", "")
	t.Setenv("WAKU_STABLE_RUNTIME_ROOT", "")
	t.Setenv("SHELL", "/bin/sh")
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()
	reader, writer := io.Pipe()
	defer reader.Close()
	done := make(chan error, 1)
	go func() {
		err := run(ctx, []string{"--parent-pid", fmt.Sprint(os.Getpid())}, writer, io.Discard)
		_ = writer.CloseWithError(err)
		done <- err
	}()
	var ready transport.DaemonReady
	if err := json.NewDecoder(reader).Decode(&ready); err != nil {
		t.Fatal(err)
	}
	ws, _, err := websocket.DefaultDialer.DialContext(ctx, "ws://"+ready.Address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	deadline, _ := ctx.Deadline()
	_ = ws.SetReadDeadline(deadline)
	send := func(message map[string]any, expected string) map[string]any {
		t.Helper()
		if err := ws.WriteJSON(message); err != nil {
			t.Fatal(err)
		}
		var reply map[string]any
		if err := ws.ReadJSON(&reply); err != nil || reply["type"] != expected {
			t.Fatalf("wanted %s, got %s: %v", expected, reply["type"], err)
		}
		return reply
	}
	send(map[string]any{"type": "hello", "clientId": "20000000-0000-4000-8000-000000000012", "protocolVersion": ready.ProtocolVersion, "token": "parent-test"}, "hello")
	if idle {
		const id = "20000000-0000-4000-8000-000000000013"
		lease := send(map[string]any{"type": "prepareIdleShutdown", "requestId": id}, "idleShutdown")
		if lease["fence"] == nil || lease["committed"] != false {
			t.Fatal(lease)
		}
		reply := send(map[string]any{"type": "request", "requestId": id, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "getSettings"}}, "response")
		if !strings.Contains(fmt.Sprint(reply["outcome"]), "admission fenced") {
			t.Fatal(reply)
		}
		commit := send(map[string]any{"type": "commitIdleShutdown", "requestId": id, "fence": lease["fence"]}, "idleShutdown")
		if commit["committed"] != true || commit["fence"] != lease["fence"] {
			t.Fatal(commit)
		}
	} else {
		send(map[string]any{"type": "shutdown"}, "shuttingDown")
	}
	select {
	case err := <-done:
		if err != nil || ctx.Err() != nil {
			t.Fatalf("shutdown: %v, context: %v", err, ctx.Err())
		}
	case <-ctx.Done():
		t.Fatal("daemon remained up after shutdown")
	}
}

func TestDebugDataRoot(t *testing.T) {
	t.Setenv("GODDARD_DEV_DATA_DIR", t.TempDir())
	t.Setenv("GODDARD_DATA_DIR", "")
	if _, err := daemonDataRoot(true); err == nil {
		t.Fatal("missing watcher directory would open release storage")
	}
	dir := t.TempDir()
	t.Setenv("GODDARD_DATA_DIR", dir)
	if got, err := daemonDataRoot(true); err != nil || got != dir {
		t.Fatalf("debug root = %q, %v", got, err)
	}
	if got, err := daemonDataRoot(false); err != nil || got != "" {
		t.Fatalf("release root override = %q, %v", got, err)
	}
}

func TestHostExecutablesUseProviderOverrides(t *testing.T) {
	home := t.TempDir()
	path := filepath.Join(home, "goose cli")
	if err := os.WriteFile(path, []byte("#!/bin/sh\nexit 1\n"), 0700); err != nil {
		t.Fatal(err)
	}
	env := providers.SearchEnvironment{Home: home}
	got := hostExecutables([]byte(`{"provider_binary_overrides":{"goose":"~/goose cli","devin":"~/absent","codex":"~/goose cli"}}`), env)
	if got.Goose != path || got.Devin != "" {
		t.Fatalf("unexpected host providers: %+v", got)
	}
}
