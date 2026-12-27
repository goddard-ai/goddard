package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/gorilla/websocket"
)

func TestWorkspaceTurnEndMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	if os.Getenv("GODDARD_COMPAT_DAEMON") == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	t.Cleanup(func() { _ = db.Close() })
	if _, err := db.Exec(`UPDATE session_details SET data=json_remove(data,'$.turns[0].checkpoint') WHERE session_id=?`, fixtureID); err != nil {
		t.Fatal(err)
	}
	live := storage.NewLiveSessions(db)
	var detail []byte
	if err := db.QueryRow(`SELECT data FROM session_details WHERE session_id=?`, fixtureID).Scan(&detail); err != nil {
		t.Fatal(err)
	}
	var resident map[string]json.RawMessage
	if err := json.Unmarshal(detail, &resident); err != nil {
		t.Fatal(err)
	}
	if err := live.Put(resident); err != nil {
		t.Fatal(err)
	}
	goClient, rustClient := worktreeOracleClientsWithBackend(t, &WorkspaceFileBackend{DB: db, Sessions: live})
	goRepo, rustRepo := setupWorktreeRepo(t, t.TempDir()), setupWorktreeRepo(t, t.TempDir())

	const turn = "00000000-0000-4000-8000-000000000009"
	save := map[string]any{
		"type": "saveTaskState", "liveSessionIds": []string{},
		"projects": []map[string]any{{"id": fixtureProject, "name": "Fixture", "path": rustRepo}},
		"sessions": []map[string]any{{
			"id": fixtureID, "project_id": fixtureProject, "title": "Fixture checkpoint", "provider": "codex",
			"model": "fixture", "runtime_mode": "ask", "status": "idle", "created_at": 1, "updated_at": 4,
			"messages": []map[string]any{{
				"id": "00000000-0000-4000-8000-000000000155", "role": "user",
				"content": "Checkpoint test", "created_at": 2, "streaming": false,
			}},
			"turns": []map[string]any{{
				"id": turn, "turn_count": 1, "status": "completed", "started_at": 2, "completed_at": 4,
			}},
			"transcript_blocks": []any{},
		}},
	}
	const saveID = "00000000-0000-4000-8000-000000000156"
	if err := rustClient.WriteJSON(map[string]any{"type": "request", "requestId": saveID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": save}); err != nil {
		t.Fatal(err)
	}
	for {
		var reply struct {
			RequestID string
			Outcome   struct{ Status string }
		}
		if err := rustClient.ReadJSON(&reply); err != nil {
			t.Fatal(err)
		}
		if reply.RequestID == saveID {
			if reply.Outcome.Status != "ok" {
				t.Fatalf("Rust fixture save failed: %+v", reply)
			}
			break
		}
	}

	id := 960
	op := func(client *websocket.Conn, repo, action string, generation uint64) map[string]any {
		t.Helper()
		id++
		params := map[string]any{"type": action, "cwd": repo, "session_id": fixtureID, "turn_count": 1}
		if action == "captureTurn" {
			params["identity"] = map[string]any{"turn_id": turn, "history_generation": generation}
		}
		return worktreeRequest(t, client, id, params)
	}
	write := func(repo, path, content string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(repo, path), []byte(content), 0600); err != nil {
			t.Fatal(err)
		}
	}
	for _, side := range []struct {
		client *websocket.Conn
		repo   string
	}{{goClient, goRepo}, {rustClient, rustRepo}} {
		write(side.repo, "prior.txt", "pre-existing edit\n")
		if got := op(side.client, side.repo, "captureTurnStart", 0); got["status"] != "ok" {
			t.Fatalf("turn start failed: %+v", got)
		}
		worktreeTestGit(t, side.repo, "switch", "main")
		write(side.repo, "during.txt", "added during turn\n")
	}

	checkpoint := func(reply map[string]any) map[string]any {
		t.Helper()
		if reply["status"] != "ok" {
			t.Fatalf("turn end failed: %+v", reply)
		}
		result := reply["payload"].(map[string]any)["result"].(map[string]any)["checkpoint"].(map[string]any)
		delete(result, "created_at")
		return result
	}
	want := checkpoint(op(rustClient, rustRepo, "captureTurn", 0))
	got := checkpoint(op(goClient, goRepo, "captureTurn", 0))
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("turn end Rust %+v, Go %+v", want, got)
	}
	files := got["files"].([]any)
	if len(files) != 1 || files[0].(map[string]any)["path"] != "during.txt" {
		t.Fatalf("branch switch attributed prior edits: %+v", files)
	}
	prefix := workspaceTurnRefPrefix(fixtureID)
	goEnd := worktreeTestGit(t, goRepo, "rev-parse", prefix+"1")
	write(goRepo, "later.txt", "new after capture\n")
	retry := checkpoint(op(goClient, goRepo, "captureTurn", 0))
	if !reflect.DeepEqual(retry, got) || worktreeTestGit(t, goRepo, "rev-parse", prefix+"1") != goEnd {
		t.Fatalf("checkpoint retry overwrote result: %+v", retry)
	}
	if stale := op(goClient, goRepo, "captureTurn", 1); stale["status"] != "error" {
		t.Fatalf("stale checkpoint identity accepted: %+v", stale)
	}
	resident, err := live.Get(fixtureID)
	if err != nil || !strings.Contains(string(resident["turns"]), "during.txt") {
		t.Fatalf("resident checkpoint missing after persistence: %s (%v)", resident["turns"], err)
	}
}

func TestWorkspaceTurnLandMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	for _, client := range []*websocket.Conn{goClient, rustClient} {
		repo := setupWorktreeRepo(t, t.TempDir())
		n := 995
		check := func(want bool) {
			t.Helper()
			n++
			got := worktreeRequest(t, client, n, map[string]any{"type": "inspectTurnLand", "cwd": repo, "session_id": fixtureID, "turn_count": 1, "base": "main"})
			if got["status"] != "ok" || got["payload"].(map[string]any)["result"].(map[string]any)["value"] != want {
				t.Fatalf("want %t, got %v", want, got)
			}
		}
		check(false)
		if got := worktreeRequest(t, client, 994, map[string]any{"type": "captureTurnStart", "cwd": repo, "session_id": fixtureID, "turn_count": 1}); got["status"] != "ok" {
			t.Fatal(got)
		}
		git := func(args ...string) string { return worktreeTestGit(t, repo, args...) }
		end := workspaceTurnRefPrefix(fixtureID) + "1"
		before := git("rev-parse", "HEAD")
		git("update-ref", end, workspaceTurnRefPrefix(fixtureID)+"start-1")
		check(false)
		settle := func() { git("update-ref", end, git("commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "settle")) }
		settle()
		git("commit", "--allow-empty", "-m", "during")
		check(false)
		settle()
		check(true)
		git("commit", "--allow-empty", "-m", "later")
		check(true)
		git("switch", "--detach", before)
		check(false)
		git("switch", "feature")
		git("branch", "-f", "main", "HEAD^")
		check(false)
	}
}
