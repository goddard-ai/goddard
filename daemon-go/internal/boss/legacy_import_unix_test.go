//go:build darwin || linux

package boss

import (
	"bytes"
	"context"
	"crypto/sha256"
	"fmt"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/db/migrations"
)

func TestImportLegacyRosterKeepsRetiredHistory(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	db, err := owner.OpenApplicationDatabase(ctx, migrations.Files)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	lease, err := gate.TryObserve()
	if err != nil {
		t.Fatal(err)
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	const retiredID = "00000000-0000-4000-8000-000000000002"
	history := []byte(`[{"sessionId":"` + retiredID + `","state":"expired"}]`)
	manifest := []byte(fmt.Sprintf(`{"identity":{"id":"00000000-0000-4000-8000-000000000001"},"revision":7,"employees":[],"retiredHistory":{"slot":1,"digest":"%x"}}`, sha256.Sum256(history)))
	manifestPath := filepath.Join(root, "boss.json")
	historyPath := filepath.Join(root, "retired-employees-1.json")
	if err := os.WriteFile(manifestPath, manifest, 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(historyPath, []byte("[]"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := lease.ImportLegacyRoster(ctx, conn, root); err == nil {
		t.Fatal("import accepted mismatched history")
	}
	if raw, _, err := ReadSnapshot(ctx, db); err != nil || len(raw) != 0 {
		t.Fatalf("failed import left a roster: %s, %v", raw, err)
	}
	if err := os.WriteFile(historyPath, history, 0600); err != nil {
		t.Fatal(err)
	}
	if err := lease.ImportLegacyRoster(ctx, conn, root); err != nil {
		t.Fatal(err)
	}
	raw, rev, err := ReadSnapshot(ctx, db)
	if err != nil || !bytes.Contains(raw, []byte(retiredID)) || bytes.Contains(raw, []byte("retiredHistory")) {
		t.Fatalf("unexpected imported roster: %s, %v", raw, err)
	}
	for path, want := range map[string][]byte{manifestPath: manifest, historyPath: history} {
		if got, err := os.ReadFile(path); err != nil || !bytes.Equal(got, want) {
			t.Fatalf("import changed %s: %v", path, err)
		}
	}
	if err := lease.ImportLegacyRoster(ctx, conn, root); err != nil {
		t.Fatal(err)
	}
	if _, got, err := ReadSnapshot(ctx, db); err != nil || got != rev {
		t.Fatalf("repeat import changed revision: got %d, want %d, err=%v", got, rev, err)
	}
}
