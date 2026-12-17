//go:build darwin

package storage

import (
	"bytes"
	"encoding/json"
	"os/exec"
	"path/filepath"
	"testing"
)

func TestScratchRootIsExcludedFromTimeMachine(t *testing.T) {
	const sessionID = "00000000-0000-4000-8000-000000000011"
	live := NewLiveSessions(nil)
	if err := live.Put(sessionFields{"id": json.RawMessage(`"` + sessionID + `"`)}); err != nil {
		t.Fatal(err)
	}
	root := t.TempDir()
	store := NewScratchStore(root, live)
	if _, _, err := store.Access(sessionID, nil, false); err != nil {
		t.Fatal(err)
	}
	attribute, err := exec.Command("/usr/bin/xattr", "-p", "com.apple.metadata:com_apple_backup_excludeItem", filepath.Join(root, "scratch")).Output()
	if err != nil {
		t.Fatalf("read scratch backup exclusion: %v", err)
	}
	if len(bytes.TrimSpace(attribute)) == 0 {
		t.Fatal("scratch backup-exclusion attribute is empty")
	}
}
