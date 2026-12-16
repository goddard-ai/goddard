package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"
)

func TestTaskStateCommitAtomicAndPrivate(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const projectID = "00000000-0000-4000-8000-000000000001"
	const oldID = "00000000-0000-4000-8000-000000000002"
	const newID = "00000000-0000-4000-8000-000000000003"
	const privateID = "00000000-0000-4000-8000-000000000004"
	if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,0,1)`, projectID, "original", "/original"); err != nil {
		t.Fatal(err)
	}
	old := sessionSaveFields(`{"id":"` + oldID + `","project_id":"` + projectID + `","title":"old","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":2,"messages":[{"id":"00000000-0000-4000-8000-000000000005","role":"user","content":"hello","created_at":1,"streaming":false}],"turns":[],"transcript_blocks":[]}`)
	initial, err := prepareNewSessionSave(old)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = initial.write.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	snapshot, columns, err := live.BeginSessionUpdate(ctx, oldID)
	if err != nil {
		t.Fatal(err)
	}
	candidate := cloneSession(snapshot)
	candidate["title"] = json.RawMessage(`"updated"`)
	candidate["metadata_revision"] = json.RawMessage(`1`)
	columns.Title = "updated"
	columns.MetadataRevision = 1
	newSession := cloneSession(old)
	newSession["id"] = json.RawMessage(`"` + newID + `"`)
	newSession["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000006","role":"user","content":"new","created_at":1,"streaming":false}]`)
	created, err := prepareNewSessionSave(newSession)
	if err != nil {
		t.Fatal(err)
	}
	private := cloneSession(old)
	private["id"] = json.RawMessage(`"` + privateID + `"`)
	private["incognito"] = json.RawMessage(`true`)
	privateSave, err := prepareNewSessionSave(private)
	if err != nil {
		t.Fatal(err)
	}
	projects, _ := live.CatalogSnapshot()
	incomingProject := Project{ID: projectID, Name: "renamed", Path: "/original", CreatedAt: 1}
	projectBatch, err := prepareProjectSave(projects, []Project{incomingProject}, nil)
	if err != nil {
		t.Fatal(err)
	}
	plan := &taskStateCommit{expectedProjects: projects, projects: projectBatch, created: []*newSessionSave{created, privateSave}}
	changes := []LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: columns}}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_insert BEFORE INSERT ON sessions WHEN NEW.id='`+newID+`' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = live.commitTaskStateChanges(ctx, changes, nil, plan); err == nil {
		t.Fatal("failed batch committed")
	}
	var title, name string
	if err = conn.QueryRowContext(ctx, `SELECT title FROM sessions WHERE id=?`, oldID).Scan(&title); err != nil || title != "old" {
		t.Fatalf("old row: %s %v", title, err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT name FROM projects WHERE id=?`, projectID).Scan(&name); err != nil || name != "original" {
		t.Fatalf("project rollback: %s %v", name, err)
	}
	if got, _ := live.Get(newID); got != nil {
		t.Fatal("failed commit published new task")
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_insert`); err != nil {
		t.Fatal(err)
	}
	if err = live.commitTaskStateChanges(ctx, changes, nil, plan); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT title FROM sessions WHERE id=?`, oldID).Scan(&title); err != nil || title != "updated" {
		t.Fatalf("updated row: %s %v", title, err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT name FROM projects WHERE id=?`, projectID).Scan(&name); err != nil || name != "renamed" {
		t.Fatalf("project: %s %v", name, err)
	}
	var count int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id=?`, privateID).Scan(&count); err != nil || count != 0 {
		t.Fatalf("private persisted: %d %v", count, err)
	}
	if got, _ := live.Get(newID); got == nil {
		t.Fatal("new task not published")
	}
	privateSnapshot, privateColumns, err := live.BeginSessionUpdate(ctx, privateID)
	if err != nil {
		t.Fatal(err)
	}
	privateEdit := cloneSession(privateSnapshot)
	privateEdit["title"] = json.RawMessage(`"private update"`)
	privateColumns.Title = "private update"
	if err = live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: privateSnapshot, Candidate: privateEdit, Columns: privateColumns}}); err != nil {
		t.Fatalf("private update: %v", err)
	}
	if got, _ := live.Get(privateID); string(got["title"]) != `"private update"` {
		t.Fatal("private update not published")
	}
	if err = live.commitTaskStateChanges(ctx, nil, nil, plan); err == nil {
		t.Fatal("stale catalog snapshot accepted")
	}
}

func TestTaskStateCommitFencesRemovedNewSession(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	const id = "00000000-0000-4000-8000-000000000001"
	session := sessionSaveFields(`{"id":"` + id + `","project_id":"00000000-0000-4000-8000-000000000002","title":"task","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":1,"messages":[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"hello","created_at":1,"streaming":false}],"turns":[],"transcript_blocks":[]}`)
	created, err := prepareNewSessionSave(session)
	if err != nil {
		t.Fatal(err)
	}
	batch, err := prepareProjectSave(nil, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	plan := &taskStateCommit{expectedProjects: nil, projects: batch, created: []*newSessionSave{created}}
	removal, err := live.BeginSessionRemoval(ctx, id)
	if err != nil {
		t.Fatal(err)
	}
	if err := live.CommitSessionRemoval(ctx, removal); err != nil {
		t.Fatal(err)
	}
	if err := live.commitTaskStateChanges(ctx, nil, nil, plan); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("removed task reintroduced: %v", err)
	}
	var n int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id=?`, id).Scan(&n); err != nil || n != 0 {
		t.Fatalf("removed task persisted: %d %v", n, err)
	}
}
