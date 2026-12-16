package storage

import (
	"encoding/json"
	"os"
	"path/filepath"
	"runtime"
	"testing"
)

func TestPlanCleanupKeepsLiveTasksAndSymlinkTargets(t *testing.T) {
	const liveID = "00000000-0000-4000-8000-000000000011"
	const staleID = "00000000-0000-4000-8000-000000000012"
	const linkedID = "00000000-0000-4000-8000-000000000013"
	const linkedParentID = "00000000-0000-4000-8000-000000000014"
	root := t.TempDir()
	live := NewLiveSessions(nil)
	if err := live.Put(sessionFields{"id": json.RawMessage(`"` + liveID + `"`)}); err != nil {
		t.Fatal(err)
	}
	mk := func(path string) {
		t.Helper()
		if err := os.MkdirAll(path, 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(path, "plan.md"), []byte("synthetic"), 0600); err != nil {
			t.Fatal(err)
		}
	}
	for _, id := range []string{liveID, staleID} {
		mk(filepath.Join(root, "plan-delivery", id))
		mk(filepath.Join(root, "agent", id, "approved-plans"))
	}
	external := filepath.Join(t.TempDir(), "external")
	mk(external)
	if runtime.GOOS != "windows" {
		if err := os.Symlink(external, filepath.Join(root, "plan-delivery", linkedID)); err != nil {
			t.Fatal(err)
		}
		if err := os.MkdirAll(filepath.Join(root, "agent", linkedID), 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.Symlink(external, filepath.Join(root, "agent", linkedID, "approved-plans")); err != nil {
			t.Fatal(err)
		}
		if err := os.Symlink(external, filepath.Join(root, "agent", linkedParentID)); err != nil {
			t.Fatal(err)
		}
		if err := os.MkdirAll(filepath.Join(root, "plan-delivery", linkedParentID), 0755); err != nil {
			t.Fatal(err)
		}
	}
	store := NewPlanDeliveryStore(root, live)
	if err := store.Sweep(); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{filepath.Join(root, "plan-delivery", liveID, "plan.md"), filepath.Join(root, "agent", liveID, "approved-plans", "plan.md"), filepath.Join(external, "plan.md")} {
		if _, err := os.Stat(path); err != nil {
			t.Fatalf("retained file lost: %v", err)
		}
	}
	for _, path := range []string{filepath.Join(root, "plan-delivery", staleID), filepath.Join(root, "agent", staleID, "approved-plans")} {
		if _, err := os.Stat(path); !os.IsNotExist(err) {
			t.Fatalf("orphan retained: %v", err)
		}
	}
	if runtime.GOOS != "windows" {
		for _, path := range []string{filepath.Join(root, "plan-delivery", linkedID), filepath.Join(root, "agent", linkedID, "approved-plans"), filepath.Join(root, "agent", linkedParentID)} {
			info, err := os.Lstat(path)
			if err != nil || info.Mode()&os.ModeSymlink == 0 {
				t.Fatalf("symlink modified: %v", err)
			}
		}
	}
	if err := store.Cleanup([]string{"../outside"}); err == nil {
		t.Fatal("invalid task accepted")
	}
	if err := store.Cleanup([]string{liveID}); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(root, "plan-delivery", liveID)); !os.IsNotExist(err) {
		t.Fatalf("target retained: %v", err)
	}
	if _, err := os.Stat(filepath.Join(external, "plan.md")); err != nil {
		t.Fatalf("external file removed: %v", err)
	}
}
