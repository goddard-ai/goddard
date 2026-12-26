package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestCodexResponseForkPersistsIndependentTranscript(t *testing.T) {
	ctx := t.Context()
	root := t.TempDir()
	repo := setupWorktreeRepo(t, t.TempDir())
	db := seedHydrationDB(t, root, true, false, false, false)
	t.Cleanup(func() { _ = db.Close() })
	const later = "00000000-0000-4000-8000-000000000971"
	_, err := db.Exec(`UPDATE session_details SET data=json_set(data,
		'$.provider_cursor',json_object('provider','codex','threadId','source-thread'),
		'$.turns[#]',json_object('id',?,'turn_count',2,'status','completed','provider_turn_started',json('true'),'started_at',6,'completed_at',7))
		WHERE session_id=?`, later, fixtureID)
	if err != nil {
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
	if err := live.Put(row); err != nil {
		t.Fatal(err)
	}
	sourceRef := workspaceTurnRefPrefix(fixtureID)
	worktreeTestGit(t, repo, "update-ref", sourceRef+"1", "main")
	worktreeTestGit(t, repo, "update-ref", sourceRef+"2", "feature")

	binary := filepath.Join(root, "codex")
	const fixture = `#!/usr/bin/env python3
import json, pathlib, sys
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    if method == "initialize":
        result = {}
    elif method == "initialized":
        continue
    elif method == "thread/turns/list":
        assert request["params"]["threadId"] == "source-thread"
        assert request["params"]["limit"] == 2
        result = {"data": [{"id":"latest"}, {"id":"selected"}]}
    elif method == "thread/fork":
        assert request["params"]["threadId"] == "source-thread"
        assert request["params"]["lastTurnId"] == "selected"
        assert request["params"]["excludeTurns"]
        assert request["params"]["deferGoalContinuation"]
        result = {"thread":{"id":"native-fork"}}
    else:
        raise AssertionError(method)
    print(json.dumps({"id":request["id"], "result":result}), flush=True)
pathlib.Path("provider-flushed").write_text("closed")
`
	if err := os.WriteFile(binary, []byte(fixture), 0700); err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &StableRuntimeBackend{Hub: hub, Sessions: live, ResolveForkBinary: func(context.Context, string) (string, error) { return binary, nil }}
	dispatch := &transport.Dispatcher{Hub: hub, Backend: backend, Cache: &transport.ResponseCache{}}
	result, err := dispatch.Dispatch(ctx, transport.Request{
		RequestID: "00000000-0000-4000-8000-000000000972", SessionID: fixtureID, RuntimeID: fixtureID,
		Command: json.RawMessage(`{"type":"forkSessionFromResponse","turn_count":1}`),
	}, transport.Admission{})
	if err != nil {
		t.Fatal(err)
	}
	var outcome struct {
		Status  string
		Payload struct {
			Type    string
			Session map[string]json.RawMessage
		}
	}
	if err := json.Unmarshal(result.Outcome, &outcome); err != nil || outcome.Status != "ok" || outcome.Payload.Type != "sessionForked" {
		t.Fatalf("response fork outcome = %s, err = %v", result.Outcome, err)
	}
	if got, err := os.ReadFile(filepath.Join(repo, "provider-flushed")); err != nil || string(got) != "closed" {
		t.Fatalf("fork returned before the native writer closed: %q, %v", got, err)
	}
	fork := outcome.Payload.Session
	forkID := forkString(fork, "id")
	if forkID == fixtureID || forkString(fork, "auto_title") != "Task (2)" ||
		!strings.Contains(string(fork["provider_cursor"]), "native-fork") {
		t.Fatalf("forked task identity = %s, title = %s, cursor = %s", forkID, fork["auto_title"], fork["provider_cursor"])
	}
	var forkTurns []map[string]json.RawMessage
	if err := json.Unmarshal(fork["turns"], &forkTurns); err != nil || len(forkTurns) != 1 ||
		forkString(forkTurns[0], "id") == "00000000-0000-4000-8000-000000000009" {
		t.Fatalf("forked turn boundary = %s (%v)", fork["turns"], err)
	}
	if !strings.Contains(string(forkTurns[0]["checkpoint"]), workspaceTurnRefPrefix(forkID)+"1") {
		t.Fatalf("checkpoint did not follow the fork: %s", forkTurns[0]["checkpoint"])
	}
	if got := worktreeTestGit(t, repo, "for-each-ref", "--format=%(refname)", workspaceTurnRefPrefix(forkID)+"*"); got != workspaceTurnRefPrefix(forkID)+"1" {
		t.Fatalf("copied checkpoint refs = %q", got)
	}
	var stored string
	if err := db.QueryRow(`SELECT data FROM session_details WHERE session_id=?`, forkID).Scan(&stored); err != nil ||
		!strings.Contains(stored, "native-fork") || strings.Contains(stored, later) {
		t.Fatalf("native fork was not persisted through selected turn: %v", err)
	}
	original, err := live.Get(fixtureID)
	if err != nil || !strings.Contains(string(original["turns"]), later) || strings.Contains(string(original["provider_cursor"]), "native-fork") {
		t.Fatalf("source transcript changed: %v", err)
	}
}
