package storage

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"reflect"
	"testing"
	"time"
)

func TestSessionRemovalAtomicTreeAndMembershipFence(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	ids := []string{"00000000-0000-4000-8000-000000000011", "00000000-0000-4000-8000-000000000012", "00000000-0000-4000-8000-000000000013", "00000000-0000-4000-8000-000000000014"}
	for i, id := range ids {
		columns := SessionColumns{ID: id, ProjectID: "00000000-0000-4000-8000-000000000002", Title: fmt.Sprintf("task-%d", i), Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
		if i == 1 || i == 2 {
			columns.SideChatOf = &ids[i-1]
		}
		projection, err := ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		encoded, _ := json.Marshal(projection)
		var skeleton sessionFields
		if err := json.Unmarshal(encoded, &skeleton); err != nil {
			t.Fatal(err)
		}
		full := cloneSession(skeleton)
		delete(full, "detail_loaded")
		full["messages"] = json.RawMessage(fmt.Sprintf(`[{"id":"00000000-0000-4000-8000-%012d","role":"user","content":"test","created_at":3,"streaming":false}]`, 100+i))
		insert, err := PrepareIndexedNewSessionWrite(columns, full)
		if err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if err = insert.Write(ctx, conn); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			t.Fatal(err)
		}
		if err = live.Put(skeleton); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := conn.ExecContext(ctx, stableResourceWatchSchema); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_watches VALUES(?,?,?,?,?)`, ids[0], ids[0], ids[0], 1, 0); err != nil {
		t.Fatal(err)
	}
	plan, err := live.BeginSessionRemoval(ctx, ids[0])
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(plan.IDs(), ids[:3]) {
		t.Fatalf("descendants: %v", plan.IDs())
	}
	// A side chat added after planning must cause a conflict, not an orphan.
	extraID := "00000000-0000-4000-8000-000000000015"
	extra := sessionFields{"id": json.RawMessage(`"` + extraID + `"`), "side_chat_of": json.RawMessage(`"` + ids[0] + `"`)}
	if err = live.Put(extra); err != nil {
		t.Fatal(err)
	}
	if err = live.CommitSessionRemoval(ctx, plan); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("new descendant accepted: %v", err)
	}
	parent, columns, err := live.BeginColdSessionUpdate(ctx, ids[0])
	if err != nil {
		t.Fatal(err)
	}
	archived := cloneSession(parent)
	archived["archived_at"] = json.RawMessage(`42`)
	timestamp := uint64(42)
	columns.ArchivedAt = &timestamp
	err = live.ApplyTaskMetadataChanges(ctx, []LiveSessionChange{{Expected: parent, Candidate: archived, Columns: columns}}, plan.snapshots[1:])
	if !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("archive accepted newly added side chat: %v", err)
	}
	if err = live.Remove(extraID); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_child_delete BEFORE DELETE ON sessions WHEN OLD.id='`+ids[1]+`' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = live.CommitSessionRemoval(ctx, plan); err == nil {
		t.Fatal("failed delete committed")
	}
	var markerTable bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='go_stable_resource_removals')`).Scan(&markerTable); err != nil || markerTable {
		t.Fatalf("failed deletion retained resource removal marker: %v", err)
	}
	for _, id := range ids {
		var n int
		if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id=?`, id).Scan(&n); err != nil || n != 1 {
			t.Fatalf("rollback %s: %d %v", id, n, err)
		}
		if row, _ := live.Get(id); row == nil {
			t.Fatalf("lost live row %s", id)
		}
	}
	for _, id := range ids[:3] {
		if removed, err := live.SessionRemoved(id); err != nil || removed {
			t.Fatalf("failed deletion fenced %s: %v", id, err)
		}
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_child_delete`); err != nil {
		t.Fatal(err)
	}
	// Hold the SQLite writer while the delete reserves its live membership.
	sibling, columns, err := live.BeginSessionUpdate(ctx, ids[3])
	if err != nil {
		t.Fatal(err)
	}
	candidate := cloneSession(sibling)
	candidate["side_chat_of"] = json.RawMessage(`"` + ids[0] + `"`)
	columns.SideChatOf = &ids[0]
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- live.CommitSessionRemoval(ctx, plan) }()
	deadline := time.Now().Add(3 * time.Second)
	for {
		live.mu.Lock()
		reserved := live.removalInProgress
		live.mu.Unlock()
		if reserved {
			break
		}
		if time.Now().After(deadline) {
			_, _ = conn.ExecContext(ctx, "ROLLBACK")
			t.Fatal("removal did not reserve membership")
		}
		time.Sleep(time.Millisecond)
	}
	if err = live.StageSessionUpdate(sibling, candidate, columns); !errors.Is(err, ErrSessionWriteConflict) {
		_, _ = conn.ExecContext(ctx, "ROLLBACK")
		t.Fatalf("membership changed during deletion: %v", err)
	}
	moved := cloneSession(sibling)
	moved["project_id"] = json.RawMessage(`"00000000-0000-4000-8000-000000000099"`)
	movedColumns := columns
	movedColumns.SideChatOf = nil
	movedColumns.ProjectID = "00000000-0000-4000-8000-000000000099"
	if err = live.StageSessionUpdate(sibling, moved, movedColumns); !errors.Is(err, ErrSessionWriteConflict) {
		_, _ = conn.ExecContext(ctx, "ROLLBACK")
		t.Fatalf("project membership changed during deletion: %v", err)
	}
	stalePut := make(chan error, 1)
	go func() { stalePut <- live.Put(plan.snapshots[0]) }()
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	if err = <-done; err != nil {
		t.Fatal(err)
	}
	var markerCount int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_resource_removals WHERE task_id=?`, ids[0]).Scan(&markerCount); err != nil || markerCount != 1 {
		t.Fatalf("committed deletion missing resource removal marker: %d %v", markerCount, err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_resource_removals VALUES(?)`, ids[3]); err != nil {
		t.Fatal(err)
	}
	if err = DrainRemovedResourceCandidates(ctx, conn, func(string, string) error { return nil }); err == nil {
		t.Fatal("resource cleanup accepted a task that exists again")
	}
	if err = <-stalePut; !errors.Is(err, ErrSessionRemoved) {
		t.Fatalf("concurrent stale snapshot revived task: %v", err)
	}
	for i, id := range ids {
		var n int
		if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id=?`, id).Scan(&n); err != nil || (n == 1) != (i == 3) {
			t.Fatalf("row %s: %d %v", id, n, err)
		}
		wantMessages := 0
		if i == 3 {
			wantMessages = 1
		}
		if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=?`, id).Scan(&n); err != nil || n != wantMessages {
			t.Fatalf("messages for %s: got %d, want %d: %v", id, n, wantMessages, err)
		}
		row, err := live.Get(id)
		if err != nil || (row != nil) != (i == 3) {
			t.Fatalf("live row %s: %v", id, err)
		}
	}
	for _, snapshot := range plan.snapshots {
		id, _ := sessionID(snapshot)
		if removed, err := live.SessionRemoved(id); err != nil || !removed {
			t.Fatalf("removed task %s not fenced: %v", id, err)
		}
		if err := live.Put(snapshot); !errors.Is(err, ErrSessionRemoved) {
			t.Fatalf("stale snapshot revived %s: %v", id, err)
		}
	}
	if removed, err := live.SessionRemoved(ids[3]); err != nil || removed {
		t.Fatalf("sibling fenced: %v", err)
	}
	absent := "00000000-0000-4000-8000-000000000016"
	missing, err := live.BeginSessionRemoval(ctx, absent)
	if err != nil {
		t.Fatal(err)
	}
	if err = live.CommitSessionRemoval(ctx, missing); err != nil {
		t.Fatal(err)
	}
	if err = live.Put(sessionFields{"id": json.RawMessage(`"` + absent + `"`)}); !errors.Is(err, ErrSessionRemoved) {
		t.Fatalf("missing task revived: %v", err)
	}

}

