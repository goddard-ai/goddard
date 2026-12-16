package storage

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestStoreDataURLCompatibility(t *testing.T) {
	store := NewBlobStore(t.TempDir())
	makeURL := func(n int) string {
		return "data:image/png;base64," + base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{7}, n))
	}
	small, large := makeURL(8191), makeURL(8192)
	for _, value := range []string{small, "https://example.invalid/a", "waku-blob:abc", "data:image/png,hello", large + "!", strings.Replace(large, ",", ",\n", 1)} {
		if got := store.storeDataURL(value); got != value {
			t.Fatal("changed inline or invalid URL")
		}
	}
	ref := store.storeDataURL(large)
	if !strings.HasPrefix(ref, "waku-blob:") {
		t.Fatal("threshold payload remained inline")
	}
	data, err := store.Read(ref)
	if err != nil || !bytes.Equal(data, bytes.Repeat([]byte{7}, 8192)) {
		t.Fatalf("stored bytes: %v", err)
	}
	root := t.TempDir()
	if err := os.WriteFile(filepath.Join(root, "blobs"), []byte("block"), 0o600); err != nil {
		t.Fatal(err)
	}
	if got := NewBlobStore(root).storeDataURL(large); got != large {
		t.Fatal("storage failure did not preserve inline data")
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
