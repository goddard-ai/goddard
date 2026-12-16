package storage

import (
	"encoding/json"
	"os"
	"path/filepath"
	"runtime"
	"testing"
)

func TestScratchSweepRetainsLiveOwnersAndRestoredTasks(t *testing.T) {
	const liveID = "00000000-0000-4000-8000-000000000011"
	const archiveID = "00000000-0000-4000-8000-000000000012"
	const sideID = "00000000-0000-4000-8000-000000000013"
	const orphanID = "00000000-0000-4000-8000-000000000014"
	const sharedID = "00000000-0000-4000-8000-000000000015"
	const sharedChild = "00000000-0000-4000-8000-000000000016"
	const stage = "00000000000040008000000000000017"
	live := NewLiveSessions(nil)
	put := func(id, parent string, archived bool) {
		t.Helper()
		row := sessionFields{"id": json.RawMessage(`"` + id + `"`)}
		if parent != "" {
			row["side_chat_of"] = json.RawMessage(`"` + parent + `"`)
		}
		if archived {
			row["archived_at"] = json.RawMessage(`1`)
		}
		if err := live.Put(row); err != nil {
			t.Fatal(err)
		}
	}
	put(liveID, "", false)
	put(sideID, liveID, false)
	put(archiveID, "", true)
	put(sharedID, "", true)
	put(sharedChild, sharedID, false)
	root := t.TempDir()
	scratch := filepath.Join(root, "scratch")
	if err := os.MkdirAll(scratch, 0755); err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{liveID, archiveID, orphanID, sharedID, stage, "unrecognized"} {
		if err := os.MkdirAll(filepath.Join(scratch, name), 0755); err != nil {
			t.Fatal(err)
		}
	}
	if runtime.GOOS != "windows" {
		target := filepath.Join(t.TempDir(), "outside")
		if err := os.MkdirAll(target, 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.Symlink(target, filepath.Join(scratch, "00000000-0000-4000-8000-000000000018")); err != nil {
			t.Fatal(err)
		}
	}
	store := NewScratchStore(root, live)
	store.sweep()
	for _, name := range []string{liveID, sharedID, "unrecognized"} {
		if _, err := os.Stat(filepath.Join(scratch, name)); err != nil {
			t.Fatalf("live or unrelated pool %s removed: %v", name, err)
		}
	}
	for _, name := range []string{archiveID, orphanID, stage} {
		if _, err := os.Stat(filepath.Join(scratch, name)); !os.IsNotExist(err) {
			t.Fatalf("orphan %s retained: %v", name, err)
		}
	}
	if runtime.GOOS != "windows" {
		if info, err := os.Lstat(filepath.Join(scratch, "00000000-0000-4000-8000-000000000018")); err != nil || info.Mode()&os.ModeSymlink == 0 {
			t.Fatalf("symlink removed: %v", err)
		}
	}
	// A candidate restored after the initial scan is rechecked under the lock.
	restored := filepath.Join(scratch, archiveID)
	if err := os.MkdirAll(restored, 0755); err != nil {
		t.Fatal(err)
	}
	put(archiveID, "", false)
	if err := store.retirePool(archiveID, restored); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(restored); err != nil {
		t.Fatalf("restored pool lost: %v", err)
	}
}
