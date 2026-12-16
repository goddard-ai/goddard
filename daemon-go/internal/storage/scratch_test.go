package storage

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func TestScratchOwnershipValidationAndRemoval(t *testing.T) {
	const root = "00000000-0000-4000-8000-000000000011"
	const child = "00000000-0000-4000-8000-000000000012"
	const sibling = "00000000-0000-4000-8000-000000000013"
	live := NewLiveSessions(nil)
	put := func(id, parent, archived string) {
		t.Helper()
		row := sessionFields{"id": json.RawMessage(`"` + id + `"`)}
		if parent != "" {
			row["side_chat_of"] = json.RawMessage(`"` + parent + `"`)
		}
		if archived != "" {
			row["archived_at"] = json.RawMessage(archived)
		}
		if err := live.Put(row); err != nil {
			t.Fatal(err)
		}
	}
	put(root, "", "")
	put(child, root, "")
	put(sibling, "", "")
	dir := t.TempDir()
	store := NewScratchStore(dir, live)
	name := "fixtures"
	path, entries, err := store.Access(child, &name, false)
	if err != nil || len(entries) != 0 || path != filepath.Join(dir, "scratch", root, name) {
		t.Fatalf("child pool: %s %v %v", path, entries, err)
	}
	pool, entries, err := store.Access(root, nil, true)
	if err != nil || pool != filepath.Dir(path) || len(entries) != 1 || entries[0].Name != name {
		t.Fatalf("list: %s %+v %v", pool, entries, err)
	}
	for _, bad := range []string{"", ".", "..", "../escape", "a/b", "a b", strings.Repeat("a", 65), "é"} {
		if _, _, err := store.Access(root, &bad, false); err == nil {
			t.Fatalf("accepted %q", bad)
		}
	}
	for i := 1; i < 64; i++ {
		n := fmt.Sprintf("item-%02d", i)
		if _, _, err := store.Access(root, &n, false); err != nil {
			t.Fatal(err)
		}
	}
	full := "overflow"
	if _, _, err := store.Access(root, &full, false); err == nil {
		t.Fatal("allowed extra scratch directory")
	}
	if _, _, err := store.Access(root, &name, false); err != nil {
		t.Fatalf("existing entry in full pool: %v", err)
	}
	sibPath, _, err := store.Access(sibling, nil, false)
	if err != nil {
		t.Fatal(err)
	}
	if err := store.Drop([]string{root}); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(pool); !os.IsNotExist(err) {
		t.Fatalf("pool retained: %v", err)
	}
	if _, err := os.Stat(sibPath); err != nil {
		t.Fatalf("sibling removed: %v", err)
	}
	put(root, "", "1")
	if _, _, err := store.Access(child, nil, false); err == nil {
		t.Fatal("archived root accepted")
	}
	put(root, child, "")
	if _, _, err := store.Access(child, nil, false); err == nil {
		t.Fatal("cyclic ownership accepted")
	}
	if _, _, err := store.Access("00000000-0000-4000-8000-000000000099", nil, false); err == nil {
		t.Fatal("unknown task accepted")
	}
}

func TestScratchReclaimUsesLiveOwnerAndDoesNotFollowLinks(t *testing.T) {
	const owner = "00000000-0000-4000-8000-000000000021"
	const side = "00000000-0000-4000-8000-000000000022"
	live := NewLiveSessions(nil)
	if err := live.Put(sessionFields{"id": json.RawMessage(`"` + owner + `"`)}); err != nil {
		t.Fatal(err)
	}
	if err := live.Put(sessionFields{"id": json.RawMessage(`"` + side + `"`), "side_chat_of": json.RawMessage(`"` + owner + `"`)}); err != nil {
		t.Fatal(err)
	}
	root := t.TempDir()
	store := NewScratchStore(root, live)
	pool, _, err := store.Access(owner, nil, false)
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(pool, "data"), []byte("payload"), 0600); err != nil {
		t.Fatal(err)
	}
	external := filepath.Join(t.TempDir(), "outside")
	if err = os.MkdirAll(external, 0755); err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(external, "keep"), []byte("owned elsewhere"), 0600); err != nil {
		t.Fatal(err)
	}
	if runtime.GOOS != "windows" {
		if err = os.Symlink(external, filepath.Join(pool, "link")); err != nil {
			t.Fatal(err)
		}
	}
	path, size := store.Inspect(side)
	if path != pool || size < 7 {
		t.Fatalf("inspection: %s %d", path, size)
	}
	reclaimed, failures := store.Reclaim(side)
	if reclaimed != size || len(failures) != 0 {
		t.Fatalf("reclaim: %d %+v", reclaimed, failures)
	}
	if _, err = os.Stat(pool); !os.IsNotExist(err) {
		t.Fatalf("pool still exists: %v", err)
	}
	if _, err = os.Stat(filepath.Join(external, "keep")); err != nil {
		t.Fatalf("external file removed: %v", err)
	}
	if err = os.MkdirAll(pool, 0755); err != nil {
		t.Fatal(err)
	}
	if err = live.Put(sessionFields{"id": json.RawMessage(`"` + owner + `"`), "archived_at": json.RawMessage(`1`)}); err != nil {
		t.Fatal(err)
	}
	if path, size = store.Inspect(side); path != "" || size != 0 {
		t.Fatalf("archived pool offered: %s %d", path, size)
	}
	if reclaimed, failures = store.Reclaim(side); reclaimed != 0 || len(failures) != 0 {
		t.Fatalf("archived pool reclaimed: %d %+v", reclaimed, failures)
	}
	if _, err = os.Stat(pool); err != nil {
		t.Fatalf("archived pool touched: %v", err)
	}
}
