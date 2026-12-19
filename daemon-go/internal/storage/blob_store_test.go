package storage

import (
	"bytes"
	"os"
	"path/filepath"
	"sync"
	"testing"
	"time"
)

func TestBlobStoreConcurrentWritesAndLease(t *testing.T) {
	store := NewBlobStore(t.TempDir())
	payload := bytes.Repeat([]byte("fixture payload"), 8192)
	const count = 12
	refs := make(chan string, count)
	errs := make(chan error, count)
	var ready, wg sync.WaitGroup
	ready.Add(count)
	start := make(chan struct{})
	for i := 0; i < count; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			ready.Done()
			<-start
			ref, _, err := store.Store("image/png", payload)
			refs <- ref
			errs <- err
		}()
	}
	ready.Wait()
	close(start)
	wg.Wait()
	close(refs)
	close(errs)
	for err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
	first := ""
	for ref := range refs {
		if first == "" {
			first = ref
		}
		if ref != first {
			t.Fatalf("different references %q %q", first, ref)
		}
	}
	got, err := store.Read(first)
	if err != nil || !bytes.Equal(got, payload) {
		t.Fatalf("stored payload differs: %v", err)
	}
	path, err := store.PathFor(first)
	if err != nil {
		t.Fatal(err)
	}
	old := time.Now().Add(-24 * time.Hour)
	if err = os.Chtimes(path, old, old); err != nil {
		t.Fatal(err)
	}
	if _, _, err = store.Store("image/png", payload); err != nil {
		t.Fatal(err)
	}
	info, err := os.Stat(path)
	if err != nil || !info.ModTime().After(old.Add(time.Hour)) {
		t.Fatalf("blob lease not refreshed: %v", err)
	}
	entries, err := os.ReadDir(filepath.Dir(path))
	if err != nil {
		t.Fatal(err)
	}
	if len(entries) != 1 {
		t.Fatalf("staging files left behind: %d", len(entries))
	}
}

func TestBlobStoreRejectsInvalidReferences(t *testing.T) {
	store := NewBlobStore(t.TempDir())
	for _, ref := range []string{
		"", "waku-blob:", "waku-blob:a", "waku-blob:../x", "waku-blob:aa/x",
		"waku-blob:../../etc/passwd", "data:image/png;base64,AAAA", "other:abcdef", "waku-blob:😀abc",
	} {
		if _, err := store.PathFor(ref); err == nil {
			t.Fatalf("accepted %q", ref)
		}
	}
}
