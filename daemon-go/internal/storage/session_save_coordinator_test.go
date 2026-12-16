package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"
)

func TestTaskStateSaveCoordinatorCreatesAndCascades(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	const project = "00000000-0000-4000-8000-000000000001"
	const parent = "00000000-0000-4000-8000-000000000002"
	const child = "00000000-0000-4000-8000-000000000003"
	makeSession := func(id, msg string) sessionFields {
		return sessionSaveFields(`{"id":"` + id + `","project_id":"` + project + `","title":"task","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":2,"messages":[{"id":"` + msg + `","role":"user","content":"work","created_at":1,"streaming":false}],"turns":[],"transcript_blocks":[]}`)
	}
	root := makeSession(parent, "00000000-0000-4000-8000-000000000004")
	root["archived_at"] = json.RawMessage(`3`)
	side := makeSession(child, "00000000-0000-4000-8000-000000000005")
	side["side_chat_of"] = json.RawMessage(`"` + parent + `"`)
	input := &SessionSaveInput{Projects: []Project{{ID: project, Name: "project", Path: "/p", CreatedAt: 1}}, Sessions: []map[string]json.RawMessage{root, side}}
	plan, err := live.prepareTaskStateSave(ctx, input, nil, NewProjectlessStore(filepath.Join(t.TempDir(), ".goddard", "projects")), 100)
	if err != nil {
		t.Fatal(err)
	}
	reply, err := live.commitTaskStateSave(ctx, plan)
	if err != nil || len(reply) != 1 || metadataString(reply[0], "id") != parent {
		t.Fatalf("save reply: %+v %v", reply, err)
	}
	if removed, _ := live.SessionRemoved(child); !removed {
		t.Fatal("new side chat not tombstoned")
	}
	var count int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id=?`, child).Scan(&count); err != nil || count != 0 {
		t.Fatalf("side chat persisted: %d %v", count, err)
	}
}

func TestTaskStateSaveCoordinatorFencesProjectRemoval(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	const project = "00000000-0000-4000-8000-000000000001"
	plan, err := live.prepareTaskStateSave(ctx, &SessionSaveInput{Projects: []Project{{ID: project, Name: "project", Path: "/p"}}}, nil, NewProjectlessStore(filepath.Join(t.TempDir(), ".goddard", "projects")), 100)
	if err != nil {
		t.Fatal(err)
	}
	live.mu.Lock()
	live.removedProjects[project] = struct{}{}
	live.mu.Unlock()
	if _, err := live.commitTaskStateSave(ctx, plan); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("removed project resurrected: %v", err)
	}
	var count int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM projects WHERE id=?`, project).Scan(&count); err != nil || count != 0 {
		t.Fatalf("project persisted: %d %v", count, err)
	}
}

func TestTaskStateSaveCoordinatorListSaveDoesNotLoadDetail(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const project = "00000000-0000-4000-8000-000000000001"
	const task = "00000000-0000-4000-8000-000000000002"
	if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,0,1)`, project, "project", "/p"); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, task, project, "old", "codex", "idle", 1, 2); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO session_details(session_id,data) VALUES(?,?)`, task, "not valid json"); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	cold, err := live.Get(task)
	if err != nil {
		t.Fatal(err)
	}
	incoming := cloneSession(cold)
	incoming["title"] = json.RawMessage(`"new"`)
	incoming["updated_at"] = json.RawMessage(`3`)
	plan, err := live.prepareTaskStateSave(ctx, &SessionSaveInput{Sessions: []map[string]json.RawMessage{incoming}}, nil, NewProjectlessStore(filepath.Join(t.TempDir(), ".goddard", "projects")), 100)
	if err != nil {
		t.Fatal(err)
	}
	reply, err := live.commitTaskStateSave(ctx, plan)
	if err != nil || len(reply) != 1 || metadataString(reply[0], "title") != "new" || sessionDetailLoaded(reply[0]) {
		t.Fatalf("list save: %+v %v", reply, err)
	}
	var detail string
	if err := conn.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, task).Scan(&detail); err != nil || detail != "not valid json" {
		t.Fatalf("detail changed: %q %v", detail, err)
	}
}
