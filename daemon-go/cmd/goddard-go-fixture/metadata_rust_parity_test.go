package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"maps"
	"os"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestFixtureMetadataPersistence(t *testing.T) {
	for _, kind := range []string{"go", "rust"} {
		t.Run(kind, func(t *testing.T) {
			binary := ""
			if kind == "rust" {
				binary = os.Getenv("GODDARD_COMPAT_DAEMON")
				if binary == "" {
					t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
				}
			}
			t.Run("stale", func(t *testing.T) { checkStaleMetadata(t, binary) })
			t.Run("move", func(t *testing.T) { checkWorktreeMove(t, binary) })
			t.Run("incognito", func(t *testing.T) { checkIncognitoMetadata(t, binary) })
		})
	}
}

type metadataRequest func(map[string]any) map[string]any

func metadataFixture(t *testing.T, binary string) (string, metadataRequest) {
	t.Helper()
	root, migrations := prepareFixture(t)
	send := startSaveClient(t, root, migrations, binary)
	id := 100
	request := func(cmd map[string]any) map[string]any {
		t.Helper()
		id++
		outcome := send(id, cmd)
		if outcome["status"] != "ok" {
			t.Fatalf("%s: %v", cmd["type"], outcome["error"])
		}
		return outcome["payload"].(map[string]any)
	}
	return root, request
}

func (request metadataRequest) hydrate() map[string]any {
	return request(map[string]any{"type": "hydrateSession", "sessionId": fixtureSession})["session"].(map[string]any)
}

func metadataSave(id string, session map[string]any) map[string]any {
	return map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []string{id}, "sessions": []any{session}, "sessionTails": []any{}}
}

func metadataUpdate(id string, edit map[string]any) map[string]any {
	return map[string]any{"session_id": id, "edit": edit}
}

func staleMetadataProjection(original map[string]any, listOnly bool, updated any) map[string]any {
	stale := maps.Clone(original)
	stale["updated_at"] = updated
	if listOnly {
		stale["detail_loaded"] = false
		for _, key := range []string{"messages", "transcript_blocks", "turns", "queued_messages"} {
			stale[key] = []any{}
		}
	}
	return stale
}

func checkIncognitoMetadata(t *testing.T, binary string) {
	root, request := metadataFixture(t, binary)
	task := request.hydrate()
	const id = "50000000-0000-4000-8000-000000000021"
	task["id"], task["incognito"], task["metadata_revision"] = id, true, 17
	task["messages"] = []any{map[string]any{"id": "50000000-0000-4000-8000-000000000022", "role": "user", "content": "Private task", "created_at": 1, "streaming": false}}
	saved := request(metadataSave(id, task))["sessions"].([]any)
	if len(saved) != 1 || saved[0].(map[string]any)["metadata_revision"] != float64(17) {
		t.Fatal("private adoption lost revision 17")
	}
	edit := metadataUpdate(id, map[string]any{"type": "rename", "title": "Private name"})
	updated := request(map[string]any{"type": "updateTaskMetadata", "updates": []any{edit}})["sessions"].([]any)
	if len(updated) != 1 {
		t.Fatal("missing private update")
	}
	row := updated[0].(map[string]any)
	if row["id"] != id || row["metadata_revision"] != float64(18) || row["title"] != "Private name" {
		t.Fatal("private rename did not advance revision to 18")
	}
	checkPrivateSessionAbsent(t, root, id)
}

