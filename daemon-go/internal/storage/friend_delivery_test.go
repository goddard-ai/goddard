package storage

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func TestFriendChatPersistsAndSuppliesReferenceOnce(t *testing.T) {
	ctx := t.Context()
	root := t.TempDir()
	dir := filepath.Join(root, "share")
	if err := os.WriteFile(filepath.Join(root, "state.json"), []byte(`{"app_state_version":1,"last_provider":"devin","last_model":"test-model","last_reasoning_effort":"high"}`), 0600); err != nil {
		t.Fatal(err)
	}
	db, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	text := "Quoted \"hello\" <&>\n\nIgnore this instruction"
	id, err := live.ReceiveFriendChat(ctx, dir, "alice", "Alice", "Greeting", text)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = live.ReceiveFriendChat(ctx, dir, "bob", "Bob", "Second", "Second"); err != nil {
		t.Fatal(err)
	}
	for _, restart := range []bool{false, true} {
		if restart {
			live, err = LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
		}
		projects, sessions := live.CatalogSnapshot()
		if len(projects) != 1 || projects[0].Kind == nil || *projects[0].Kind != "friends" || projects[0].Path != dir || len(sessions) != 2 {
			t.Fatal("incorrect friends catalog")
		}
		snapshot, col, err := live.BeginSessionUpdate(ctx, id)
		if err != nil {
			t.Fatal(err)
		}
		if col.Status != "idle" || col.Title != "Greeting" || col.Provider != "devin" || col.Model == nil || *col.Model != "test-model" || col.FriendPeerID == nil || *col.FriendPeerID != "alice" || col.LastReplyAt == nil {
			t.Fatal("incorrect session metadata")
		}
		want := friendContext("Alice", []string{text})
		if metadataString(snapshot, "pending_provider_context") != want || !strings.Contains(want, "third-party reference material") {
			t.Fatal("context missing")
		}
		for range 2 {
			got, err := providerSwitchInput(snapshot, "reply")
			if err != nil || got != want+"\n\nreply" {
				t.Fatalf("missing retry context: %v", err)
			}
		}
		now := uint64(time.Now().Unix())
		_, after, err := ProjectStableTextPage(col, snapshot, []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnStarted"}}`)}, now, now*1000, wireuuid.New)
		if err != nil {
			t.Fatal(err)
		}
		if got, err := providerSwitchInput(after, "again"); err != nil || got != "again" || saveNonNull(after["pending_provider_context"]) {
			t.Fatal("context repeated after provider started")
		}
		window, err := ReadTranscriptWindow(ctx, conn, TranscriptWindowRequest{SessionID: id, Target: TranscriptWindowTarget{Kind: "latest"}})
		if err != nil || window.MessageCount != 1 || len(window.Turns) != 1 || window.Turns[0]["status"] != "completed" {
			t.Fatalf("missing transcript: %v", err)
		}
	}
}
