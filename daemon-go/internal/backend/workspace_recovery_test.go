package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestWorkspaceRecovery(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	for _, mode := range []string{"selected", "archive", "turn", "resident", "local", "stale"} {
		t.Run(mode, func(t *testing.T) {
			repo := setupWorktreeRepo(t, canonicalBranchPath(t.TempDir()))
			db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
			defer db.Close()
			const pending = `{"baseBranch":"main","kind":"newWorktree"}`
			for _, stmt := range []string{`UPDATE sessions SET workspace=?`, `UPDATE session_details SET data=json_set(data,'$.workspace',json(?))`} {
				if _, err := db.Exec(stmt, pending); err != nil {
					t.Fatal(err)
				}
			}
			if _, err := db.Exec("UPDATE projects SET path=?", repo); err != nil {
				t.Fatal(err)
			}
			if mode == "stale" {
				if _, err := db.Exec(`UPDATE sessions SET workspace=json_object('kind','worktree','name','existing','path',?)`, repo); err != nil {
					t.Fatal(err)
				}
			}
			conn, err := db.Conn(t.Context())
			if err != nil {
				t.Fatal(err)
			}
			columns, err := storage.LoadSessionColumns(t.Context(), conn)
			conn.Close()
			if err != nil {
				t.Fatal(err)
			}
			skeleton, err := storage.ProjectSession(columns[0])
			if err != nil {
				t.Fatal(err)
			}
			detail, err := json.Marshal(skeleton)
			if err != nil {
				t.Fatal(err)
			}
			live := storage.NewLiveSessions(db)
			var row map[string]json.RawMessage
			if err := json.Unmarshal(detail, &row); err != nil {
				t.Fatal(err)
			}
			if err := live.Put(row); err != nil {
				t.Fatal(err)
			}
			live.ReplaceProjects([]storage.Project{{ID: fixtureProject, Name: "Fixture", Path: repo}})
			runtime := &StableRuntimeBackend{Sessions: live}
			backend := &WorkspaceFileBackend{RecoverTaskWorkspace: runtime.RecoverTaskWorkspace}
			call := func(path any, restore, ok bool) map[string]any {
				t.Helper()
				cmd, _ := json.Marshal(map[string]any{"type": "workspace", "operation": map[string]any{"type": "recoverTaskWorkspace", "session_id": fixtureID, "path": path, "restore": restore}})
				request := transport.Request{Command: cmd}
				if _, err := backend.Handle(t.Context(), request, "agent"); err == nil {
					t.Fatal("accepted agent")
				}
				result, err := backend.Handle(t.Context(), request, "")
				if !ok {
					if err == nil {
						t.Fatal("unexpected success", string(result))
					}
					return nil
				}
				if err != nil {
					t.Fatal(err)
				}
				var out struct {
					Payload struct {
						Result struct{ Workspace map[string]any }
					}
				}
				if err := json.Unmarshal(result, &out); err != nil {
					t.Fatal(err)
				}
				return out.Payload.Result.Workspace
			}
			if mode == "stale" {
				got := call(nil, false, true)
				var path string
				if err := db.QueryRow(`SELECT json_extract(data,'$.workspace.path') FROM session_details WHERE session_id=?`, fixtureID).Scan(&path); err != nil || path != repo || got["path"] != repo {
					t.Fatal(got, path, err)
				}
				return
			}
			if mode == "local" {
				got := call(repo, false, true)
				if got["kind"] != "local" || call(nil, false, true)["kind"] != "local" {
					t.Fatal(got)
				}
				return
			}
			if call(nil, false, true) != nil {
				t.Fatal("assigned missing checkout")
			}
			call(repo, true, false)
			call(nil, true, false)
			call(setupWorktreeRepo(t, t.TempDir()), false, false)
			var got map[string]any
			if mode == "selected" || mode == "resident" {
				target := filepath.Join(filepath.Dir(repo), "borrowed")
				worktreeTestGit(t, repo, "worktree", "add", "--detach", target, "main")
				if mode == "resident" {
					runtime.routes = map[string]*stableStopRoute{fixtureID: {cwd: target}}
					got = call(repo, false, true)
				} else {
					got = call(target, false, true)
				}
				if got["borrowed"] != true || got["path"] != target {
					t.Fatal(got)
				}
			} else {
				if err := os.WriteFile(filepath.Join(repo, "saved"), []byte("recover"), 0600); err != nil {
					t.Fatal(err)
				}
				if mode == "archive" {
					if err := captureWorkspaceSnapshot(t.Context(), repo, "refs/waku/session-"+fixtureID+"-archive", false); err != nil {
						t.Fatal(err)
					}
				} else {
					worktreeTestGit(t, repo, "add", "saved")
					tree := worktreeTestGit(t, repo, "write-tree")
					snapshot := worktreeTestGit(t, repo, "commit-tree", tree, "-m", "snapshot")
					prefix := workspaceTurnRefPrefix(fixtureID)
					worktreeTestGit(t, repo, "update-ref", prefix+"10", snapshot)
					worktreeTestGit(t, repo, "update-ref", prefix+"2", "main")
					call(nil, true, false)
					worktreeTestGit(t, repo, "update-ref", prefix+"base-10", "HEAD")
				}
				got = call(nil, true, true)
				if got["borrowed"] != nil {
					t.Fatal(got)
				}
				target := got["path"].(string)
				data, err := os.ReadFile(filepath.Join(target, "saved"))
				if err != nil || string(data) != "recover" || worktreeTestGit(t, target, "rev-parse", "HEAD") != worktreeTestGit(t, repo, "rev-parse", "HEAD") {
					t.Fatal(got, err)
				}
			}
			if got["baseBranch"] != "main" || got["kind"] != "worktree" {
				t.Fatal(got)
			}
			if current := call(nil, false, true); current["path"] != got["path"] {
				t.Fatal(current)
			}
			var column, blob string
			if err := db.QueryRow(`SELECT json_extract(workspace,'$.path'),json_extract(data,'$.workspace.path') FROM sessions JOIN session_details ON sessions.id=session_details.session_id WHERE sessions.id=?`, fixtureID).Scan(&column, &blob); err != nil || column != got["path"] || blob != column {
				t.Fatal(column, blob, err)
			}
		})
	}
}