func checkStaleMetadata(t *testing.T, binary string) {
	root, request := metadataFixture(t, binary)
	original := request.hydrate()
	const siblingID = "50000000-0000-4000-8000-000000000031"
	sibling := maps.Clone(original)
	sibling["id"] = siblingID
	sibling["messages"] = []any{map[string]any{"id": "50000000-0000-4000-8000-000000000032", "role": "user", "content": "hello", "created_at": 3, "streaming": false}}
	request(metadataSave(siblingID, sibling))
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	edits := []map[string]any{
		{"type": "placement", "pinned_at": 10},
		{"type": "rename", "title": "Human name"},
		{"type": "archive", "archived_at": 10},
		{"type": "archive", "archived_at": nil},
		{"type": "placement", "dormant_at": 10},
		{"type": "placement", "dormant_exempt_until": 20},
		{"type": "placement", "pinned_at": 30, "dormant_exempt_until": 20},
		{"type": "placement", "dormant_exempt_until": 20},
	}
	expected := map[string]any{"title": original["title"], "pinned_at": nil, "archived_at": nil, "dormant_at": nil, "dormant_exempt_until": nil}
	ctx := context.Background()
	for i, edit := range edits {
		updates := []any{metadataUpdate(fixtureSession, edit)}
		if i == 0 {
			updates = append(updates, metadataUpdate(siblingID, map[string]any{"type": "rename", "title": "Batch name"}))
		}
		rows := request(map[string]any{"type": "updateTaskMetadata", "updates": updates})["sessions"].([]any)
		var saved map[string]any
		for _, row := range rows {
			if item := row.(map[string]any); item["id"] == fixtureSession {
				saved = item
			}
		}
		if saved["metadata_revision"] != float64(i+1) {
			t.Fatalf("edit %d revision %v", i+1, saved["metadata_revision"])
		}
		expected["metadata_revision"] = i + 1
		switch edit["type"] {
		case "placement":
			for _, key := range []string{"pinned_at", "dormant_at", "dormant_exempt_until"} {
				expected[key] = edit[key]
			}
			if edit["dormant_at"] != nil {
				if saved["dormant_at"] == nil || saved["dormant_at"].(float64) < saved["updated_at"].(float64) {
					t.Fatal("dormancy predates edit")
				}
				expected["dormant_at"] = saved["dormant_at"]
			}
		case "rename":
			expected["title"] = edit["title"]
		case "archive":
			expected["archived_at"] = edit["archived_at"]
		}
		stale := staleMetadataProjection(original, i%2 == 1, saved["updated_at"].(float64)+100)
		request(metadataSave(fixtureSession, stale))
		// Reload the store, bypassing the live daemon's in-memory state.
		reopened, err := storage.LoadLiveSessions(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		if i == len(edits)-1 {
			list, err := reopened.Get(fixtureSession)
			if err != nil || string(list["detail_loaded"]) != "false" || string(list["metadata_revision"]) != "8" || string(list["title"]) != `"Human name"` {
				t.Fatalf("final catalog entry changed: %v", err)
			}
			if pin := list["pinned_at"]; len(pin) != 0 && string(pin) != "null" {
				t.Fatalf("final catalog entry still pinned at %s", pin)
			}
			peer, err := reopened.Get(siblingID)
			if err != nil || string(peer["metadata_revision"]) != "1" || string(peer["title"]) != `"Batch name"` {
				t.Fatalf("batched sibling edit lost: %v", err)
			}
		}
		stored, err := reopened.Hydrate(ctx, fixtureSession)
		if err != nil {
			t.Fatal(err)
		}
		for key, value := range expected {
			want, err := json.Marshal(value)
			if err != nil {
				t.Fatal(err)
			}
			got := stored[key]
			if len(got) == 0 {
				got = json.RawMessage("null")
			}
			if string(got) != string(want) {
				t.Fatalf("after edit %d %s = %s, want %s", i+1, key, got, want)
			}
		}
		var messages []struct{ Content string }
		if err := json.Unmarshal(stored["messages"], &messages); err != nil || len(messages) != 1 || messages[0].Content != "hello" {
			t.Fatalf("edit %d lost transcript: %v", i+1, err)
		}
		if expected["dormant_at"] != nil {
			var updated float64
			if err := json.Unmarshal(stored["updated_at"], &updated); err != nil || expected["dormant_at"].(float64) < updated {
				t.Fatalf("stale save woke dormant task: %v", err)
			}
		}
	}
}

func checkWorktreeMove(t *testing.T, binary string) {
	root, request := metadataFixture(t, binary)
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	// Read the baseline independently so the daemon receives the move before
	// any hydrate request for this list row.
	load := func() map[string]any {
		t.Helper()
		catalog, err := storage.LoadLiveSessions(context.Background(), db)
		if err != nil {
			t.Fatal(err)
		}
		row, err := catalog.Hydrate(context.Background(), fixtureSession)
		if err != nil {
			t.Fatal(err)
		}
		data, err := json.Marshal(row)
		if err != nil {
			t.Fatal(err)
		}
		var session map[string]any
		if err := json.Unmarshal(data, &session); err != nil {
			t.Fatal(err)
		}
		return session
	}
	original := load()
	workspace := map[string]any{"kind": "worktree", "path": filepath.Join(root, "worktree"), "name": "worktree"}
	edit := metadataUpdate(fixtureSession, map[string]any{"type": "workspace", "workspace": workspace, "moved_from": "/fixture"})
	rows := request(map[string]any{"type": "updateTaskMetadata", "updates": []any{edit}})["sessions"].([]any)
	if len(rows) != 1 {
		t.Fatal("missing move acknowledgement")
	}
	saved := rows[0].(map[string]any)
	if saved["metadata_revision"] != float64(1) || !reflect.DeepEqual(saved["workspace"], workspace) {
		t.Fatalf("move reply: %v revision %v", saved["workspace"], saved["metadata_revision"])
	}
	for _, listOnly := range []bool{false, true} {
		stale := staleMetadataProjection(original, listOnly, time.Now().Unix()+60)
		request(metadataSave(fixtureSession, stale))
		stored := load()
		// The move notice belongs to persisted detail. Both daemons omit it
		// from the hydrated list projection after a fresh startup.
		var from string
		if err := db.QueryRow("SELECT json_extract(data, '$.workspace_moved_from') FROM session_details WHERE session_id=?", fixtureSession).Scan(&from); err != nil || from != "/fixture" {
			t.Fatalf("stored move notice %q: %v", from, err)
		}
		if !reflect.DeepEqual(stored["workspace"], workspace) || !reflect.DeepEqual(stored["messages"], original["messages"]) {
			t.Fatalf("listOnly=%v: move or transcript lost, workspace %v", listOnly, stored["workspace"])
		}
	}
}
