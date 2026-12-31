//go:build darwin || linux

package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestSavedBossWorkspaceRequiresAdmittedProject(t *testing.T) {
	ctx := context.Background()
	project, err := canonicalExisting(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	if got, err := savedRegisteredWorkspace(ctx, nil, project, project); err != nil || got != project {
		t.Fatalf("local workspace=%q err=%v", got, err)
	}
	if _, err = savedRegisteredWorkspace(ctx, nil, project, t.TempDir()); err == nil {
		t.Fatal("accepted a different project")
	}
	if _, err = savedRegisteredWorkspace(ctx, json.RawMessage(`{"kind":"newWorktree"}`), project, project); err == nil {
		t.Fatal("accepted a worktree that had not been prepared")
	}
}

func TestSavedBossWorkspaceAcceptsRegisteredNestedWorktree(t *testing.T) {
	ctx := context.Background()
	project := filepath.Join(setupWorktreeRepo(t, t.TempDir()), "packages", "app")
	base := "main"
	created, err := createWorkspaceWorktree(ctx, project, nil, &base, false, nil)
	if err != nil {
		t.Fatal(err)
	}
	workspace := map[string]any{"kind": "worktree", "path": created.Path}
	raw, err := json.Marshal(workspace)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := savedRegisteredWorkspace(ctx, raw, project, project); err != nil || got != canonicalBranchPath(created.Path) {
		t.Fatalf("prepared nested worktree=%q err=%v", got, err)
	}
	workspace["adoptedBy"] = "20000000-0000-4000-8000-000000000001"
	raw, err = json.Marshal(workspace)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = savedRegisteredWorkspace(ctx, raw, project, project); err == nil {
		t.Fatal("accepted a worktree already transferred to another employee")
	}
}

func TestBossWorktreeAdoptionPreservesCheckoutAndCommitsBothOwners(t *testing.T) {
	ctx := context.Background()
	project := filepath.Join(setupWorktreeRepo(t, t.TempDir()), "packages", "app")
	base := "main"
	created, err := createWorkspaceWorktree(ctx, project, nil, &base, false, nil)
	if err != nil {
		t.Fatal(err)
	}
	file := filepath.Join(created.Path, "file.txt")
	if err = os.WriteFile(file, []byte("uncommitted"), 0600); err != nil {
		t.Fatal(err)
	}
	root := t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	if err = db.Close(); err != nil {
		t.Fatal(err)
	}
	db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_synchronous=FULL")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if _, err = db.Exec(`UPDATE projects SET path=? WHERE id=?`, project, fixtureProject); err != nil {
		t.Fatal(err)
	}
	const recipient = "20000000-0000-4000-8000-000000000001"
	workspace, err := json.Marshal(map[string]any{"kind": "worktree", "path": created.Path, "name": created.Name})
	if err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(`UPDATE sessions SET workspace=?,boss_managed=1 WHERE id=?`, string(workspace), fixtureID); err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(`UPDATE session_details SET data=json_set(data,'$.workspace',json(?),'$.boss_managed',json('true')) WHERE session_id=?`, string(workspace), fixtureID); err != nil {
		t.Fatal(err)
	}
	columns := storage.SessionColumns{ID: recipient, ProjectID: fixtureProject, Title: "recipient", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 1, BossManaged: true}
	fields, err := storage.ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(fields, "detail_loaded")
	raw, err := json.Marshal(fields)
	if err != nil {
		t.Fatal(err)
	}
	var snapshot map[string]json.RawMessage
	if err = json.Unmarshal(raw, &snapshot); err != nil {
		t.Fatal(err)
	}
	prepared, err := storage.PrepareIndexedNewSessionWrite(columns, snapshot)
	if err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err = prepared.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	if err = conn.Close(); err != nil {
		t.Fatal(err)
	}
	state := json.RawMessage(`{"revision":1,"employees":[{"sessionId":"` + fixtureID + `","identity":{"name":"former employee"},"state":"expired"}]}`)
	if _, err = boss.SaveSnapshot(ctx, db, nil, state); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	directory, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer directory.Close()
	gate, err := boss.NewPromptAuthorityGate(directory)
	if err != nil {
		t.Fatal(err)
	}
	lease, err := gate.TryObserve()
	if err != nil {
		t.Fatal(err)
	}
	defer lease.Close()
	backend := StableRuntimeBackend{Sessions: live}
	check := func(projectID, path string) error {
		conn, err := db.Conn(ctx)
		if err != nil {
			return err
		}
		defer conn.Close()
		if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			return err
		}
		defer conn.ExecContext(ctx, "ROLLBACK")
		return CheckBossAdoptionInTransaction(ctx, conn, fixtureID, projectID, project, path)
	}
	if err = check(fixtureProject, created.Path); err != nil {
		t.Fatal(err)
	}
	if check(recipient, created.Path) == nil || check(fixtureProject, project) == nil {
		t.Fatal("admission accepted another project or checkout")
	}
	denied := errors.New("fixture denied adoption")
	if _, err = backend.AdoptBossWorkspace(ctx, lease, fixtureID, recipient, project, created.Path, func(context.Context, *sql.Conn) error { return denied }); !errors.Is(err, denied) {
		t.Fatalf("adoption bypassed authorization: %v", err)
	}
	before, err := live.Get(fixtureID)
	if err != nil || strings.Contains(string(before["workspace"]), recipient) {
		t.Fatalf("denied transfer changed owner: %s %v", before["workspace"], err)
	}
	authorize := func(context.Context, *sql.Conn) error { return nil }
	for range 2 {
		name, err := backend.AdoptBossWorkspace(ctx, lease, fixtureID, recipient, project, created.Path, authorize)
		if err != nil || name != "former employee" {
			t.Fatalf("adoption name=%q err=%v", name, err)
		}
	}
	if check(fixtureProject, created.Path) == nil {
		t.Fatal("admission accepted a forwarded checkout")
	}
	from, err := live.Get(fixtureID)
	if err != nil || !strings.Contains(string(from["workspace"]), recipient) {
		t.Fatalf("source did not forward: %s %v", from["workspace"], err)
	}
	to, err := live.Get(recipient)
	if err != nil || !strings.Contains(string(to["workspace"]), created.Name) || strings.Contains(string(to["workspace"]), "adoptedBy") {
		t.Fatalf("recipient did not take ownership: %s %v", to["workspace"], err)
	}
	if content, err := os.ReadFile(file); err != nil || string(content) != "uncommitted" {
		t.Fatalf("adoption changed checkout: %q %v", content, err)
	}
}
