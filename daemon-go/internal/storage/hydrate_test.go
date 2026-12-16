package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"testing"
)

func TestHydrateStoredSessionWithoutDetailDoesNotMutateSkeleton(t *testing.T) {
	root := t.TempDir()
	seedProjectDatabase(t, root)
	_, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	skeleton := map[string]json.RawMessage{"id": json.RawMessage(`"00000000-0000-4000-8000-000000000001"`), "detail_loaded": json.RawMessage(`false`), "title": json.RawMessage(`"task"`)}
	result, err := HydrateStoredSession(context.Background(), conn, skeleton)
	if err != nil || result["detail_loaded"] != nil || string(skeleton["detail_loaded"]) != "false" {
		t.Fatalf("result=%+v skeleton=%+v error=%v", result, skeleton, err)
	}
	result["title"][1] = 'x'
	if string(skeleton["title"]) != `"task"` {
		t.Fatal("result aliases skeleton")
	}
}
