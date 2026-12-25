package backend

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestAgentRenameConsumesGrantAndFencesStaleSaves(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	defer db.Close()
	if _, err := db.Exec(`UPDATE sessions SET agent_rename_allowed=1 WHERE id=?`, fixtureID); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	runtime := &StableRuntimeBackend{Hub: hub, Sessions: live}
	b := &FixtureMetadataBackend{Sessions: live, Hub: hub, Now: func() uint64 { return 42 }, SaveGate: runtime.WithTaskStateSave, Projectless: storage.NewProjectlessStore(filepath.Join(root, "projects")), Blobs: storage.NewBlobStore(root)}
	original, err := live.Get(fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	projects, _ := live.MetadataSnapshot()
	send := func(agent, title string) (json.RawMessage, error) {
		t.Helper()
		raw, _ := json.Marshal(map[string]any{"type": "agentRenameSelf", "title": title})
		return b.Handle(ctx, transport.Request{SessionID: fixtureID, Command: raw}, agent)
	}
	if _, err = send("", "valid"); err == nil {
		t.Fatal("unscoped rename accepted")
	}
	if _, err = send(fixtureID, "  "); err == nil {
		t.Fatal("empty title accepted")
	}
	// A failed write must not consume the single-use authorization.
	if _, err = db.Exec(`CREATE TRIGGER fail_agent_rename BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = send(fixtureID, "New name"); err == nil {
		t.Fatal("failed persistence accepted")
	}
	if _, err = db.Exec(`DROP TRIGGER fail_agent_rename`); err != nil {
		t.Fatal(err)
	}
	var wins atomic.Int32
	var wg sync.WaitGroup
	for range 8 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if _, err := send(fixtureID, "  New name  "); err == nil {
				wins.Add(1)
			}
		}()
	}
	wg.Wait()
	if wins.Load() != 1 {
		t.Fatalf("grant used %d times", wins.Load())
	}
	saved, err := live.Get(fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	var title string
	var allowed bool
	_ = json.Unmarshal(saved["title"], &title)
	_ = json.Unmarshal(saved["agent_rename_allowed"], &allowed)
	if title != "New name" || allowed {
		t.Fatalf("saved metadata: %s allowed=%v", title, allowed)
	}
	// A later stale desktop snapshot cannot restore the consumed authorization.
	original["updated_at"] = json.RawMessage(`999`)
	command, _ := json.Marshal(map[string]any{"type": "saveTaskState", "projects": projects, "liveSessionIds": []string{fixtureID}, "sessions": []any{original}})
	if _, err = b.Handle(ctx, transport.Request{Command: command}, ""); err != nil {
		t.Fatalf("stale save: %v", err)
	}
	saved, err = live.Get(fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	_ = json.Unmarshal(saved["title"], &title)
	_ = json.Unmarshal(saved["agent_rename_allowed"], &allowed)
	if title != "New name" || allowed {
		t.Fatalf("stale save restored grant: title=%s allowed=%v", title, allowed)
	}
	if _, err = send(fixtureID, "another"); err == nil || !strings.Contains(err.Error(), "approval") {
		t.Fatalf("second rename: %v", err)
	}
	var diskTitle string
	var diskAllowed int
	if err = db.QueryRow(`SELECT title,agent_rename_allowed FROM sessions WHERE id=?`, fixtureID).Scan(&diskTitle, &diskAllowed); err != nil || diskTitle != "New name" || diskAllowed != 0 {
		t.Fatalf("disk %q %d %v", diskTitle, diskAllowed, err)
	}
}

func TestAgentRenameUnchangedTitleStillConsumesGrant(t *testing.T) {
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	if _, err := db.Exec(`UPDATE sessions SET agent_rename_allowed=1 WHERE id=?`, fixtureID); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	b := &FixtureMetadataBackend{Sessions: live, Now: func() uint64 { return 100 }}
	command := json.RawMessage(`{"type":"agentRenameSelf","title":"  Task  "}`)
	if _, err = b.Handle(ctx, transport.Request{SessionID: "00000000-0000-4000-8000-000000000099", Command: command}, fixtureID); err != nil {
		t.Fatal(err)
	}
	var title string
	var allowed, updated, revision int64
	if err = db.QueryRow(`SELECT title,agent_rename_allowed,updated_at,metadata_revision FROM sessions WHERE id=?`, fixtureID).Scan(&title, &allowed, &updated, &revision); err != nil {
		t.Fatal(err)
	}
	if title != "Task" || allowed != 0 || updated != 2 || revision < 1 {
		t.Fatalf("unchanged rename: %q %d %d %d", title, allowed, updated, revision)
	}
	if _, err = b.Handle(ctx, transport.Request{Command: command}, fixtureID); err == nil {
		t.Fatal("unchanged title did not consume grant")
	}
}

func TestAgentRenameRejectsManagedOrUnknownCaller(t *testing.T) {
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	if _, err := db.Exec(`UPDATE sessions SET agent_rename_allowed=1 WHERE id=?`, fixtureID); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	row, err := live.Get(fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	row["boss_managed"] = json.RawMessage(`true`)
	if err = live.Put(row); err != nil {
		t.Fatal(err)
	}
	b := &FixtureMetadataBackend{Sessions: live}
	req := transport.Request{SessionID: fixtureID, Command: json.RawMessage(`{"type":"agentRenameSelf","title":"new"}`)}
	if _, err = b.Handle(ctx, req, fixtureID); err == nil || !strings.Contains(err.Error(), "Boss") {
		t.Fatalf("managed rename: %v", err)
	}
	if _, err = b.Handle(ctx, req, "00000000-0000-4000-8000-000000000099"); err == nil {
		t.Fatal("unknown task renamed")
	}
	var title string
	var grant int
	if err = db.QueryRow(`SELECT title,agent_rename_allowed FROM sessions WHERE id=?`, fixtureID).Scan(&title, &grant); err != nil || title != "Task" || grant != 1 {
		t.Fatalf("managed rename changed disk: %q %d %v", title, grant, err)
	}
}
