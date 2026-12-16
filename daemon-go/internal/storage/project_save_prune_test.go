package storage

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"testing"
)

func TestProjectSavePrunesOnlyExpiredUnusedProjectless(t *testing.T) {
	const used = "00000000-0000-4000-8000-000000000001"
	const expired = "00000000-0000-4000-8000-000000000002"
	const recent = "00000000-0000-4000-8000-000000000003"
	const future = "00000000-0000-4000-8000-000000000004"
	const ordinary = "00000000-0000-4000-8000-000000000005"
	const lexical = "00000000-0000-4000-8000-000000000006"
	home := t.TempDir()
	root := filepath.Join(home, ".goddard", "projects")
	store := NewProjectlessStore(root)
	lexicalPath := filepath.Join(root, "x") + string(filepath.Separator) + ".." + string(filepath.Separator) + "other"
	batch := &projectSave{projects: []Project{
		{ID: used, Path: filepath.Join(root, "used"), CreatedAt: 1},
		{ID: expired, Path: filepath.Join(home, ".waku", "projects", "old"), CreatedAt: 1},
		{ID: recent, Path: filepath.Join(home, ".goddard", "2025-01-01", "recent"), CreatedAt: 2},
		{ID: future, Path: filepath.Join(root, "future"), CreatedAt: 999999},
		{ID: ordinary, Path: filepath.Join(home, "project"), CreatedAt: 1},
		{ID: lexical, Path: lexicalPath, CreatedAt: 1},
	}}
	sessions := map[string]sessionFields{"s": sessionSaveFields(`{"project_id":"` + used + `"}`)}
	if err := batch.pruneUnusedProjectless(store, sessions, 86401); err != nil {
		t.Fatal(err)
	}
	var ids []string
	for _, project := range batch.projects {
		ids = append(ids, project.ID)
	}
	if !reflect.DeepEqual(ids, []string{used, recent, future, ordinary}) {
		t.Fatalf("remaining: %v", ids)
	}
	if len(batch.pruned) != 2 {
		t.Fatalf("pruned: %v", batch.pruned)
	}
	if store.isProjectlessPath(lexicalPath) {
		t.Fatal("catalog classification weakened deletion safety")
	}
}

func TestProjectSavePruningFencesConcurrentMembership(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const project = "00000000-0000-4000-8000-000000000001"
	const task = "00000000-0000-4000-8000-000000000002"
	root := filepath.Join(t.TempDir(), ".goddard", "projects")
	workspace := filepath.Join(root, "old")
	if err := os.MkdirAll(workspace, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(workspace, "keep"), []byte("data"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,0,1)`, project, "project", filepath.Join(root, "old")); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	projects, _ := live.CatalogSnapshot()
	batch, err := prepareProjectSave(projects, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := batch.pruneUnusedProjectless(NewProjectlessStore(root), nil, 86401); err != nil {
		t.Fatal(err)
	}
	if len(batch.projects) != 0 {
		t.Fatal("project not selected for pruning")
	}
	if err := live.Put(sessionSaveFields(`{"id":"` + task + `","project_id":"` + project + `"}`)); err != nil {
		t.Fatal(err)
	}
	if err := live.commitTaskStateChanges(ctx, nil, nil, &taskStateCommit{expectedProjects: projects, projects: batch}); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("concurrent membership was not fenced: %v", err)
	}
	var count int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM projects WHERE id=?`, project).Scan(&count); err != nil || count != 1 {
		t.Fatalf("project removed: %d %v", count, err)
	}
	if err := live.Remove(task); err != nil {
		t.Fatal(err)
	}
	if err := live.commitTaskStateChanges(ctx, nil, nil, &taskStateCommit{expectedProjects: projects, projects: batch}); err != nil {
		t.Fatal(err)
	}
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM projects WHERE id=?`, project).Scan(&count); err != nil || count != 0 {
		t.Fatalf("project not pruned: %d %v", count, err)
	}
	if data, err := os.ReadFile(filepath.Join(workspace, "keep")); err != nil || string(data) != "data" {
		t.Fatalf("workspace changed: %q %v", data, err)
	}
}
