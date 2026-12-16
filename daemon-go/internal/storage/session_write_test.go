package storage

import (
	"context"
	"path/filepath"
	"testing"
)

func TestSessionColumnBatchFencesStaleHistoryAndMetadata(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	db, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	id := "00000000-0000-4000-8000-000000000001"
	project := "00000000-0000-4000-8000-000000000002"
	title := "first auto"
	activity := `{"at":20,"landed":true}`
	landed := uint64(12)
	base := SessionColumns{ID: id, ProjectID: project, Title: "current", AutoTitle: &title, Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 10, MetadataRevision: 5, HistoryGeneration: 2, WorkActivity: &activity, LandedAt: &landed, BossManaged: true}
	initial, err := PrepareSessionColumnBatch([]SessionColumnWrite{{Columns: base, DetailLoaded: false}}, true)
	if err != nil {
		t.Fatal(err)
	}
	title = "mutated outside batch"
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	ids, err := initial.Write(ctx, conn)
	if err != nil || len(ids) != 1 {
		t.Fatalf("initial: %v %v", ids, err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	stale := base
	stale.Title = "stale"
	stale.AutoTitle = nil
	stale.MetadataRevision = 4
	stale.UpdatedAt = 11
	stale.LandedAt = nil
	oldActivity := `{"at":10,"landed":false}`
	stale.WorkActivity = &oldActivity
	batch, err := PrepareSessionColumnBatch([]SessionColumnWrite{{Columns: stale, DetailLoaded: true}}, false)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if _, err = batch.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	var gotTitle, gotAuto, gotActivity string
	var gotLanded, updated, revision int64
	if err = conn.QueryRowContext(ctx, "SELECT title,auto_title,work_activity,landed_at,updated_at,metadata_revision FROM sessions WHERE id=?", id).Scan(&gotTitle, &gotAuto, &gotActivity, &gotLanded, &updated, &revision); err != nil {
		t.Fatal(err)
	}
	if gotTitle != "current" || gotAuto != "first auto" || gotActivity != activity || gotLanded != 12 || updated != 11 || revision != 5 {
		t.Fatalf("stale metadata overwrote newer values: %q %q %s %d %d %d", gotTitle, gotAuto, gotActivity, gotLanded, updated, revision)
	}
	stale.HistoryGeneration = 1
	stale.UpdatedAt = 99
	old, _ := PrepareSessionColumnBatch([]SessionColumnWrite{{Columns: stale, DetailLoaded: true}}, false)
	forward := stale
	forward.HistoryGeneration = 3
	skeleton, _ := PrepareSessionColumnBatch([]SessionColumnWrite{{Columns: forward, DetailLoaded: false}}, false)
	missing := base
	missing.ID = "00000000-0000-4000-8000-000000000003"
	scoped, _ := PrepareSessionColumnBatch([]SessionColumnWrite{{Columns: missing, DetailLoaded: true}}, false)
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	for _, b := range []*SessionColumnBatch{old, skeleton, scoped} {
		ids, err := b.Write(ctx, conn)
		if err != nil || len(ids) != 0 {
			t.Fatalf("stale/scoped batch wrote %v: %v", ids, err)
		}
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	forwardLoaded, _ := PrepareSessionColumnBatch([]SessionColumnWrite{{Columns: forward, DetailLoaded: true}}, false)
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if _, err = forwardLoaded.Write(ctx, conn); err == nil {
		t.Fatal("column-only batch advanced transcript history")
	}
	if _, err = conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, "SELECT updated_at FROM sessions WHERE id=?", id).Scan(&updated); err != nil || updated != 11 {
		t.Fatalf("stale history overwrote session: %d %v", updated, err)
	}
}
