package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestBossHandoffPendingWork(t *testing.T) {
	parent, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	project := setupWorktreeRepo(t, parent)
	path := filepath.Join(parent, "employee")
	worktreeTestGit(t, project, "worktree", "add", "--detach", path, "feature")
	base := "HEAD"
	candidate := handoffCandidate{path: path, project: project, base: &base, qa: "feature"}
	check := func(want bool, files ...handoffDeliverable) {
		t.Helper()
		got, err := candidate.pending(t.Context(), files)
		if err != nil || got != want {
			t.Fatalf("pending %t, want %t: %v", got, want, err)
		}
	}
	check(false)
	source := filepath.Join(path, "result.txt")
	copy := filepath.Join(parent, "published")
	write := func(file, text string) {
		t.Helper()
		if err := os.WriteFile(file, []byte(text), 0600); err != nil {
			t.Fatal(err)
		}
	}
	write(source, "first")
	check(true)
	write(copy, "first")
	delivered := handoffDeliverable{Path: copy, SourcePath: &source}
	check(false, delivered)
	write(source, "other")
	check(true, delivered)
	worktreeTestGit(t, path, "add", "result.txt")
	worktreeTestGit(t, path, "commit", "-m", "new output")
	check(true)
	commit := worktreeTestGit(t, path, "rev-parse", "HEAD")
	worktreeTestGit(t, project, "commit", "--allow-empty", "-m", "intervening")
	worktreeTestGit(t, project, "cherry-pick", commit)
	check(false)
	write(source, "later")
	check(true)
	candidate.path = project
	if _, err = candidate.pending(t.Context(), nil); err == nil {
		t.Fatal("accepted primary checkout")
	}
}

func TestBossHandoffRevalidatesOwnership(t *testing.T) {
	root := t.TempDir()
	live := storage.NewLiveSessions(nil)
	live.ReplaceProjects([]storage.Project{{ID: "p", Name: "Project", Path: root}})
	publish := func(extra string) {
		t.Helper()
		ws := map[string]any{"kind": "worktree", "path": root}
		if extra == "borrowed" {
			ws["borrowed"] = true
		}
		if extra == "adopted" {
			ws["adoptedBy"] = "10000000-0000-4000-8000-000000000002"
		}
		data, _ := json.Marshal(ws)
		if err := live.Put(map[string]json.RawMessage{"id": json.RawMessage(`"` + fixtureID + `"`), "project_id": json.RawMessage(`"p"`), "title": json.RawMessage(`"Fallback"`), "workspace": data}); err != nil {
			t.Fatal(err)
		}
	}
	const state = `{"retiredEmployees":[{"sessionId":"` + fixtureID + `","state":"expired","expiredAt":10,"assignment":{"outcomeId":"o"}}],"outcomes":[{"id":"o","outcome":"goal"}]}`
	calls := 0
	change := ""
	b := BossViewBackend{HandoffSessions: live, Enabled: func(context.Context) bool { return true }, Activate: func(context.Context) error { return nil }, ReadSettings: func() ([]byte, error) { return []byte("{}"), nil }, Snapshot: func(context.Context) (json.RawMessage, error) {
		calls++
		if change == "adopted" && calls == 2 {
			publish(change)
		}
		if change == "resumed" && calls == 2 {
			return json.RawMessage(`{}`), nil
		}
		return json.RawMessage(state), nil
	}}
	req := transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"taskHandoffs"}}`)}
	if _, err := b.Handle(t.Context(), req, fixtureID); err == nil || calls != 0 {
		t.Fatal("employee inspected handoffs")
	}
	for _, action := range []string{"", "borrowed", "adopted", "resumed"} {
		calls, change = 0, action
		if action == "borrowed" {
			publish(action)
		} else {
			publish("")
		}
		reply, err := b.Handle(t.Context(), req, "")
		if err != nil {
			t.Fatal(err)
		}
		var response struct {
			Payload struct {
				Result struct {
					Type string
					Rows []taskHandoff
				}
			}
		}
		if err = json.Unmarshal(reply, &response); err != nil || response.Payload.Result.Type != "taskHandoffs" {
			t.Fatalf("response: %s %v", reply, err)
		}
		rows := response.Payload.Result.Rows
		if action == "" {
			if len(rows) != 1 || !rows[0].WorkspaceUnavailable || rows[0].JobTitle != "Fallback" || rows[0].Outcome == nil || *rows[0].Outcome != "goal" {
				t.Fatalf("missing inaccessible checkout: %s", reply)
			}
		} else if rows == nil || len(rows) != 0 {
			t.Fatalf("reported %s: %s", action, reply)
		}
	}
}
