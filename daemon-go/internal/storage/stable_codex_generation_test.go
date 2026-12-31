package storage

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"
)

func TestCodexSavedGenerationBoundaries(t *testing.T) {
	home := t.TempDir()
	t.Setenv("CODEX_HOME", home)
	root := filepath.Join(home, "generated_images")
	dir := filepath.Join(root, "thread")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, "fixture")
	if err := os.WriteFile(path, []byte("hello"), 0600); err != nil {
		t.Fatal(err)
	}
	if value := codexSavedGeneration(path); value != "aGVsbG8=" {
		t.Fatalf("saved attachment = %q", value)
	}
	outside := filepath.Join(home, "other")
	if err := os.WriteFile(outside, []byte("outside"), 0600); err != nil {
		t.Fatal(err)
	}
	link := filepath.Join(root, "link")
	if err := os.Symlink(home, link); err != nil {
		t.Fatal(err)
	}
	if err := os.Truncate(path, (32<<20)+1); err != nil {
		t.Fatal(err)
	}
	for _, blocked := range []string{outside, filepath.Join(link, "other"), dir, path, "relative", filepath.Join(dir, "missing")} {
		if codexSavedGeneration(blocked) != "" {
			t.Fatalf("unexpected attachment from %q", blocked)
		}
	}
	raw, _ := json.Marshal(map[string]any{"id": "one", "result": "aGVsbG8=", "savedPath": outside, "status": "completed"})
	got, err := codexGenerationActivity(raw, true)
	if err != nil || !reflect.DeepEqual(got["image_urls"], []string{"data:image/png;base64,aGVsbG8="}) {
		t.Fatalf("inline precedence %v %v", got, err)
	}
}
