package main

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/gorilla/websocket"
)

const fixtureSession = "00000000-0000-4000-8000-000000000001"
const fixtureProject = "00000000-0000-4000-8000-000000000002"

func TestFixtureHelperProcess(t *testing.T) {
	if os.Getenv("GODDARD_FIXTURE_TEST_CHILD") != "1" {
		return
	}
	separator := 0
	for i, arg := range os.Args {
		if arg == "--" {
			separator = i + 1
			break
		}
	}
	if separator == 0 {
		os.Exit(2)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if err := run(ctx, os.Args[separator:], os.Stdout, os.Stderr); err != nil {
		_, _ = fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	os.Exit(0)
}

func prepareFixture(t *testing.T) (string, string) {
	t.Helper()
	root := t.TempDir()
	if err := os.WriteFile(filepath.Join(root, fixtureMarker), []byte("fixture"), 0600); err != nil {
		t.Fatal(err)
	}
	migrations, err := filepath.Abs("../../../db/migrations")
	if err != nil {
		t.Fatal(err)
	}
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	scripts, err := storage.LoadMigrations(os.DirFS(migrations), ".")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := storage.ApplyMigrations(context.Background(), conn, scripts); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,?,?)`, fixtureProject, "Fixture", "/fixture", 0, 1); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, fixtureSession, fixtureProject, "Task", "codex", "idle", 1, 2); err != nil {
		t.Fatal(err)
	}
	detail, err := storage.ProjectSession(storage.SessionColumns{ID: fixtureSession, ProjectID: fixtureProject, Title: "Task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2})
	if err != nil {
		t.Fatal(err)
	}
	encoded, err := json.Marshal(detail)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO session_details(session_id,data) VALUES(?,?)`, fixtureSession, string(encoded)); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, "00000000-0000-4000-8000-000000000003", fixtureSession, 0, "user", "hello", 3, 0); err != nil {
		t.Fatal(err)
	}
	if err := conn.Close(); err != nil {
		t.Fatal(err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	return root, migrations
}

func TestFixtureRejectsActiveBossState(t *testing.T) {
	root, _ := prepareFixture(t)
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	ctx := context.Background()
	base := `{"revision":0,"sessionId":null,"counsel":{"identity":null,"sessionId":null,"reviewedActivity":null,"recommendations":[],"recommendationTurns":[]},"employees":[],"retiredEmployees":[],"planning":[]}`
	if _, err = db.Exec(`INSERT INTO boss_coordinator(id,schema_version,revision,data) VALUES(1,1,1,?)`, base); err != nil {
		t.Fatal(err)
	}
	if err = ensureFixtureNoBoss(ctx, db); err != nil {
		t.Fatalf("empty Rust-initialized state rejected: %v", err)
	}
	for _, test := range []struct {
		query string
		args  []any
	}{
		{`UPDATE boss_coordinator SET data=json_set(data,'$.sessionId',?)`, []any{fixtureSession}},
		{`UPDATE boss_coordinator SET data=?,revision=2`, []any{base}},
		{`UPDATE boss_coordinator SET data=json_set(?,'$.counsel.sessionId',?),revision=1`, []any{base, fixtureSession}},
	} {
		if _, err = db.Exec(test.query, test.args...); err != nil {
			t.Fatal(err)
		}
		if err = ensureFixtureNoBoss(ctx, db); err == nil {
			t.Fatal("fixture accepted active or changed Boss state")
		}
	}
}

func startFixture(t *testing.T, root, migrations string, runtime ...string) (*exec.Cmd, io.ReadCloser) {
	t.Helper()
	args := []string{"--fixture-dir", root, "--migration-dir", migrations, "--default-cwd", "/fixture"}
	if len(runtime) != 0 {
		if len(runtime) < 2 || len(runtime) > 4 {
			t.Fatal("runtime requires root and credential, with optional host binary and agent helper")
		}
		args = append(args, "--runtime-root", runtime[0])
		if runtime[1] == "" {
			args = append(args, "--runtime-discover", "--runtime-namespace", "go-process-e2e")
			if len(runtime) >= 3 {
				args = append(args, "--runtime-host-bin", runtime[2])
			}
		}
		if len(runtime) == 4 {
			args = append(args, "--experimental-agent-helper", runtime[3])
		}
	}
	var cmd *exec.Cmd
	if binary := os.Getenv("GODDARD_GO_FIXTURE_BINARY"); binary != "" {
		cmd = exec.Command(binary, args...)
	} else {
		cmd = exec.Command(os.Args[0], append([]string{"-test.run=^TestFixtureHelperProcess$", "--"}, args...)...)
	}
	cmd.Env = append(os.Environ(), "GODDARD_FIXTURE_TEST_CHILD=1", "GODDARD_DAEMON_TOKEN=fixture-secret")
	if len(runtime) != 0 && runtime[1] != "" {
		cmd.Env = append(cmd.Env, "GODDARD_FIXTURE_RUNTIME_CONTROLLER="+runtime[1])
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	return cmd, stdout
}

func TestFixtureProcessServesCatalogAndHydration(t *testing.T) {
	root, migrations := prepareFixture(t)
	_, stdout := startFixture(t, root, migrations)
	readyCh := make(chan string, 1)
	go func() {
		var ready struct {
			Address      string `json:"address"`
			Protocol     uint32 `json:"protocolVersion"`
			Experimental bool   `json:"experimental"`
		}
		if json.NewDecoder(bufio.NewReader(stdout)).Decode(&ready) != nil || ready.Protocol != 21 || !ready.Experimental {
			readyCh <- ""
			return
		}
		readyCh <- ready.Address
	}()
	var address string
	select {
	case address = <-readyCh:
		if address == "" {
			t.Fatal("invalid readiness")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("readiness timed out")
	}
	if !strings.HasPrefix(address, "127.0.0.1:") {
		t.Fatalf("non-loopback address %q", address)
	}
	unauthorized, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	_ = unauthorized.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err := unauthorized.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "wrong", "clientId": fixtureSession}); err != nil {
		t.Fatal(err)
	}
	var rejected map[string]any
	if err := unauthorized.ReadJSON(&rejected); err != nil || rejected["type"] != "rejected" {
		t.Fatalf("authentication %+v %v", rejected, err)
	}
	unauthorized.Close()
	ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	_ = ws.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err := ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err := ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello %+v %v", hello, err)
	}
	workspace := t.TempDir()
	if err := os.WriteFile(filepath.Join(workspace, "note.txt"), []byte("fixture workspace"), 0600); err != nil {
		t.Fatal(err)
	}
	workspaceRequest := "00000000-0000-4000-8000-000000000090"
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": workspaceRequest, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "workspace", "operation": map[string]any{"type": "readTextFile", "root": workspace, "relative_path": "note.txt"}}}); err != nil {
		t.Fatal(err)
	}
	var workspaceReply map[string]any
	if err := ws.ReadJSON(&workspaceReply); err != nil {
		t.Fatal(err)
	}
	outcome := workspaceReply["outcome"].(map[string]any)
	if workspaceReply["requestId"] != workspaceRequest || outcome["status"] != "ok" || outcome["payload"].(map[string]any)["result"].(map[string]any)["content"] != "fixture workspace" {
		t.Fatalf("workspace response: %+v", workspaceReply)
	}
	for i, operation := range []map[string]any{
		{"type": "listProjectFiles", "root": workspace, "cap": 10},
		{"type": "searchDirectories", "roots": []string{workspace}, "max_depth": 2, "cap": 10},
		{"type": "inspectBranchMetadata", "cwd": workspace},
		{"type": "gitCommonDir", "cwd": workspace},
		{"type": "listRepoBranches", "cwd": workspace},
		{"type": "listWorktrees", "cwd": workspace, "skip_status": true},
	} {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", 900+i)
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "workspace", "operation": operation}}); err != nil {
			t.Fatal(err)
		}
		var reply map[string]any
		if err := ws.ReadJSON(&reply); err != nil {
			t.Fatal(err)
		}
		outcome := reply["outcome"].(map[string]any)
		if reply["requestId"] != id || outcome["status"] != "ok" {
			t.Fatalf("workspace search: %+v", reply)
		}
		result := outcome["payload"].(map[string]any)["result"].(map[string]any)
		if i == 0 && (result["type"] != "projectFiles" || len(result["entries"].([]any)) != 1 || result["entries"].([]any)[0].(map[string]any)["path"] != "note.txt") {
			t.Fatalf("project files: %+v", result)
		}
		if i == 1 && result["type"] != "directories" {
			t.Fatalf("directories: %+v", result)
		}
		if i == 2 && (result["type"] != "branchMetadata" || result["snapshot"] != nil) {
			t.Fatalf("branch metadata: %+v", result)
		}
		if i == 3 && (result["type"] != "gitCommonDir" || result["dir"] != nil) {
			t.Fatalf("common dir: %+v", result)
		}
		if i == 4 && (result["type"] != "repoBranches" || result["entries"] != nil) {
			t.Fatalf("branches: %+v", result)
		}
		if i == 5 && (result["type"] != "repoWorktrees" || result["entries"] != nil) {
			t.Fatalf("worktrees: %+v", result)
		}
	}
	repository := filepath.Join(workspace, "repository")
	if err := os.Mkdir(repository, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(repository, "note.txt"), []byte("fixture workspace"), 0600); err != nil {
		t.Fatal(err)
	}
	git := func(args ...string) {
		t.Helper()
		command := exec.Command("git", args...)
		command.Dir = repository
		command.Env = append(os.Environ(), "GIT_CONFIG_GLOBAL=/dev/null", "GIT_CONFIG_NOSYSTEM=1")
		if out, err := command.CombinedOutput(); err != nil {
			t.Fatalf("git %v: %s %v", args, out, err)
		}
	}
	git("init", "--quiet", "-b", "main")
	git("config", "user.email", "fixture@example.invalid")
	git("config", "user.name", "Fixture")
	git("config", "commit.gpgsign", "false")
	git("add", "note.txt")
	git("commit", "--quiet", "-m", "base")
	checkoutID := "00000000-0000-4000-8000-000000000908"
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": checkoutID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "workspace", "operation": map[string]any{"type": "checkoutBranch", "cwd": repository, "branch": "fixture-topic", "create": true}}}); err != nil {
		t.Fatal(err)
	}
	var checkoutReply map[string]any
	if err := ws.ReadJSON(&checkoutReply); err != nil {
		t.Fatal(err)
	}
	checkoutOutcome := checkoutReply["outcome"].(map[string]any)
	if checkoutReply["requestId"] != checkoutID || checkoutOutcome["status"] != "ok" || checkoutOutcome["payload"].(map[string]any)["result"].(map[string]any)["snapshot"].(map[string]any)["current"] != "fixture-topic" {
		t.Fatalf("checkout: %+v", checkoutReply)
	}
	worktreeID := "00000000-0000-4000-8000-000000000909"
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": worktreeID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "workspace", "operation": map[string]any{"type": "createWorktree", "project_path": repository, "name": "fixture-worktree", "base_ref": "fixture-topic"}}}); err != nil {
		t.Fatal(err)
	}
	var worktreeReply map[string]any
	if err := ws.ReadJSON(&worktreeReply); err != nil {
		t.Fatal(err)
	}
	worktreeOutcome := worktreeReply["outcome"].(map[string]any)
	if worktreeReply["requestId"] != worktreeID || worktreeOutcome["status"] != "ok" {
		t.Fatalf("worktree creation: %+v", worktreeReply)
	}
	created := worktreeOutcome["payload"].(map[string]any)["result"].(map[string]any)["worktree"].(map[string]any)
	if data, err := os.ReadFile(filepath.Join(created["path"].(string), "note.txt")); err != nil || string(data) != "fixture workspace" {
		t.Fatalf("created worktree: %q %v", data, err)
	}
	referenceID := "00000000-0000-4000-8000-000000000910"
	reference := map[string]any{"type": "resolveReferenceFile", "context": map[string]any{"projectRoot": repository, "worktree": created["path"]}, "path": filepath.Join(repository, "note.txt")}
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": referenceID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "workspace", "operation": reference}}); err != nil {
		t.Fatal(err)
	}
	var referenceReply map[string]any
	if err := ws.ReadJSON(&referenceReply); err != nil {
		t.Fatal(err)
	}
	referenceOutcome := referenceReply["outcome"].(map[string]any)
	if referenceReply["requestId"] != referenceID || referenceOutcome["status"] != "ok" || referenceOutcome["payload"].(map[string]any)["result"].(map[string]any)["path"] != filepath.Join(created["path"].(string), "note.txt") {
		t.Fatalf("reference resolution: %+v", referenceReply)
	}

	for i, command := range []map[string]any{{"type": "loadTaskState"}, {"type": "hydrateSession", "sessionId": fixtureSession}} {
		requestID := "00000000-0000-4000-8000-00000000000" + string(rune('4'+i))
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}); err != nil {
			t.Fatal(err)
		}
		var response struct {
			Type    string `json:"type"`
			Outcome struct {
				Status  string `json:"status"`
				Payload struct {
					Type     string            `json:"type"`
					Sessions []json.RawMessage `json:"sessions"`
					Session  struct {
						Messages []struct {
							Content string `json:"content"`
						} `json:"messages"`
					} `json:"session"`
				} `json:"payload"`
			} `json:"outcome"`
		}
		for {
			if err := ws.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response.Type == "response" {
				break
			}
		}
		if response.Outcome.Status != "ok" || (i == 0 && (response.Outcome.Payload.Type != "taskState" || len(response.Outcome.Payload.Sessions) != 1)) || (i == 1 && (response.Outcome.Payload.Type != "session" || len(response.Outcome.Payload.Session.Messages) != 1 || response.Outcome.Payload.Session.Messages[0].Content != "hello")) {
			t.Fatalf("response %+v", response)
		}
	}
	for i, command := range []map[string]any{
		{"type": "applyComposerDraftChanges", "changes": []any{map[string]any{"target": map[string]any{"type": "session", "sessionId": fixtureSession}, "draft": map[string]any{"text": "unsent draft"}}}},
		{"type": "loadComposerDrafts"},
	} {
		requestID := "00000000-0000-4000-8000-00000000007" + string(rune('0'+i))
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := ws.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] != "response" || response["requestId"] != requestID {
				continue
			}
			outcome := response["outcome"].(map[string]any)
			if outcome["status"] != "ok" {
				t.Fatalf("draft request: %+v", outcome)
			}
			if i == 1 {
				payload := outcome["payload"].(map[string]any)
				drafts := payload["drafts"].(map[string]any)
				sessions := drafts["sessions"].(map[string]any)
				if sessions[fixtureSession].(map[string]any)["text"] != "unsent draft" {
					t.Fatalf("draft response: %+v", payload)
				}
			}
			break
		}
	}
	var blobReference string
	for i := 0; i < 2; i++ {
		requestID := "00000000-0000-4000-8000-00000000007" + string(rune('2'+i))
		command := map[string]any{"type": "storeBlob", "mimeType": "image/png", "bytes": "Zml4dHVyZQ=="}
		if i == 1 {
			command = map[string]any{"type": "readBlob", "reference": blobReference}
		}
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := ws.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] != "response" || response["requestId"] != requestID {
				continue
			}
			outcome := response["outcome"].(map[string]any)
			if outcome["status"] != "ok" {
				t.Fatalf("blob request: %+v", outcome)
			}
			payload := outcome["payload"].(map[string]any)
			if i == 0 {
				blobReference = payload["reference"].(string)
			} else if payload["bytes"] != "Zml4dHVyZQ==" {
				t.Fatalf("blob response: %+v", payload)
			}
			break
		}
	}

	var attachment map[string]any
	for i := 0; i < 2; i++ {
		requestID := "00000000-0000-4000-8000-00000000007" + string(rune('4'+i))
		command := map[string]any{"type": "importAttachment", "name": "fixture.txt", "upload": map[string]any{"kind": "file", "data_base64": "Zml4dHVyZQ=="}}
		if i == 1 {
			command = map[string]any{"type": "readAttachment", "reference": attachment["reference"], "path": attachment["path"]}
		}
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := ws.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] != "response" || response["requestId"] != requestID {
				continue
			}
			outcome := response["outcome"].(map[string]any)
			if outcome["status"] != "ok" {
				t.Fatalf("attachment request: %+v", outcome)
			}
			payload := outcome["payload"].(map[string]any)
			if i == 0 {
				attachment = payload["attachment"].(map[string]any)
			} else if payload["bytes"] != "Zml4dHVyZQ==" {
				t.Fatalf("attachment response: %+v", payload)
			}
			break
		}
	}

	sweepID := "00000000-0000-4000-8000-000000000076"
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": sweepID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "sweepBlobs"}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err := ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] != "response" || response["requestId"] != sweepID {
			continue
		}
		outcome := response["outcome"].(map[string]any)
		if outcome["status"] != "ok" || outcome["payload"].(map[string]any)["type"] != "ack" {
			t.Fatalf("sweep response: %+v", outcome)
		}
		break
	}

	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000008", "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "readTranscriptWindow", "request": map[string]any{"sessionId": fixtureSession, "target": map[string]any{"kind": "latest"}}}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err := ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] != "response" {
			continue
		}
		outcome := response["outcome"].(map[string]any)
		if outcome["status"] != "ok" {
			t.Fatalf("window request: %+v", outcome)
		}
		window := outcome["payload"].(map[string]any)["window"].(map[string]any)
		if window["converted"] != true || window["messageCount"] != float64(1) || window["entryCount"] != float64(1) {
			t.Fatalf("window response: %+v", window)
		}
		break
	}
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000009", "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "readTranscriptPayload", "request": map[string]any{"sessionId": fixtureSession, "entryId": "00000000-0000-4000-8000-000000000003", "field": "content", "offset": 1, "limit": 3}}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err := ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] != "response" {
			continue
		}
		outcome := response["outcome"].(map[string]any)
		if outcome["status"] != "ok" {
			t.Fatalf("payload request: %+v", outcome)
		}
		payload := outcome["payload"].(map[string]any)["payload"].(map[string]any)
		if payload["content"] != "ell" || payload["totalBytes"] != float64(5) || payload["complete"] != false {
			t.Fatalf("payload response: %+v", payload)
		}
		break
	}

	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000010", "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "findTranscript", "request": map[string]any{"sessionId": fixtureSession, "query": "ELL"}}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err := ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] != "response" {
			continue
		}
		outcome := response["outcome"].(map[string]any)
		if outcome["status"] != "ok" {
			t.Fatalf("find request: %+v", outcome)
		}
		result := outcome["payload"].(map[string]any)["result"].(map[string]any)
		if result["count"] != float64(1) || result["complete"] != true || result["indexComplete"] != true {
			t.Fatalf("find response: %+v", result)
		}
		break
	}
	requestID := "00000000-0000-4000-8000-000000000011"
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "updateTaskMetadata", "updates": []any{map[string]any{"session_id": fixtureSession, "edit": map[string]any{"type": "rename", "title": "  fixture rename  "}}}}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err := ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] != "response" || response["requestId"] != requestID {
			continue
		}
		outcome := response["outcome"].(map[string]any)
		if outcome["status"] != "ok" {
			t.Fatalf("metadata request: %+v", outcome)
		}
		rows := outcome["payload"].(map[string]any)["sessions"].([]any)
		if len(rows) != 1 || rows[0].(map[string]any)["title"] != "fixture rename" {
			t.Fatalf("metadata response: %+v", outcome)
		}
		break
	}
	requestID = "00000000-0000-4000-8000-000000000012"
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "hydrateSession", "sessionId": fixtureSession}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err := ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] != "response" || response["requestId"] != requestID {
			continue
		}
		outcome := response["outcome"].(map[string]any)
		if outcome["status"] != "ok" {
			t.Fatalf("metadata hydration: %+v", outcome)
		}
		session := outcome["payload"].(map[string]any)["session"].(map[string]any)
		if session["title"] != "fixture rename" || len(session["messages"].([]any)) != 1 {
			t.Fatalf("metadata hydration: %+v", session)
		}
		break
	}
	for i, command := range []map[string]any{{"type": "removeSession"}, {"type": "hydrateSession", "sessionId": fixtureSession}} {
		requestID := []string{"00000000-0000-4000-8000-000000000091", "00000000-0000-4000-8000-000000000092"}[i]
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := ws.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] != "response" || response["requestId"] != requestID {
				continue
			}
			outcome := response["outcome"].(map[string]any)
			payload, _ := outcome["payload"].(map[string]any)
			if outcome["status"] != "ok" || (i == 0 && payload["type"] != "ack") || (i == 1 && (payload["type"] != "session" || payload["session"] != nil)) {
				t.Fatalf("removal response: %+v", outcome)
			}
			break
		}
	}
}

func TestFixtureRejectsUnmarkedDirectoryBeforeReadiness(t *testing.T) {
	root := t.TempDir()
	migrations, err := filepath.Abs("../../../db/migrations")
	if err != nil {
		t.Fatal(err)
	}
	cmd, stdout := startFixture(t, root, migrations)
	output, err := io.ReadAll(stdout)
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Wait(); err == nil {
		t.Fatal("unmarked directory accepted")
	}
	if len(output) != 0 {
		t.Fatalf("unexpected readiness %q", output)
	}
}

func TestFixtureRejectsStoredBossStateBeforeReadiness(t *testing.T) {
	root, migrations := prepareFixture(t)
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(`INSERT INTO boss_coordinator(id,schema_version,revision,data) VALUES(1,1,1,'{}')`); err != nil {
		t.Fatal(err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	cmd, stdout := startFixture(t, root, migrations)
	output, err := io.ReadAll(stdout)
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Wait(); err == nil {
		t.Fatal("stored Boss state accepted")
	}
	if len(output) != 0 {
		t.Fatalf("unexpected readiness %q", output)
	}
}