func TestProjectlessProjectRemovalIsAtomicAndKeepsSharedProjects(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	root := filepath.Join(t.TempDir(), ".goddard", "projects")
	path := filepath.Join(root, "2026-12-16", "task")
	const projectID = "00000000-0000-4000-8000-000000000002"
	ids := []string{"00000000-0000-4000-8000-000000000011", "00000000-0000-4000-8000-000000000012"}
	if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,0,1)`, projectID, "No project", path); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	live.ReplaceProjects([]Project{{ID: projectID, Name: "No project", Path: path}})
	for _, id := range ids {
		columns := SessionColumns{ID: id, ProjectID: projectID, Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
		projection, err := ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		encoded, err := json.Marshal(projection)
		if err != nil {
			t.Fatal(err)
		}
		var skeleton sessionFields
		if err := json.Unmarshal(encoded, &skeleton); err != nil {
			t.Fatal(err)
		}
		full := cloneSession(skeleton)
		delete(full, "detail_loaded")
		insert, err := PrepareIndexedNewSessionWrite(columns, full)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if err := insert.Write(ctx, conn); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
			t.Fatal(err)
		}
		if err := live.Put(skeleton); err != nil {
			t.Fatal(err)
		}
	}
	store := NewProjectlessStore(root)
	first, err := live.BeginSessionRemoval(ctx, ids[0])
	if err != nil {
		t.Fatal(err)
	}
	if got, err := live.CommitSessionRemovalWithProjectless(ctx, first, store); err != nil || got != "" {
		t.Fatalf("shared project removed: %q %v", got, err)
	}
	second, err := live.BeginSessionRemoval(ctx, ids[1])
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_project_delete BEFORE DELETE ON projects BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if got, err := live.CommitSessionRemovalWithProjectless(ctx, second, store); err == nil || got != "" {
		t.Fatalf("failed transaction exposed workspace: %q %v", got, err)
	}
	var count int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id=?`, ids[1]).Scan(&count); err != nil || count != 1 {
		t.Fatalf("session did not roll back: %d %v", count, err)
	}
	projects, _ := live.CatalogSnapshot()
	if len(projects) != 1 {
		t.Fatal("live project did not roll back")
	}
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER reject_project_delete`); err != nil {
		t.Fatal(err)
	}
	if got, err := live.CommitSessionRemovalWithProjectless(ctx, second, store); err != nil || got != path {
		t.Fatalf("last removal: %q %v", got, err)
	}
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM projects WHERE id=?`, projectID).Scan(&count); err != nil || count != 0 {
		t.Fatalf("project persisted: %d %v", count, err)
	}
	projects, _ = live.CatalogSnapshot()
	if len(projects) != 0 {
		t.Fatal("project still in live catalog")
	}
	batch, err := prepareProjectSave(projects, []Project{{ID: projectID, Name: "No project", Path: path}}, live.removedProjects)
	if err != nil || len(batch.projects) != 1 || batch.projects[0].ID != projectID {
		t.Fatalf("projectless project rejected by later save: %+v %v", batch, err)
	}
	newTask := sessionFields{"id": json.RawMessage(`"00000000-0000-4000-8000-000000000013"`), "project_id": json.RawMessage(`"` + projectID + `"`)}
	if err := live.Put(newTask); err != nil {
		t.Fatalf("new task rejected after projectless removal: %v", err)
	}
}
