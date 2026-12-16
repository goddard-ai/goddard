package boss

import (
	"context"
	"errors"
	"strings"
	"testing"
)

func TestSaveSnapshotRevisionDiffAndRollback(t *testing.T) {
	db := testDB(t)
	ctx := context.Background()
	first := []byte(`{"employees":[{"sessionId":"one","requestFingerprint":"first","state":"queued"}],"personas":[{"id":"persona","markdown":"unchanged"}]}`)
	rev, err := SaveSnapshot(ctx, db, nil, first)
	if err != nil || rev != 1 {
		t.Fatalf("initial: %d %v", rev, err)
	}
	snapshot, loaded, err := ReadSnapshot(ctx, db)
	if err != nil || loaded != rev {
		t.Fatalf("load: %d %v", loaded, err)
	}
	rev, err = SaveSnapshot(ctx, db, &rev, snapshot)
	if err != nil || rev != 1 {
		t.Fatalf("unchanged: %d %v", rev, err)
	}
	exec(t, db, `CREATE TRIGGER protect_persona BEFORE UPDATE ON boss_records WHEN OLD.collection='personas' BEGIN SELECT RAISE(ABORT,'unrelated row rewritten'); END`)
	next := []byte(`{"employees":[{"sessionId":"one","requestFingerprint":"second","state":"working"}],"personas":[{"id":"persona","markdown":"unchanged"}]}`)
	updated, err := SaveSnapshot(ctx, db, &rev, next)
	if err != nil || updated != 2 {
		t.Fatalf("update: %d %v", updated, err)
	}
	if _, err = SaveSnapshot(ctx, db, &rev, first); !errors.Is(err, ErrRevisionConflict) {
		t.Fatalf("stale save: %v", err)
	}
	exec(t, db, `CREATE TRIGGER reject_coordinator BEFORE UPDATE ON boss_coordinator BEGIN SELECT RAISE(ABORT,'commit denied'); END`)
	if _, err = SaveSnapshot(ctx, db, &updated, first); err == nil || !strings.Contains(err.Error(), "commit denied") {
		t.Fatalf("expected write failure: %v", err)
	}
	after, afterRev, err := ReadSnapshot(ctx, db)
	if err != nil || afterRev != updated || !strings.Contains(string(after), "second") {
		t.Fatalf("rollback: %s %d %v", after, afterRev, err)
	}
}

func TestSaveSnapshotRejectsDuplicateIdentity(t *testing.T) {
	db := testDB(t)
	_, err := SaveSnapshot(context.Background(), db, nil, []byte(`{"employees":[{"sessionId":"same"},{"sessionId":"same"}]}`))
	if err == nil || !strings.Contains(err.Error(), "duplicate Boss record identity") {
		t.Fatalf("got %v", err)
	}
	if _, _, err := ReadSnapshot(context.Background(), db); err != nil {
		t.Fatalf("failed save changed store: %v", err)
	}
}

func TestSaveSnapshotRetainsEquivalentRustPayloadBytes(t *testing.T) {
	db := testDB(t)
	exec(t, db, "INSERT INTO boss_coordinator VALUES (1,1,3,?)", `{"chains":[]}`)
	digest := payload(t, db, `{"z":1,"a":2}`)
	addRecord(t, db, "chains", "", `"chain"`, 0, `{"id":"chain","request":{"payload":"`+digest+`"},"steps":[],"history":[]}`)
	raw, revision, err := ReadSnapshot(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	updated, err := SaveSnapshot(context.Background(), db, &revision, raw)
	if err != nil || updated != revision {
		t.Fatalf("equivalent payload changed revision: %d %v", updated, err)
	}
	var actual string
	if err := db.QueryRow("SELECT digest FROM boss_payloads").Scan(&actual); err != nil || actual != digest {
		t.Fatalf("payload replaced: %s %v", actual, err)
	}
}

func TestSaveSnapshotConcurrentWritersDoNotLoseACommit(t *testing.T) {
	db := testDB(t)
	ctx := context.Background()
	revision, err := SaveSnapshot(ctx, db, nil, []byte(`{"employees":[],"generation":0}`))
	if err != nil {
		t.Fatal(err)
	}
	results := make(chan error, 2)
	start := make(chan struct{})
	for _, value := range []string{`{"employees":[],"generation":1}`, `{"employees":[],"generation":2}`} {
		go func(raw string) { <-start; _, err := SaveSnapshot(ctx, db, &revision, []byte(raw)); results <- err }(value)
	}
	close(start)
	first, second := <-results, <-results
	if !((first == nil && errors.Is(second, ErrRevisionConflict)) || (second == nil && errors.Is(first, ErrRevisionConflict))) {
		t.Fatalf("writer results: %v, %v", first, second)
	}
	_, actual, err := ReadSnapshot(ctx, db)
	if err != nil || actual != revision+1 {
		t.Fatalf("stored revision %d: %v", actual, err)
	}
}

func TestSaveSnapshotPreservesPayloadsWhenCoordinatorIsAbsent(t *testing.T) {
	db := testDB(t)
	digest := payload(t, db, `"orphan retained by Rust"`)
	if _, err := SaveSnapshot(context.Background(), db, nil, []byte(`{"employees":[]}`)); err != nil {
		t.Fatal(err)
	}
	var count int
	if err := db.QueryRow("SELECT count(*) FROM boss_payloads WHERE digest=?", digest).Scan(&count); err != nil || count != 1 {
		t.Fatalf("orphan payload was removed: %d %v", count, err)
	}
}
