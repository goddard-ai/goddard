package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestCodexResponseRewindRestoresOnFailureAndCommitsOnSuccess(t *testing.T) {
	ctx := t.Context()
	root := t.TempDir()
	repo := setupWorktreeRepo(t, t.TempDir())
	db := seedHydrationDB(t, root, true, false, false, false)
	t.Cleanup(func() { _ = db.Close() })
	const later = "00000000-0000-4000-8000-000000000981"
	_, err := db.Exec(`UPDATE session_details SET data=json_set(data,
		'$.provider_cursor',json_object('provider','codex','threadId','source-thread'),
		'$.turns[#]',json_object('id',?,'turn_count',2,'status','completed','provider_turn_started',json('true'),'started_at',6,'completed_at',7))
		WHERE session_id=?`, later, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := db.Exec(`INSERT INTO messages(id,session_id,turn_id,position,role,content,display_content,attachments,atoms,created_at,streaming,hidden)
		VALUES(?,?,?,?,?,?,?,?,?,?,?,?)`, "00000000-0000-4000-8000-000000000982", fixtureID, later, 3, "user",
		"rewind target", "rewind target", "[]", "[]", 6, false, false); err != nil {
		t.Fatal(err)
	}
	live := storage.NewLiveSessions(db)
	live.ReplaceProjects([]storage.Project{{ID: fixtureProject, Name: "Fixture", Path: repo}})
	var detail []byte
	if err := db.QueryRow(`SELECT data FROM session_details WHERE session_id=?`, fixtureID).Scan(&detail); err != nil {
		t.Fatal(err)
	}
	var row map[string]json.RawMessage
	if err := json.Unmarshal(detail, &row); err != nil {
		t.Fatal(err)
	}
	row["detail_loaded"] = json.RawMessage("false")
	if err := live.Put(row); err != nil {
		t.Fatal(err)
	}
	prefix := workspaceTurnRefPrefix(fixtureID)
	worktreeTestGit(t, repo, "update-ref", prefix+"1", "main")
	worktreeTestGit(t, repo, "update-ref", prefix+"start-2", "main")
	worktreeTestGit(t, repo, "update-ref", prefix+"2", "feature")
	const tracked = "packages/app/file.txt"
	if err := os.WriteFile(filepath.Join(repo, tracked), []byte("dirty original\n"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(repo, "draft.txt"), []byte("unsaved original\n"), 0600); err != nil {
		t.Fatal(err)
	}

	binary := filepath.Join(root, "codex")
	const fixture = `#!/usr/bin/env python3
import json, pathlib, sys, time
root = pathlib.Path(__file__).parent
reject = pathlib.Path(__file__).with_name("reject").exists()
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    if method == "initialized":
        continue
    reply = {"id": request["id"], "result": {}}
    if method == "thread/turns/list":
        reply["result"] = {"data": [{"id":"newer"}, {"id":"retained"}]}
    elif method == "thread/fork":
        if (root / "hold").exists():
            (root / "held").touch()
            time.sleep(30)
        assert request["params"]["threadId"] == "source-thread"
        assert request["params"]["lastTurnId"] == "retained"
        if reject:
            reply = {"id": request["id"], "error":{"code":1,"message":"fixture rejected fork"}}
        else:
            reply["result"] = {"thread":{"id":"rewound-thread"}}
    print(json.dumps(reply), flush=True)
`
	if err := os.WriteFile(binary, []byte(fixture), 0700); err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &StableRuntimeBackend{
		Hub: hub, Sessions: live, CheckpointWorkspace: &WorkspaceFileBackend{DB: db, Sessions: live},
		ResolveForkBinary: func(context.Context, string) (string, error) { return binary, nil },
	}
	dispatch := &transport.Dispatcher{Hub: hub, Backend: backend, Cache: &transport.ResponseCache{}}
	call := func(requestID string) json.RawMessage {
		t.Helper()
		result, err := dispatch.Dispatch(ctx, transport.Request{
			RequestID: requestID, SessionID: fixtureID, RuntimeID: fixtureID,
			Command: json.RawMessage(`{"type":"rewindSessionToMessage","turn_count":2}`),
		}, transport.Admission{})
		if err != nil {
			t.Fatal(err)
		}
		return result.Outcome
	}
	fail := filepath.Join(root, "reject")
	if err := os.WriteFile(fail, nil, 0600); err != nil {
		t.Fatal(err)
	}
	outcome := call("00000000-0000-4000-8000-000000000983")
	if !strings.Contains(string(outcome), "original worktree was restored") {
		t.Fatalf("rewind failure = %s", outcome)
	}
	for name, want := range map[string]string{tracked: "dirty original\n", "draft.txt": "unsaved original\n"} {
		if got, err := os.ReadFile(filepath.Join(repo, name)); err != nil || string(got) != want {
			t.Fatalf("recovery of %s = %q (%v)", name, got, err)
		}
	}
	if err := os.Remove(fail); err != nil {
		t.Fatal(err)
	}
	hold := filepath.Join(root, "hold")
	if err := os.WriteFile(hold, nil, 0600); err != nil {
		t.Fatal(err)
	}
	stopCtx, stopCancel := context.WithTimeout(ctx, 8*time.Second)
	defer stopCancel()
	queue := transport.NewRuntimeQueues(dispatch)
	submit := func(id, command string) <-chan transport.RuntimeResult {
		t.Helper()
		result, err := queue.Submit(stopCtx, transport.Request{
			RequestID: id, SessionID: fixtureID, RuntimeID: fixtureID, Command: json.RawMessage(command),
		}, transport.Admission{}, len(command))
		if err != nil {
			t.Fatal(err)
		}
		return result
	}
	waitResult := func(result <-chan transport.RuntimeResult) string {
		t.Helper()
		select {
		case ready := <-result:
			if ready.Err != nil {
				t.Fatal(ready.Err)
			}
			return string(ready.Dispatch.Outcome)
		case <-stopCtx.Done():
			t.Fatal("timed out waiting for checkpoint operation")
			return ""
		}
	}
	rewind := submit("00000000-0000-4000-8000-000000000985", `{"type":"rewindSessionToMessage","turn_count":2}`)
	ticker := time.NewTicker(10 * time.Millisecond)
	defer ticker.Stop()
	for {
		if _, err := os.Stat(filepath.Join(root, "held")); err == nil {
			break
		}
		select {
		case <-ticker.C:
		case <-stopCtx.Done():
			t.Fatal("rewind did not reach the native fork")
		}
	}
	stopped := submit("00000000-0000-4000-8000-000000000986", `{"type":"cancel"}`)
	if got := waitResult(rewind); !strings.Contains(got, "original worktree was restored") {
		t.Fatalf("stopped rewind = %s", got)
	}
	if got := waitResult(stopped); !strings.Contains(got, `"type":"ack"`) {
		t.Fatalf("stop did not acknowledge completed recovery: %s", got)
	}
	if got, err := os.ReadFile(filepath.Join(repo, tracked)); err != nil || string(got) != "dirty original\n" {
		t.Fatalf("stopped rewind left the wrong workspace: %q (%v)", got, err)
	}
	if err := os.Remove(hold); err != nil {
		t.Fatal(err)
	}
	outcome = call("00000000-0000-4000-8000-000000000984")
	if !strings.Contains(string(outcome), "sessionRewound") || strings.Contains(string(outcome), later) {
		t.Fatalf("rewind success = %s", outcome)
	}
	if got, err := os.ReadFile(filepath.Join(repo, tracked)); err != nil || string(got) != "main\n" {
		t.Fatalf("rewound file = %q (%v)", got, err)
	}
	if refs := worktreeTestGit(t, repo, "for-each-ref", "--format=%(refname)", "refs/waku"); refs != prefix+"1" {
		t.Fatalf("refs after rewind = %q", refs)
	}
	var generation int
	var stored string
	if err := db.QueryRow(`SELECT s.history_generation,d.data FROM sessions s JOIN session_details d ON s.id=d.session_id WHERE s.id=?`, fixtureID).Scan(&generation, &stored); err != nil ||
		generation != 1 || !strings.Contains(stored, "rewound-thread") || strings.Contains(stored, later) {
		t.Fatalf("rewind generation = %d, cursor changed = %t, err = %v", generation, strings.Contains(stored, "rewound-thread"), err)
	}
	var removedMessages int
	if err := db.QueryRow(`SELECT COUNT(*) FROM messages WHERE session_id=? AND turn_id=?`, fixtureID, later).Scan(&removedMessages); err != nil || removedMessages != 0 {
		t.Fatalf("later messages remain = %d, err = %v", removedMessages, err)
	}
}
