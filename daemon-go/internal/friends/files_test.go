package friends

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestFileLinkCollisionAndNickname(t *testing.T) {
	dir := t.TempDir()
	dest := t.TempDir()
	if err := os.WriteFile(filepath.Join(dest, "sample"), nil, 0600); err != nil {
		t.Fatal(err)
	}
	existing := filepath.Join(dir, "A-Title")
	if err := os.WriteFile(existing, []byte("existing"), 0600); err != nil {
		t.Fatal(err)
	}
	item := transfer{ID: "abcd-1", Direction: "incoming", Status: "done", Title: "Title", FileName: "sample", DestDir: dest}
	syncTransferLink(dir, "A", item)
	if target, err := os.Readlink(existing + "-abcd"); err != nil || target != filepath.Join(dest, "sample") {
		t.Fatal("missing fallback link", err)
	}
	syncTransferLink(dir, "..Alias", item)
	if target, err := os.Readlink(filepath.Join(dir, "Alias-Title")); err != nil || target != filepath.Join(dest, "sample") {
		t.Fatal("missing renamed link", err)
	}
	if _, err := os.Lstat(existing + "-abcd"); !os.IsNotExist(err) {
		t.Fatal("old alias retained")
	}
	if data, err := os.ReadFile(existing); err != nil || string(data) != "existing" {
		t.Fatal("ordinary file overwritten")
	}
	for _, name := range []string{"../../../example", "..", " .", "a/b", "test\x00file", strings.Repeat("界", 100)} {
		clean := linkComponent(name, "files")
		if clean == "" || strings.HasPrefix(clean, ".") || filepath.Base(clean) != clean || len([]rune(clean)) > 60 || strings.ContainsRune(clean, 0) {
			t.Fatal("invalid component")
		}
	}
}

func TestTransferCancellationRejectsLateReceipt(t *testing.T) {
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "friends.json"), []byte(`{"friends":{"a":{"name":"A","node_id":"a"},"b":{"name":"B","node_id":"b"}},"requests":[]}`), 0600); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	s := &Store{Dir: dir, transfers: []transfer{{ID: "1", PeerID: "a", Direction: "outgoing", ticket: "ticket", Status: "transferring", stop: cancel}}}
	n := NewNetwork(t.Context(), s, "")
	defer n.Close()
	n.receiveDone("b", "ticket")
	if s.transfers[0].Status != "transferring" {
		t.Fatal("other friend completed transfer")
	}
	if err := s.CancelTransfer("1"); err != nil || ctx.Err() == nil {
		t.Fatal("transfer still running")
	}
	n.receiveDone("a", "ticket")
	if s.transfers[0].Status != "cancelled" {
		t.Fatal("late receipt undid cancellation")
	}
}
