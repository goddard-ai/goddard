package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"
)

func TestFixtureTaskStateSaveRejectsBossAndFencesStableLinks(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	store := NewProjectlessStore(filepath.Join(t.TempDir(), ".goddard", "projects"))
	boss := sessionSaveFields(`{"id":"00000000-0000-4000-8000-000000000001","boss_managed":true}`)
	if _, err := live.PrepareFixtureTaskStateSave(ctx, &SessionSaveInput{Sessions: []map[string]json.RawMessage{boss}}, false, nil, store, NewBlobStore(t.TempDir()), 1); err == nil {
		t.Fatal("accepted Boss-managed session")
	}
	link := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Status: "active"}
	if err := SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	plan, err := live.PrepareFixtureTaskStateSave(ctx, &SessionSaveInput{}, false, nil, store, NewBlobStore(t.TempDir()), 1)
	if err != nil {
		t.Fatal(err)
	}
	link.SessionID = "00000000-0000-4000-8000-000000000004"
	if err := SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	if _, err := live.CommitFixtureTaskStateSave(ctx, plan); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("stable link change was not fenced: %v", err)
	}
}
