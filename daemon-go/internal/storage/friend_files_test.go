package storage

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"testing"
)

func TestFriendFileIsolation(t *testing.T) {
	ctx := t.Context()
	root := t.TempDir()
	dir := filepath.Join(root, "share")
	path := filepath.Join(dir, "transfers", "delivery", "sample.txt")
	if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("sample"), 0600); err != nil {
		t.Fatal(err)
	}
	db, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	id, err := live.ReceiveFriendFile(ctx, dir, "example", "Example", "Documents", path, nil, 6)
	if err != nil {
		t.Fatal(err)
	}
	live, err = LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	original, col, err := live.BeginSessionUpdate(ctx, id)
	if err != nil {
		t.Fatal(err)
	}
	if !metadataBool(original, "quarantined") || metadataString(original, "environment") != "sandbox" || metadataString(original, "runtime_mode") != "fullAccess" {
		t.Fatal("isolation lost on restart")
	}
	opts := StableAdmissionOptions{Provider: "codex", Mode: "fullAccess", CWD: dir, Binary: "codex"}
	if _, err = stableLaunchPayload(opts, original, col); err == nil {
		t.Fatal("quarantined session launched on host")
	}
	incoming := cloneSession(original)
	delete(incoming, "quarantined")
	delete(incoming, "environment")
	merged, ok, err := mergeExistingSessionSave(original, incoming, sessionSaveContext{})
	if err != nil || !ok {
		t.Fatalf("trust save: %v", err)
	}
	if metadataBool(merged, "quarantined") || metadataString(merged, "environment") != "sandbox" {
		t.Fatal("trust must retain sandbox")
	}
	if _, err = stableLaunchPayload(opts, merged, col); err == nil {
		t.Fatal("trusted transfer escaped sandbox")
	}
	var messages []struct {
		Notice struct {
			Type, Path string
			Size       uint64 `json:"sizeBytes"`
		}
	}
	if json.Unmarshal(merged["messages"], &messages) != nil || len(messages) != 1 || messages[0].Notice.Type != "transferReceived" || messages[0].Notice.Size != 6 || messages[0].Notice.Path != path {
		t.Fatal("receipt not preserved")
	}
}

func TestFriendManifest(t *testing.T) {
	dir := t.TempDir()
	for i := range 68 {
		if err := os.WriteFile(filepath.Join(dir, fmt.Sprintf("file%d", i)), nil, 0600); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.Mkdir(filepath.Join(dir, "Z"), 0700); err != nil {
		t.Fatal(err)
	}
	notice, err := transferNotice(dir, "Alex", 123)
	if err != nil {
		t.Fatal(err)
	}
	list := notice["entries"].([]transferEntry)
	if notice["entryCount"] != 69 || len(list) != 64 || list[0].Name != "Z" || !list[0].IsDir {
		t.Fatal("bad manifest order or truncation")
	}
}
