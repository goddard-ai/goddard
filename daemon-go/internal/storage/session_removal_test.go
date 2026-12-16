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
	stalePut := make(chan error, 1)
	go func() { stalePut <- live.Put(plan.snapshots[0]) }()
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	if err = <-done; err != nil {
		t.Fatal(err)
	}
	if err = <-stalePut; !errors.Is(err, ErrSessionRemoved) {
		t.Fatalf("concurrent stale snapshot revived task: %v", err)
	}
	for i, id := range ids {
		var n int
		if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id=?`, id).Scan(&n); err != nil || (n == 1) != (i == 3) {
			t.Fatalf("row %s: %d %v", id, n, err)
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
