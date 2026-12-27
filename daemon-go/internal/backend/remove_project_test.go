package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestRemoveProjectTransaction(t *testing.T) {
	ctx := t.Context()
	dir := t.TempDir()
	sentinel := filepath.Join(dir, "keep.txt")
	if err := os.WriteFile(sentinel, []byte("preserve"), 0600); err != nil {
		t.Fatal(err)
	}
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	seedMetadataSideChat(t, db)
	const child = "00000000-0000-4000-8000-000000000007"
	const other = "00000000-0000-4000-8000-000000000008"
	exec := func(q string, args ...any) {
		t.Helper()
		if _, err := db.Exec(q, args...); err != nil {
			t.Fatal(err)
		}
	}
	exec("UPDATE projects SET path=?", dir)
	exec("INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,?,?)", other, "Other", t.TempDir(), 1, 1)
	exec("UPDATE sessions SET project_id=? WHERE id=?", other, child)
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	var retired, roots, employees []string
	b := &StableRuntimeBackend{Hub: hub, Sessions: live, RetireTerminals: func(tasks []string, root string) {
		retired = append(retired, tasks...)
		if root != "" {
			roots = append(roots, root)
		}
	}, StopRemovedEmployees: func(_ context.Context, ids []string) { employees = append(employees, ids...) }}
	owner := &retirementOwner{stopFixture: stopFixture{task: child}}
	if err := b.Bind(child, fixtureID, owner); err != nil {
		t.Fatal(err)
	}
	request := func(id, agent string) error {
		raw, _ := json.Marshal(map[string]any{"type": "removeProject", "projectId": id})
		_, err := b.Handle(ctx, transport.Request{Command: raw}, agent)
		return err
	}
	if err := request(fixtureProject, fixtureID); err == nil {
		t.Fatal("agent removed project")
	}
	exec("CREATE TRIGGER reject_remove BEFORE DELETE ON projects BEGIN SELECT RAISE(ABORT,'fixture rejection'); END")
	if err := request(fixtureProject, ""); err == nil {
		t.Fatal("failed removal succeeded")
	}
	if !live.HasSession(child) || !live.HasSession(fixtureID) || owner.closed.Load() != 0 || len(retired)+len(roots)+len(employees) != 0 {
		t.Fatal("failed removal changed live state")
	}
	exec("DROP TRIGGER reject_remove")
	plan, err := live.BeginProjectRemoval(ctx, fixtureProject)
	if err != nil {
		t.Fatal(err)
	}
	projects, _ := live.CatalogSnapshot()
	projects[0].Name = "renamed"
	live.ReplaceProjects(projects)
	if err := live.CommitProjectRemoval(ctx, plan); !errors.Is(err, storage.ErrSessionWriteConflict) {
		t.Fatalf("stale plan %v", err)
	}
	projects[0].Name = "Fixture"
	live.ReplaceProjects(projects)
	if err := request(fixtureProject, ""); err != nil {
		t.Fatal(err)
	}
	if err := request(fixtureProject, ""); err != nil {
		t.Fatal(err)
	}
	if live.HasSession(child) || live.HasSession(fixtureID) || owner.closed.Load() != 1 || !slices.Equal(retired, []string{fixtureID, child}) || !slices.Equal(roots, []string{dir}) || !slices.Equal(retired, employees) {
		t.Fatalf("removal %v %v %v", retired, roots, employees)
	}
	if err := request(other, ""); err != nil {
		t.Fatal(err)
	}
	for _, table := range []string{"projects", "sessions", "session_details", "messages"} {
		var n int
		if err := db.QueryRow("SELECT count(*) FROM " + table).Scan(&n); err != nil || n != 0 {
			t.Fatalf("%s remaining=%d error=%v", table, n, err)
		}
	}
	if data, err := os.ReadFile(sentinel); err != nil || string(data) != "preserve" {
		t.Fatal("checkout changed")
	}
}

func TestRemoveProjectMatchesRust(t *testing.T) {
	project := t.TempDir()
	rustRoot := t.TempDir()
	var live *storage.LiveSessions
	for _, root := range []string{rustRoot, t.TempDir()} {
		db := seedHydrationDB(t, root, true, false, false, false)
		seedMetadataSideChat(t, db)
		if _, err := db.Exec("UPDATE projects SET path=?", project); err != nil {
			t.Fatal(err)
		}
		if root == rustRoot {
			if err := db.Close(); err != nil {
				t.Fatal(err)
			}
		} else {
			defer db.Close()
			var err error
			live, err = storage.LoadLiveSessions(t.Context(), db)
			if err != nil {
				t.Fatal(err)
			}
		}
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	goClient, rust := worktreeOracleClientsIn(t, &StableRuntimeBackend{Hub: hub, Sessions: live}, rustRoot)
	req := nativeRequester(t)
	for i := range 2 {
		cmd := map[string]any{"type": "removeProject", "projectId": fixtureProject}
		if got, want := req(goClient, 5000+i, cmd), req(rust, 5000+i, cmd); got["type"] != "ack" || want["type"] != "ack" {
			t.Fatal(got, want)
		}
	}
	catalog := requestCatalog(t, rust, "00000000-0000-4000-8000-000000005005")["payload"].(map[string]any)
	for _, key := range []string{"projects", "sessions"} {
		for _, v := range catalog[key].([]any) {
			id := v.(map[string]any)["id"]
			if id == fixtureID || id == fixtureProject || id == "00000000-0000-4000-8000-000000000007" {
				t.Fatal("Rust retained removed record")
			}
		}
	}
	if projects, sessions := live.CatalogSnapshot(); len(projects)+len(sessions) != 0 {
		t.Fatal("nonempty Go catalog")
	}
}
