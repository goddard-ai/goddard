package storage

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func pngDataURL(payload []byte) string {
	return "data:image/png;base64," + base64.StdEncoding.EncodeToString(payload)
}

func TestStoreDataURLCompatibility(t *testing.T) {
	store := NewBlobStore(t.TempDir())
	small := pngDataURL(bytes.Repeat([]byte{7}, 8191))
	large := pngDataURL(bytes.Repeat([]byte{7}, 8192))
	for _, value := range []string{
		small, pngDataURL([]byte("hello")), "https://example.com/a.png", "waku-blob:abc",
		"data:image/png,hello", large + "!", strings.Replace(large, ",", ",\n", 1),
	} {
		if got := store.storeDataURL(value); got != value {
			t.Fatal("changed inline or invalid URL")
		}
	}
	for _, size := range []int{8192, 64 * 1024} {
		payload := bytes.Repeat([]byte{7}, size)
		ref := store.storeDataURL(pngDataURL(payload))
		if !strings.HasPrefix(ref, "waku-blob:") || !strings.HasSuffix(ref, ".png") {
			t.Fatalf("expected PNG blob for %d bytes", size)
		}
		data, err := store.Read(ref)
		if err != nil || !bytes.Equal(data, payload) {
			t.Fatalf("stored bytes for size %d: %v", size, err)
		}
	}
	root := t.TempDir()
	if err := os.WriteFile(filepath.Join(root, "blobs"), []byte("block"), 0o600); err != nil {
		t.Fatal(err)
	}
	if got := NewBlobStore(root).storeDataURL(large); got != large {
		t.Fatal("storage failure did not preserve inline data")
	}
}

func TestRepeatedDataURLSharesOneFile(t *testing.T) {
	store := NewBlobStore(t.TempDir())
	url := pngDataURL(bytes.Repeat([]byte{3}, 32*1024))
	first := store.storeDataURL(url)
	if store.storeDataURL(url) != first {
		t.Fatal("same data URL produced different references")
	}
	path, err := store.PathFor(first)
	if err != nil {
		t.Fatal(err)
	}
	entries, err := os.ReadDir(filepath.Dir(path))
	if err != nil || len(entries) != 1 || entries[0].Name() != filepath.Base(path) {
		t.Fatalf("expected just the referenced blob in its shard: %v %v", entries, err)
	}
}

func TestBlobSweepOnlyRemovesUnreferencedBytesBeforeCutoff(t *testing.T) {
	store := NewBlobStore(t.TempDir())
	const size = 16 * 1024
	dropped := store.storeDataURL(pngDataURL(bytes.Repeat([]byte{2}, size)))
	path, err := store.PathFor(dropped)
	if err != nil {
		t.Fatal(err)
	}
	info, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	// Use the filesystem's timestamp so equality is tested even on coarse clocks.
	cutoff := info.ModTime()
	if err := sweepBlobs(store.root, nil, cutoff); err != nil {
		t.Fatal(err)
	}
	if data, err := store.Read(dropped); err != nil || len(data) != size {
		t.Fatalf("blob at cutoff must survive: %v", err)
	}
	kept := store.storeDataURL(pngDataURL(bytes.Repeat([]byte{1}, size)))
	keptPath, err := store.PathFor(kept)
	if err != nil {
		t.Fatal(err)
	}
	old := cutoff.Add(-time.Hour)
	if err := os.Chtimes(keptPath, old, old); err != nil {
		t.Fatal(err)
	}
	if err := sweepBlobs(store.root, map[string]struct{}{kept: {}}, cutoff.Add(time.Nanosecond)); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("expected old unreferenced blob to be removed: %v", err)
	}
	if data, err := store.Read(kept); err != nil || !bytes.Equal(data, bytes.Repeat([]byte{1}, size)) {
		t.Fatalf("referenced blob must survive: %v", err)
	}
}

func TestExternalizeSessionImagesSkipsIncognito(t *testing.T) {
	root := t.TempDir()
	data := "data:image/png;base64," + base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{8}, 8192))
	activity := map[string]any{"id": "00000000-0000-4000-8000-000000000001", "kind": "tool", "title": "work", "complete": true, "image_urls": []string{data}}
	blocks, err := json.Marshal([]any{map[string]any{"after_message": 0, "content": map[string]any{"kind": "activities", "data": []any{activity}}}})
	if err != nil {
		t.Fatal(err)
	}
	session := sessionFields{"incognito": json.RawMessage(`true`), "transcript_blocks": blocks}
	private, err := externalizeSessionImages(session, NewBlobStore(root))
	if err != nil {
		t.Fatal(err)
	}
	if string(private["transcript_blocks"]) != string(blocks) {
		t.Fatal("private transcript changed")
	}
	if _, err := os.Stat(filepath.Join(root, "blobs")); !os.IsNotExist(err) {
		t.Fatalf("private payload touched blob store: %v", err)
	}
	delete(session, "incognito")
	public, err := externalizeSessionImages(session, NewBlobStore(root))
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(public["transcript_blocks"]), data) || !strings.Contains(string(public["transcript_blocks"]), "waku-blob:") {
		t.Fatal("public payload remained inline")
	}
	if string(session["transcript_blocks"]) != string(blocks) {
		t.Fatal("mutated original transcript")
	}
}
