package backend

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
	_ "github.com/mattn/go-sqlite3"
)

const fixtureID = "00000000-0000-4000-8000-000000000001"
const fixtureProject = "00000000-0000-4000-8000-000000000002"

func fixtureMessage(updated, long bool) map[string]any {
	result := map[string]any{
		"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "hello <世界> 😀", "created_at": 3, "streaming": false,
		"display_content": "visible & literal", "hidden": true, "turn_id": "00000000-0000-4000-8000-000000000009",
		"sent_by_task":      "00000000-0000-4000-8000-000000000005",
		"notice":            map[string]any{"type": "status", "kind": "goal"},
		"report_trigger":    map[string]any{"eventId": "00000000-0000-4000-8000-000000000006", "employee": "00000000-0000-4000-8000-000000000005", "employeeName": "T", "jobTitle": "Researcher", "kind": "finished", "boundary": "opening", "referenceContext": map[string]any{"projectRoot": "/repo", "worktree": "/work"}},
		"reference_context": map[string]any{"projectRoot": "/repo", "worktree": "/work"},
		"attachments":       []any{map[string]any{"path": "/tmp/a", "mention": "a", "name": "a", "is_dir": false, "is_image": true, "blob_reference": "waku-blob:test"}},
		"atoms":             []any{map[string]any{"label": "chip", "payload": "hello", "session_id": "00000000-0000-4000-8000-000000000005"}},
	}
	if updated {
		result["content"] = "hello updated by Go"
	}
	if long {
		result["content"] = "hello " + strings.Repeat("界a", 100000)
	}
	return result
}

func fixtureMessages(updated, long bool) []any {
	return []any{fixtureMessage(updated, long), map[string]any{"id": "00000000-0000-4000-8000-000000000011", "role": "assistant", "content": "second " + strings.Repeat("needle ", 210), "created_at": 4, "streaming": false}, map[string]any{"id": "00000000-0000-4000-8000-000000000012", "role": "user", "content": "visible prompt", "created_at": 5, "streaming": false, "turn_id": "00000000-0000-4000-8000-000000000009"}}
}

func fixtureTranscriptBlocks() []any {
	return []any{
		map[string]any{"after_message": 1, "turn_id": "00000000-0000-4000-8000-000000000009", "content": map[string]any{"kind": "activities", "data": []any{map[string]any{"id": "00000000-0000-4000-8000-000000000008", "kind": "tool", "title": "Image \u2028 result", "title_i18n": map[string]any{"key": "image.title", "args": map[string]string{"name": "x"}}, "tool_name": "image_gen", "detail": nil, "failed": false, "complete": true, "image_urls": []string{"waku-blob:fixture.png", "data:image/png;base64,YQ==", "https://example.test/image"}}}}},
		map[string]any{"after_message": 0, "turn_id": nil, "content": map[string]any{"kind": "activities", "data": []any{map[string]any{"id": "00000000-0000-4000-8000-000000000004", "kind": "command", "title": "Inspect <fixture>", "detail": "work", "arguments": "ls", "output": "result", "output_truncated": true, "failed": false, "complete": true, "file_changes": []any{map[string]any{"path": "a.go", "status": "modified", "additions": 2}}, "reasoning": map[string]any{"content": "think", "started_at_ms": 1, "finished_at_ms": 2}, "image_urls": []string{"waku-blob:fixture.png"}}}}},
	}
}

func seedHydrationDB(t *testing.T, root string, indexed, updated, long, checkpointChanged bool) *sql.DB {
	t.Helper()
	return seedHydrationDetail(t, root, indexed, updated, long, checkpointChanged, nil)
}

func seedHydrationDetail(t *testing.T, root string, indexed, updated, long, checkpointChanged bool, configure func(map[string]any)) *sql.DB {
	t.Helper()
	checkpointChanged = checkpointChanged || !indexed
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_journal_mode=WAL&_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	migrations, err := storage.LoadMigrations(os.DirFS("../../../db"), "migrations")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := storage.ApplyMigrations(context.Background(), conn, migrations); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,?,?)`, fixtureProject, "Fixture", "/fixture", 0, 1); err != nil {
		t.Fatal(err)
	}
	columns := storage.SessionColumns{ID: fixtureID, ProjectID: fixtureProject, Title: "Task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	detail, err := storage.ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(detail, "detail_loaded")
	detail["messages"] = fixtureMessages(false, long)
	detail["transcript_blocks"] = fixtureTranscriptBlocks()
	detail["turns"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000009", "turn_count": 1, "status": "completed", "provider_turn_started": true, "started_at": 2, "completed_at": 4, "checkpoint": map[string]any{"turn_count": 1, "git_ref": "refs/waku/test", "status": "ready", "files": []any{map[string]any{"path": "a.go", "additions": 2, "deletions": 1}}, "additions": 2, "deletions": 1, "created_at": 4}}}
	if checkpointChanged {
		checkpoint := detail["turns"].([]any)[0].(map[string]any)["checkpoint"].(map[string]any)
		checkpoint["git_ref"], checkpoint["status"] = "refs/waku/old", "error"
	}
	detail["queued_messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000010", "content": "queued follow-up", "created_at": 5,
		"configuration": map[string]any{"provider": "codex", "options": map[string]any{"mode": "auto", "model": "m", "reasoningEffort": "high", "serviceTier": nil, "contextWindow": nil}},
		"attachments":   []any{map[string]any{"path": "/tmp/a", "mention": "a", "name": "a", "is_dir": false, "is_image": true}},
		"atoms":         []any{map[string]any{"label": "chip", "payload": "value"}}, "hidden": true, "durable": true,
		"source":           map[string]any{"agent": map[string]any{"sentBy": "00000000-0000-4000-8000-000000000005"}},
		"outcome_reminder": []any{map[string]any{"task_id": "00000000-0000-4000-8000-000000000005", "unattended_since": 1, "last_activity_at": 2}},
		"report_trigger":   map[string]any{"eventId": "00000000-0000-4000-8000-000000000006", "employee": "00000000-0000-4000-8000-000000000005", "employeeName": "T", "jobTitle": "Researcher", "kind": "finished", "boundary": "opening"},
	}}
	if configure != nil {
		configure(detail)
	}
	encoded, err := json.Marshal(detail)
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	var prepared *storage.NewSessionWrite
	if indexed {
		prepared, err = storage.PrepareIndexedNewSessionWrite(columns, fields)
	} else {
		prepared, err = storage.PrepareNewSessionWrite(columns, fields)
	}
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err := prepared.Write(context.Background(), conn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), "COMMIT"); err != nil {
		t.Fatal(err)
	}
	// Exercise Go checkpoint persistence before Rust and Go independently read
	// the same fixture through their public hydration and window handlers.
	if checkpointChanged {
		checkpoint := json.RawMessage(`{"turn_count":1,"git_ref":"refs/waku/test","status":"ready","files":[{"path":"a.go","additions":2,"deletions":1}],"additions":2,"deletions":1,"created_at":4}`)
		if _, err := storage.SaveTurnCheckpoint(context.Background(), conn, fixtureID, 1, storage.TurnCheckpointIdentity{TurnID: "00000000-0000-4000-8000-000000000009"}, checkpoint); err != nil {
			t.Fatal(err)
		}
	}
	if updated {
		skeleton, err := storage.ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		raw, err := json.Marshal(skeleton)
		if err != nil {
			t.Fatal(err)
		}
		var fields map[string]json.RawMessage
		if err = json.Unmarshal(raw, &fields); err != nil {
			t.Fatal(err)
		}
		session, baseline, err := storage.LoadSessionForUpdate(context.Background(), conn, fields)
		if err != nil {
			t.Fatal(err)
		}
		messages, err := json.Marshal(fixtureMessages(true, long))
		if err != nil {
			t.Fatal(err)
		}
		session["messages"] = messages
		update, err := storage.PrepareExistingSessionWrite(columns, session, baseline)
		if err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(context.Background(), "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if err = update.Write(context.Background(), conn); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(context.Background(), "COMMIT"); err != nil {
			t.Fatal(err)
		}
	}
	if err := conn.Close(); err != nil {
		t.Fatal(err)
	}
	return db
}

func seedMetadataSideChat(t *testing.T, db *sql.DB) {
	t.Helper()
	ctx := context.Background()
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	parent := fixtureID
	columns := storage.SessionColumns{ID: "00000000-0000-4000-8000-000000000007", ProjectID: fixtureProject, Title: "Side chat", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, SideChatOf: &parent}
	detail, err := storage.ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(detail, "detail_loaded")
	detail["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000013", "role": "user", "content": "side chat history", "created_at": 3, "streaming": false}}
	encoded, err := json.Marshal(detail)
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if err = json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	prepared, err := storage.PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = prepared.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
}

func openFixtureClient(t *testing.T, address string) *websocket.Conn {
	t.Helper()
	conn, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-token", "clientId": fixtureID}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err := conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello %+v %v", hello, err)
	}
	return conn
}
func requestHydration(t *testing.T, conn *websocket.Conn, id, requestID string) map[string]any {
	t.Helper()
	if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "hydrateSession", "sessionId": id}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err := conn.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] == "response" {
			return response["outcome"].(map[string]any)
		}
	}
}

func TestHydrationBackendOverWebSocketMatchesRust(t *testing.T) {
	t.Run("unconverted", func(t *testing.T) { testHydrationBackendOverWebSocketMatchesRust(t, false, false, false, false) })
	t.Run("go_index", func(t *testing.T) { testHydrationBackendOverWebSocketMatchesRust(t, true, false, false, false) })
	t.Run("go_update", func(t *testing.T) { testHydrationBackendOverWebSocketMatchesRust(t, true, true, false, false) })
	t.Run("long_message", func(t *testing.T) { testHydrationBackendOverWebSocketMatchesRust(t, true, false, true, false) })
	t.Run("checkpoint_after_index", func(t *testing.T) { testHydrationBackendOverWebSocketMatchesRust(t, true, false, false, true) })
}

func testHydrationBackendOverWebSocketMatchesRust(t *testing.T, goIndex, updated, long, checkpointChanged bool) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon executable")
	}
	goRoot, rustRoot := t.TempDir(), t.TempDir()
	goDB := seedHydrationDB(t, goRoot, updated || checkpointChanged, updated, long, checkpointChanged)
	defer goDB.Close()
	rustDB := seedHydrationDB(t, rustRoot, goIndex, updated, long, checkpointChanged)
	if goIndex && !updated && !long && !checkpointChanged {
		seedMetadataSideChat(t, goDB)
		seedMetadataSideChat(t, rustDB)
	}
	if err := rustDB.Close(); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(context.Background(), goDB)
	if err != nil {
		t.Fatal(err)
	}

	backend := &HydrationBackend{Sessions: live, Projection: BossProjection(func(context.Context, string) (*EmployeeSelection, error) { return nil, nil })}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	source := &LiveCatalogSource{Sessions: live, Boss: func(context.Context) (BossCatalogView, error) { return BossCatalogView{}, nil }}
	payloadBackend := &TranscriptPayloadBackend{DB: goDB, Convert: func(ctx context.Context, id string) (bool, error) { return storage.ConvertTranscript(ctx, goDB, id) }, Fallback: backend}
	windowBackend := &TranscriptWindowBackend{DB: goDB, Flush: live.FlushSession, Convert: func(ctx context.Context, id string) (bool, error) { return storage.ConvertTranscript(ctx, goDB, id) }, Fallback: payloadBackend}
	findBackend := &TranscriptFindBackend{DB: goDB, Flush: live.FlushSession, Convert: func(ctx context.Context, id string) (bool, error) { return storage.ConvertTranscript(ctx, goDB, id) }, Fallback: windowBackend}
	metadataBackend := &FixtureMetadataBackend{Sessions: live, Fallback: findBackend}
	catalogBackend := &CatalogBackend{Prepare: func(context.Context) error { return nil }, Snapshot: source.Snapshot, Fallback: metadataBackend}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: catalogBackend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	candidate := openFixtureClient(t, strings.TrimPrefix(server.URL, "http://"))
	defer candidate.Close()
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + rustRoot, "GODDARD_DATA_DIR=" + rustRoot, "GODDARD_DEV_DATA_DIR=" + rustRoot, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	ready := make(chan string, 1)
	go func() {
		var value struct {
			Address string `json:"address"`
		}
		if json.NewDecoder(bufio.NewReader(stdout)).Decode(&value) != nil {
			ready <- ""
			return
		}
		ready <- value.Address
	}()
	var address string
	select {
	case address = <-ready:
		if address == "" {
			t.Fatal("Rust daemon failed to start")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon startup timed out")
	}
	rust := openFixtureClient(t, address)
	defer rust.Close()
	expectedCatalog := requestCatalog(t, rust, "00000000-0000-4000-8000-000000000020")
	payload := expectedCatalog["payload"].(map[string]any)
	source.DefaultCWD = payload["defaultCwd"].(string)
	if value, ok := payload["projectlessRoot"].(string); ok {
		source.ProjectlessRoot = &value
	}
	actualCatalog := requestCatalog(t, candidate, "00000000-0000-4000-8000-000000000020")
	if !reflect.DeepEqual(expectedCatalog, actualCatalog) {
		t.Fatalf("Rust catalog %+v Go catalog %+v", expectedCatalog, actualCatalog)
	}

	var rustSession map[string]any
	for i, id := range []string{fixtureID, "00000000-0000-4000-8000-000000000099"} {
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", i+10)
		expected := requestHydration(t, rust, id, requestID)
		actual := requestHydration(t, candidate, id, requestID)
		if id == fixtureID {
			rustSession = expected["payload"].(map[string]any)["session"].(map[string]any)
		}
		if !reflect.DeepEqual(expected, actual) {
			t.Fatalf("Rust %+v Go %+v", expected, actual)
		}
	}
	if checkpointChanged {
		turn := rustSession["turns"].([]any)[0].(map[string]any)
		checkpoint := turn["checkpoint"].(map[string]any)
		if checkpoint["git_ref"] != "refs/waku/test" {
			t.Fatalf("hydration did not read the new checkpoint: %+v", checkpoint)
		}
	}
	requestWindow := func(client *websocket.Conn, target map[string]any, id string, options map[string]any) map[string]any {
		t.Helper()
		r := map[string]any{"sessionId": fixtureID, "target": target}
		for k, v := range options {
			r[k] = v
		}
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "readTranscriptWindow", "request": r}}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := client.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] == "response" && response["requestId"] == id {
				return response["outcome"].(map[string]any)
			}
		}
	}
	windowCases := []struct{ target, options map[string]any }{
		{map[string]any{"kind": "latest"}, nil},
		{map[string]any{"kind": "latest"}, map[string]any{"maxBytes": 4096}},
		{map[string]any{"kind": "latest"}, map[string]any{"deferNavigation": true, "maxEntries": 2}},
		{map[string]any{"kind": "navigation"}, nil},
		{map[string]any{"kind": "around", "entryId": "00000000-0000-4000-8000-000000000003"}, map[string]any{"maxEntries": 2}},
		{map[string]any{"kind": "before", "cursor": map[string]any{"seq": 2, "entryId": "00000000-0000-4000-8000-000000000008"}}, nil},
		{map[string]any{"kind": "after", "cursor": map[string]any{"seq": 1, "entryId": "00000000-0000-4000-8000-000000000003"}}, nil},
		{map[string]any{"kind": "after", "cursor": map[string]any{"seq": 1, "entryId": "00000000-0000-4000-8000-000000000099"}}, nil},
		{map[string]any{"kind": "turn", "turnId": "00000000-0000-4000-8000-000000000009"}, nil},
		{map[string]any{"kind": "turn", "turnId": "00000000-0000-4000-8000-000000000009", "after": 1}, map[string]any{"maxEntries": 2}},
		{map[string]any{"kind": "latest"}, map[string]any{"knownRevision": 1}},
	}
	for i, c := range windowCases {
		id := fmt.Sprintf("00000000-0000-4000-8002-%012d", i)
		want := requestWindow(rust, c.target, id, c.options)
		got := requestWindow(candidate, c.target, id, c.options)
		if checkpointChanged && i == 0 {
			window := want["payload"].(map[string]any)["window"].(map[string]any)
			turn := window["turns"].([]any)[0].(map[string]any)
			checkpoint := turn["checkpoint"].(map[string]any)
			if checkpoint["git_ref"] != "refs/waku/old" {
				t.Fatalf("indexed window did not retain the pre-capture checkpoint: %+v", checkpoint)
			}
		}
		if !reflect.DeepEqual(want, got) {
			a, _ := json.Marshal(want)
			b, _ := json.Marshal(got)
			t.Fatalf("window case %d Rust %s Go %s", i, a, b)
		}
	}

	rangeCases := []map[string]any{
		{"sessionId": fixtureID, "entryId": "00000000-0000-4000-8000-000000000011", "field": "displayContent", "offset": 0, "limit": 10},
		{"sessionId": "00000000-0000-4000-8000-000000000099", "entryId": "00000000-0000-4000-8000-000000000003", "field": "content", "offset": 0, "limit": 1},
		{"sessionId": fixtureID, "entryId": "00000000-0000-4000-8000-000000000003", "field": "content", "offset": 8, "limit": 4},
		{"sessionId": fixtureID, "entryId": "00000000-0000-4000-8000-000000000003", "field": "content", "offset": 0, "limit": 65537, "expectedRevision": 99},
		{"sessionId": fixtureID, "entryId": "00000000-0000-4000-8000-000000000003", "field": "notice", "offset": 0, "limit": 100},
		{"sessionId": fixtureID, "entryId": "00000000-0000-4000-8000-000000000003", "field": "output", "offset": 0, "limit": 100},
		{"sessionId": fixtureID, "entryId": "00000000-0000-4000-8000-000000000004", "field": "output", "offset": 2, "limit": 3},
		{"sessionId": fixtureID, "entryId": "00000000-0000-4000-8000-000000000004", "field": "fileChanges", "offset": 0, "limit": 100},
		{"sessionId": fixtureID, "entryId": "00000000-0000-4000-8000-000000000004", "field": "notice", "offset": 0, "limit": 100},
		{"sessionId": fixtureID, "entryId": "00000000-0000-4000-8000-000000000099", "field": "content", "offset": 5, "limit": 1},
	}
	requestRange := func(client *websocket.Conn, r map[string]any, id string) map[string]any {
		t.Helper()
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "readTranscriptPayload", "request": r}}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := client.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] == "response" && response["requestId"] == id {
				return response["outcome"].(map[string]any)
			}
		}
	}
	for i, payloadRequest := range rangeCases {
		id := fmt.Sprintf("00000000-0000-4000-8001-%012d", i)
		want := requestRange(rust, payloadRequest, id)
		got := requestRange(candidate, payloadRequest, id)
		if !reflect.DeepEqual(want, got) {
			t.Fatalf("payload case %d Rust %+v Go %+v", i, want, got)
		}
	}
	findCases := []map[string]any{
		{"sessionId": fixtureID, "query": "世界"},
		{"sessionId": fixtureID, "query": "work", "scopes": []string{"outputs", "arguments", "reasoning", "details"}, "cursor": map[string]any{"seq": 0, "field": "reasoning", "fieldOffset": 0}},
		{"sessionId": fixtureID, "query": "HELLO"},
		{"sessionId": fixtureID, "query": "RESULT"},
		{"sessionId": fixtureID, "query": "ls", "scopes": []string{"arguments"}},
		{"sessionId": fixtureID, "query": "think", "scopes": []string{"reasoning"}},
		{"sessionId": fixtureID, "query": "work", "scopes": []string{"details"}},
		{"sessionId": fixtureID, "query": "not found"},
		{"sessionId": fixtureID, "query": "needle"},
		{"sessionId": fixtureID, "query": "needle", "after": map[string]any{"seq": 4, "entryId": "00000000-0000-4000-8000-000000000099"}},
		{"sessionId": "00000000-0000-4000-8000-000000000099", "query": "hello"},
	}
	if !long {
		findCases = append(findCases, map[string]any{"sessionId": fixtureID, "query": ""})
	}
	requestFind := func(client *websocket.Conn, r map[string]any, id string) map[string]any {
		t.Helper()
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "findTranscript", "request": r}}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := client.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] == "response" && response["requestId"] == id {
				return response["outcome"].(map[string]any)
			}
		}
	}
	for i, query := range findCases {
		id := fmt.Sprintf("00000000-0000-4000-8003-%012d", i)
		want := requestFind(rust, query, id)
		got := requestFind(candidate, query, id)
		if !reflect.DeepEqual(want, got) {
			a, _ := json.Marshal(want)
			b, _ := json.Marshal(got)
			t.Fatalf("find case %d Rust %s Go %s", i, a, b)
		}
		if long && query["query"] == "HELLO" {
			result := want["payload"].(map[string]any)["result"].(map[string]any)
			cursor, ok := result["cursor"]
			if !ok {
				t.Fatal("expected byte-budget continuation")
			}
			next := map[string]any{"sessionId": fixtureID, "query": "HELLO", "cursor": cursor}
			w := requestFind(rust, next, "00000000-0000-4000-8003-000000000098")
			g := requestFind(candidate, next, "00000000-0000-4000-8003-000000000098")
			if !reflect.DeepEqual(w, g) {
				t.Fatalf("byte-budget continuation Rust %+v Go %+v", w, g)
			}
		}
		if query["query"] == "needle" && query["after"] == nil {
			result := want["payload"].(map[string]any)["result"].(map[string]any)
			cursor, ok := result["cursor"]
			if !ok {
				t.Fatal("expected search continuation")
			}
			next := map[string]any{"sessionId": fixtureID, "query": "needle", "cursor": cursor}
			want = requestFind(rust, next, "00000000-0000-4000-8003-000000000099")
			got = requestFind(candidate, next, "00000000-0000-4000-8003-000000000099")
			if !reflect.DeepEqual(want, got) {
				t.Fatalf("search continuation Rust %+v Go %+v", want, got)
			}
		}
	}
	// The Rust daemon either converted the detail or read the Go index.
	// Compare both entry fingerprints and serialized payloads against the
	// Go projection, not merely the resulting window shape.
	fixture := map[string]any{"messages": fixtureMessages(updated, long), "transcript_blocks": fixtureTranscriptBlocks()}
	fixtureJSON, _ := json.Marshal(fixture)
	var fixtureFields map[string]json.RawMessage
	_ = json.Unmarshal(fixtureJSON, &fixtureFields)
	expectedEntries, err := storage.FlattenTranscript(fixtureFields)
	if err != nil {
		t.Fatal(err)
	}
	checkDB, err := sql.Open("sqlite3", filepath.Join(rustRoot, "app.db")+"?mode=ro")
	if err != nil {
		t.Fatal(err)
	}
	defer checkDB.Close()
	if !goIndex {
		input, err := json.Marshal(rustSession)
		if err != nil {
			t.Fatal(err)
		}
		var fields map[string]json.RawMessage
		if err = json.Unmarshal(input, &fields); err != nil {
			t.Fatal(err)
		}
		index, err := storage.PrepareSessionTranscriptIndex(fields)
		if err != nil {
			t.Fatal(err)
		}
		conn, err := goDB.Conn(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(context.Background(), "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if _, err = index.Write(context.Background(), conn); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(context.Background(), "COMMIT"); err != nil {
			t.Fatal(err)
		}
		var rustHeader, goHeader, rustQueue, goQueue string
		if err = checkDB.QueryRow(`SELECT session_header,queued_messages FROM transcript_heads WHERE session_id=?`, fixtureID).Scan(&rustHeader, &rustQueue); err != nil {
			t.Fatal(err)
		}
		if err = conn.QueryRowContext(context.Background(), `SELECT session_header,queued_messages FROM transcript_heads WHERE session_id=?`, fixtureID).Scan(&goHeader, &goQueue); err != nil {
			t.Fatal(err)
		}
		if rustHeader != goHeader || rustQueue != goQueue {
			t.Fatalf("header/queue mismatch\nRust: %s %s\nGo: %s %s", rustHeader, rustQueue, goHeader, goQueue)
		}
		var rustTurn, goTurn string
		if err = checkDB.QueryRow(`SELECT data FROM transcript_turns WHERE session_id=?`, fixtureID).Scan(&rustTurn); err != nil {
			t.Fatal(err)
		}
		if err = conn.QueryRowContext(context.Background(), `SELECT data FROM transcript_turns WHERE session_id=?`, fixtureID).Scan(&goTurn); err != nil {
			t.Fatal(err)
		}
		if rustTurn != goTurn {
			t.Fatalf("turn mismatch\nRust: %s\nGo: %s", rustTurn, goTurn)
		}
		conn.Close()
	}
	rows, err := checkDB.Query(`SELECT entry_id,fingerprint,compact FROM transcript_entries WHERE session_id=? ORDER BY seq`, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	for i, expected := range expectedEntries {
		if !rows.Next() {
			t.Fatalf("missing Rust entry %d", i)
		}
		var id string
		var fingerprint int64
		var compact sql.NullString
		if err = rows.Scan(&id, &fingerprint, &compact); err != nil {
			t.Fatal(err)
		}
		if id != expected.ID || uint64(fingerprint) != expected.Fingerprint || compact.Valid != (expected.Compact != nil) || (compact.Valid && compact.String != *expected.Compact) {
			t.Fatalf("entry %d mismatch: id %s fingerprint %d compact %q; expected %+v", i, id, uint64(fingerprint), compact.String, expected)
		}
	}
	if rows.Next() {
		t.Fatal("unexpected Rust index entry")
	}
	rows.Close()
	for _, entry := range expectedEntries {
		for _, payload := range entry.Payloads {
			var content []byte
			var hash int64
			var truncated bool
			if err = checkDB.QueryRow(`SELECT content,fingerprint,truncated FROM transcript_payloads WHERE session_id=? AND entry_id=? AND field=?`, fixtureID, entry.ID, payload.Field).Scan(&content, &hash, &truncated); err != nil || string(content) != string(payload.Content) || uint64(hash) != payload.Fingerprint || truncated != payload.Truncated {
				t.Fatalf("payload %s mismatch: %s %d %v %v; want %+v", payload.Field, content, uint64(hash), truncated, err, payload)
			}
		}
	}
	rustAfter := requestCatalog(t, rust, "00000000-0000-4000-8000-000000000021")
	goAfter := requestCatalog(t, candidate, "00000000-0000-4000-8000-000000000021")
	if !reflect.DeepEqual(rustAfter, goAfter) {
		t.Fatalf("Rust catalog after hydration %+v Go %+v", rustAfter, goAfter)
	}
	if goIndex && !updated && !long && !checkpointChanged {
		compareMetadataEditsWithRust(t, rust, candidate, metadataBackend, rustSession)
	}
}

func compareMetadataEditsWithRust(t *testing.T, client, candidate *websocket.Conn, backend *FixtureMetadataBackend, session map[string]any) {
	t.Helper()
	cases := []struct {
		edit   string
		fields []string
	}{
		{`{"type":"rename","title":"  Renamed task  "}`, []string{"title", "agent_rename_allowed"}},
		{`{"type":"archive","archived_at":42}`, []string{"archived_at"}},
		{`{"type":"archive","archived_at":null}`, []string{"archived_at"}},
		{`{"type":"placement","pinned_at":7,"dormant_at":null,"dormant_exempt_until":9}`, []string{"pinned_at", "dormant_at", "dormant_exempt_until"}},
		{`{"type":"configuration","configuration":{"provider":"codex","options":{"mode":"auto","model":"new-model","reasoningEffort":"high"}},"auto_route":false,"route_decision":null}`, []string{"provider", "runtime_mode", "model", "reasoning_effort", "service_tier", "context_window", "auto_route", "route_decision"}},
		{`{"type":"workspace","workspace":{"kind":"worktree","path":"/fixture-worktree"},"moved_from":"/fixture/."}`, []string{"workspace"}},
	}
	encoded, _ := json.Marshal(session)
	var expected map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &expected); err != nil {
		t.Fatal(err)
	}
	columns := storage.SessionColumns{ID: fixtureID, ProjectID: fixtureProject, Title: "Task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	for i, tc := range cases {
		edit, err := storage.DecodeTaskMetadataEdit(json.RawMessage(tc.edit))
		if err != nil {
			t.Fatal(err)
		}
		if edit.Kind() == "workspace" {
			previous, _ := json.Marshal(session)
			var snapshot map[string]json.RawMessage
			if err := json.Unmarshal(previous, &snapshot); err != nil {
				t.Fatal(err)
			}
			_, err := storage.PlanTaskMetadataBatch(storage.TaskMetadataContext{Sessions: []map[string]json.RawMessage{snapshot}, ProjectPaths: map[string]string{fixtureProject: "/fixture"}, Now: func() uint64 { return 100 }}, []storage.TaskMetadataUpdate{{SessionID: fixtureID, Edit: edit}})
			if err != nil {
				t.Fatalf("Go rejected equivalent workspace path: %v", err)
			}
		}
		expected, err = storage.ApplyTaskMetadataEdit(expected, edit)
		if err != nil {
			t.Fatal(err)
		}
		id := fmt.Sprintf("00000000-0000-4000-8005-%012d", i)
		request := map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": []any{map[string]any{"session_id": fixtureID, "edit": json.RawMessage(tc.edit)}}}}
		if err := client.WriteJSON(request); err != nil {
			t.Fatal(err)
		}
		var outcome map[string]any
		for {
			var message map[string]any
			if err := client.ReadJSON(&message); err != nil {
				t.Fatal(err)
			}
			if message["type"] == "response" && message["requestId"] == id {
				outcome = message["outcome"].(map[string]any)
				break
			}
		}
		if outcome["status"] != "ok" {
			t.Fatalf("edit %s: %+v", tc.edit, outcome)
		}
		payload := outcome["payload"].(map[string]any)
		sessions := payload["sessions"].([]any)
		if len(sessions) != 1 {
			t.Fatalf("edit %s: %+v", tc.edit, outcome)
		}
		got := sessions[0].(map[string]any)
		backend.Now = func() uint64 { return uint64(got["updated_at"].(float64)) }
		if err := candidate.WriteJSON(request); err != nil {
			t.Fatal(err)
		}
		var goOutcome map[string]any
		for {
			var message map[string]any
			if err := candidate.ReadJSON(&message); err != nil {
				t.Fatal(err)
			}
			if message["type"] == "response" && message["requestId"] == id {
				goOutcome = message["outcome"].(map[string]any)
				break
			}
		}
		if !reflect.DeepEqual(outcome, goOutcome) {
			a, _ := json.Marshal(outcome)
			b, _ := json.Marshal(goOutcome)
			t.Fatalf("metadata edit %s Rust=%s Go=%s", tc.edit, a, b)
		}
		if i == 1 {
			for _, target := range []*websocket.Conn{client, candidate} {
				child := requestHydration(t, target, "00000000-0000-4000-8000-000000000007", "00000000-0000-4000-8005-000000000090")
				if child["payload"].(map[string]any)["session"] != nil {
					t.Fatalf("archived task retained side chat: %+v", child)
				}
			}
		}
		session = got
		expected["metadata_revision"], _ = json.Marshal(got["metadata_revision"])
		expected["updated_at"], _ = json.Marshal(got["updated_at"])
		columns, err = storage.TaskMetadataColumns(columns, expected)
		if err != nil {
			t.Fatalf("metadata columns for %s: %v", tc.edit, err)
		}
		projection, err := storage.ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		projectionJSON, _ := json.Marshal(projection)
		if err = json.Unmarshal(projectionJSON, &projection); err != nil {
			t.Fatal(err)
		}
		for _, key := range tc.fields {
			var value any
			if err := json.Unmarshal(expected[key], &value); err != nil {
				t.Fatalf("expected %s: %v", key, err)
			}
			if (key == "agent_rename_allowed" || key == "auto_route") && got[key] == nil && value == false {
				continue // AgentSession omits false values in its list projection.
			}
			if !reflect.DeepEqual(value, got[key]) {
				t.Fatalf("edit %s field %s: Rust=%v Go=%v", tc.edit, key, got[key], value)
			}
			if key == "workspace" {
				// Rust backfills an empty worktree name when reading the saved
				// column, but its immediate command reply retains the empty name.
				workspace := projection[key].(map[string]any)
				if workspace["name"] != "fixture-worktree" {
					t.Fatalf("stored workspace name: %+v", workspace)
				}
				continue
			}
			if !reflect.DeepEqual(projection[key], got[key]) {
				t.Fatalf("edit %s stored field %s: Rust=%v Go=%v", tc.edit, key, got[key], projection[key])
			}
		}
	}
	batch := []string{`{"type":"rename","title":" Batch name "}`, `{"type":"placement","dormant_at":1,"pinned_at":null}`}
	wireUpdates := make([]any, 0, len(batch))
	updates := make([]storage.TaskMetadataUpdate, 0, len(batch))
	for _, raw := range batch {
		edit, err := storage.DecodeTaskMetadataEdit(json.RawMessage(raw))
		if err != nil {
			t.Fatal(err)
		}
		updates = append(updates, storage.TaskMetadataUpdate{SessionID: fixtureID, Edit: edit})
		wireUpdates = append(wireUpdates, map[string]any{"session_id": fixtureID, "edit": json.RawMessage(raw)})
	}
	id := "00000000-0000-4000-8005-000000000099"
	if err := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": wireUpdates}}); err != nil {
		t.Fatal(err)
	}
	var outcome map[string]any
	for {
		var message map[string]any
		if err := client.ReadJSON(&message); err != nil {
			t.Fatal(err)
		}
		if message["type"] == "response" && message["requestId"] == id {
			outcome = message["outcome"].(map[string]any)
			break
		}
	}
	if outcome["status"] != "ok" {
		t.Fatalf("batch outcome: %+v", outcome)
	}
	replies := outcome["payload"].(map[string]any)["sessions"].([]any)
	if len(replies) != 2 || !reflect.DeepEqual(replies[0], replies[1]) {
		t.Fatalf("batch replies: %+v", replies)
	}
	got := replies[0].(map[string]any)
	backend.Now = func() uint64 { return uint64(got["updated_at"].(float64)) }
	if err := candidate.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": wireUpdates}}); err != nil {
		t.Fatal(err)
	}
	for {
		var message map[string]any
		if err := candidate.ReadJSON(&message); err != nil {
			t.Fatal(err)
		}
		if message["type"] == "response" && message["requestId"] == id {
			if !reflect.DeepEqual(message["outcome"], outcome) {
				t.Fatalf("batch Rust=%+v Go=%+v", outcome, message["outcome"])
			}
			break
		}
	}
	encoded, _ = json.Marshal(session)
	var original map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &original); err != nil {
		t.Fatal(err)
	}
	now := uint64(got["updated_at"].(float64))
	plan, err := storage.PlanTaskMetadataBatch(storage.TaskMetadataContext{Sessions: []map[string]json.RawMessage{original}, Now: func() uint64 { return now }}, updates)
	if err != nil {
		t.Fatal(err)
	}
	if len(plan.SavedIDs) != 2 || len(plan.Sessions) != 1 {
		t.Fatalf("batch plan: %+v", plan)
	}
	for _, key := range []string{"title", "metadata_revision", "updated_at", "dormant_at", "pinned_at"} {
		var value any
		if err := json.Unmarshal(plan.Sessions[0][key], &value); err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(value, got[key]) {
			t.Fatalf("batch field %s: Rust=%v Go=%v", key, got[key], value)
		}
	}
	badEdits := []string{`{"type":"rename","title":"must not commit"}`, `{"type":"rename","title":"  "}`}
	wireBad := make([]any, 0, len(badEdits))
	plannedBad := make([]storage.TaskMetadataUpdate, 0, len(badEdits))
	for _, raw := range badEdits {
		edit, err := storage.DecodeTaskMetadataEdit(json.RawMessage(raw))
		if err != nil {
			t.Fatal(err)
		}
		plannedBad = append(plannedBad, storage.TaskMetadataUpdate{SessionID: fixtureID, Edit: edit})
		wireBad = append(wireBad, map[string]any{"session_id": fixtureID, "edit": json.RawMessage(raw)})
	}
	if _, err := storage.PlanTaskMetadataBatch(storage.TaskMetadataContext{Sessions: plan.Sessions, Now: func() uint64 { return now }}, plannedBad); err == nil {
		t.Fatal("planner accepted invalid batch")
	}
	badID := "00000000-0000-4000-8005-000000000100"
	if err := client.WriteJSON(map[string]any{"type": "request", "requestId": badID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": wireBad}}); err != nil {
		t.Fatal(err)
	}
	for {
		var message map[string]any
		if err := client.ReadJSON(&message); err != nil {
			t.Fatal(err)
		}
		if message["type"] == "response" && message["requestId"] == badID {
			if message["outcome"].(map[string]any)["status"] != "error" {
				t.Fatalf("Rust accepted invalid batch: %+v", message)
			}
			break
		}
	}
	if err := candidate.WriteJSON(map[string]any{"type": "request", "requestId": badID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": wireBad}}); err != nil {
		t.Fatal(err)
	}
	for {
		var message map[string]any
		if err := candidate.ReadJSON(&message); err != nil {
			t.Fatal(err)
		}
		if message["type"] == "response" && message["requestId"] == badID {
			if message["outcome"].(map[string]any)["status"] != "error" {
				t.Fatalf("Go accepted invalid batch: %+v", message)
			}
			break
		}
	}
	restored := requestHydration(t, client, fixtureID, "00000000-0000-4000-8005-000000000101")
	if restored["payload"].(map[string]any)["session"].(map[string]any)["title"] != "Batch name" {
		t.Fatalf("Rust partially applied invalid batch: %+v", restored)
	}
	goRestored := requestHydration(t, candidate, fixtureID, "00000000-0000-4000-8005-000000000102")
	if goRestored["payload"].(map[string]any)["session"].(map[string]any)["title"] != "Batch name" {
		t.Fatalf("Go partially applied invalid batch: %+v", goRestored)
	}

}

type fallbackBackend struct{ called bool }

func (b *fallbackBackend) Handle(_ context.Context, _ transport.Request, _ string) (json.RawMessage, error) {
	b.called = true
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

func TestHydrationBackendScopeProjectionAndDelegation(t *testing.T) {
	live := storage.NewLiveSessions(nil)
	session := map[string]json.RawMessage{"id": json.RawMessage(`"` + fixtureID + `"`), "title": json.RawMessage(`"task"`)}
	if err := live.Put(session); err != nil {
		t.Fatal(err)
	}
	fallback := &fallbackBackend{}
	backend := &HydrationBackend{Sessions: live, Fallback: fallback, Projection: func(_ context.Context, _ string, session map[string]json.RawMessage) (map[string]json.RawMessage, error) {
		session["title"] = json.RawMessage(`"projected"`)
		return session, nil
	}}
	request := transport.Request{Command: json.RawMessage(`{"type":"hydrateSession","sessionId":"` + fixtureID + `"}`)}
	if _, err := backend.Handle(context.Background(), request, fixtureID); err == nil {
		t.Fatal("agent scope bypassed")
	}
	outcome, err := backend.Handle(context.Background(), request, "")
	if err != nil || !strings.Contains(string(outcome), `"title":"projected"`) {
		t.Fatalf("outcome %s %v", outcome, err)
	}
	current, err := live.Get(fixtureID)
	if err != nil || string(current["title"]) != `"task"` {
		t.Fatalf("projection mutated live state: %v %v", current, err)
	}
	for _, raw := range []string{`{"type":"hydrateSession","sessionId":"bad"}`, `{"type":"hydrateSession","sessionId":"` + fixtureID + `","sessionId":"` + fixtureID + `"}`, `{"type":"hydrateSession","SessionId":"` + fixtureID + `"}`} {
		if _, err := backend.Handle(context.Background(), transport.Request{Command: json.RawMessage(raw)}, ""); err == nil {
			t.Errorf("accepted %s", raw)
		}
	}
	if _, err := backend.Handle(context.Background(), transport.Request{Command: json.RawMessage(`{"type":"getSettings","sessionId":1,"sessionId":2}`)}, ""); err != nil || !fallback.called {
		t.Fatalf("fallback: %v", err)
	}
	backend.Projection = nil
	if _, err := backend.Handle(context.Background(), request, ""); err == nil {
		t.Fatal("missing Boss projection accepted")
	}
}

func requestCatalog(t *testing.T, conn *websocket.Conn, requestID string) map[string]any {
	t.Helper()
	if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "loadTaskState"}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err := conn.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] == "response" {
			return response["outcome"].(map[string]any)
		}
	}
}

func TestTranscriptWindowFlushesTrackedLiveUpdate(t *testing.T) {
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	hydrated, columns, err := live.BeginSessionUpdate(ctx, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	candidate := make(map[string]json.RawMessage, len(hydrated))
	for k, v := range hydrated {
		candidate[k] = v
	}
	messages := fixtureMessages(false, false)
	messages[0].(map[string]any)["content"] = "live flush marker"
	candidate["messages"], err = json.Marshal(messages)
	if err != nil {
		t.Fatal(err)
	}
	if err = live.StageSessionUpdate(hydrated, candidate, columns); err != nil {
		t.Fatal(err)
	}
	windows := &TranscriptWindowBackend{DB: db, Flush: live.FlushSession, Convert: func(ctx context.Context, id string) (bool, error) { return storage.ConvertTranscript(ctx, db, id) }}
	request := transport.Request{Command: json.RawMessage(`{"type":"readTranscriptWindow","request":{"sessionId":"` + fixtureID + `","target":{"kind":"latest"}}}`)}
	outcome, err := windows.Handle(ctx, request, "")
	if err != nil || !strings.Contains(string(outcome), "live flush marker") {
		t.Fatalf("live window: %s %v", outcome, err)
	}
}

func TestRustReloadsGoMetadataAndTranscript(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon executable")
	}
	ctx := context.Background()
	root := t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	initial, columns, err := live.BeginSessionUpdate(ctx, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	raws := []string{
		`{"type":"rename","title":"  Durable title  "}`,
		`{"type":"configuration","configuration":{"provider":"claude","options":{"mode":"ask","model":"chosen","reasoningEffort":"high","serviceTier":"fast","contextWindow":"long"}},"auto_route":true,"route_decision":null}`,
		`{"type":"workspace","workspace":{"kind":"worktree","path":"/fixture-worktree"},"moved_from":"/fixture"}`,
	}
	updates := make([]storage.TaskMetadataUpdate, 0, len(raws))
	for _, raw := range raws {
		edit, err := storage.DecodeTaskMetadataEdit(json.RawMessage(raw))
		if err != nil {
			t.Fatal(err)
		}
		updates = append(updates, storage.TaskMetadataUpdate{SessionID: fixtureID, Edit: edit})
	}
	plan, err := storage.PlanTaskMetadataBatch(storage.TaskMetadataContext{Sessions: []map[string]json.RawMessage{initial}, ProjectPaths: map[string]string{fixtureProject: "/fixture"}, Now: func() uint64 { return 100 }}, updates)
	if err != nil {
		t.Fatal(err)
	}
	changed := plan.Sessions[0]
	newColumns, err := storage.TaskMetadataColumns(columns, changed)
	if err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionUpdates(ctx, []storage.LiveSessionChange{{Expected: initial, Candidate: changed, Columns: newColumns}}); err != nil {
		t.Fatal(err)
	}
	if err = db.Close(); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	ready := make(chan string, 1)
	go func() {
		var v struct {
			Address string `json:"address"`
		}
		if json.NewDecoder(bufio.NewReader(stdout)).Decode(&v) != nil {
			ready <- ""
			return
		}
		ready <- v.Address
	}()
	var address string
	select {
	case address = <-ready:
		if address == "" {
			t.Fatal("Rust daemon failed to start")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon startup timed out")
	}
	client := openFixtureClient(t, address)
	defer client.Close()
	catalog := requestCatalog(t, client, "00000000-0000-4000-8000-000000000030")
	list := catalog["payload"].(map[string]any)["sessions"].([]any)
	var row map[string]any
	for _, v := range list {
		s := v.(map[string]any)
		if s["id"] == fixtureID {
			row = s
			break
		}
	}
	if row == nil {
		t.Fatalf("missing catalog row: %+v", catalog)
	}
	check := func(label string, session map[string]any) {
		t.Helper()
		for key, want := range map[string]any{"title": "Durable title", "provider": "claude", "runtime_mode": "ask", "model": "chosen", "reasoning_effort": "high", "service_tier": "fast", "context_window": "long", "auto_route": true, "metadata_revision": float64(3)} {
			if session[key] != want {
				t.Errorf("%s %s=%v want %v", label, key, session[key], want)
			}
		}
		workspace, ok := session["workspace"].(map[string]any)
		if !ok || workspace["path"] != "/fixture-worktree" || workspace["name"] != "fixture-worktree" {
			t.Errorf("%s workspace=%+v", label, session["workspace"])
		}
	}
	check("catalog", row)
	hydrated := requestHydration(t, client, fixtureID, "00000000-0000-4000-8000-000000000031")
	session := hydrated["payload"].(map[string]any)["session"].(map[string]any)
	check("hydrated", session)
	messages := session["messages"].([]any)
	if len(messages) != 3 || messages[0].(map[string]any)["content"] != "hello <世界> 😀" {
		t.Fatalf("transcript changed: %+v", messages)
	}
	requestID := "00000000-0000-4000-8000-000000000032"
	request := map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": []any{
		map[string]any{"session_id": fixtureID, "edit": map[string]any{"type": "rename", "title": "Rust follow-up"}},
		map[string]any{"session_id": fixtureID, "edit": map[string]any{"type": "placement", "pinned_at": 123, "dormant_at": nil, "dormant_exempt_until": nil}},
	}}}
	if err := client.WriteJSON(request); err != nil {
		t.Fatal(err)
	}
	for {
		var message map[string]any
		if err := client.ReadJSON(&message); err != nil {
			t.Fatal(err)
		}
		if message["type"] == "response" && message["requestId"] == requestID {
			if message["outcome"].(map[string]any)["status"] != "ok" {
				t.Fatalf("Rust metadata write: %+v", message)
			}
			break
		}
	}
	if err := client.Close(); err != nil {
		t.Fatal(err)
	}
	if err := cmd.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	_ = cmd.Wait()
	db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_journal_mode=WAL&_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	reloaded, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	goSession, err := reloaded.Hydrate(ctx, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	var goValues map[string]any
	encoded, err := json.Marshal(goSession)
	if err != nil || json.Unmarshal(encoded, &goValues) != nil {
		t.Fatalf("decode Go session: %v", err)
	}
	for key, want := range map[string]any{"title": "Rust follow-up", "provider": "claude", "model": "chosen", "metadata_revision": float64(5), "pinned_at": float64(123)} {
		if goValues[key] != want {
			t.Errorf("Go reload %s=%v want %v", key, goValues[key], want)
		}
	}
	goMessages := goValues["messages"].([]any)
	if len(goMessages) != 3 || goMessages[0].(map[string]any)["content"] != "hello <世界> 😀" {
		t.Fatalf("Go reload transcript: %+v", goMessages)
	}
}

func TestColdMetadataDoesNotReadOrRewriteStoredDetail(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon executable")
	}
	for _, mode := range []string{"malformed", "missing", "valid"} {
		t.Run(mode, func(t *testing.T) {
			ctx := context.Background()
			goRoot, rustRoot := t.TempDir(), t.TempDir()
			goDB := seedHydrationDB(t, goRoot, true, false, false, false)
			defer goDB.Close()
			rustDB := seedHydrationDB(t, rustRoot, true, false, false, false)
			seedMetadataSideChat(t, goDB)
			seedMetadataSideChat(t, rustDB)
			for _, db := range []*sql.DB{goDB, rustDB} {
				if _, err := db.ExecContext(ctx, `DELETE FROM session_details WHERE session_id=?`, "00000000-0000-4000-8000-000000000007"); err != nil {
					t.Fatal(err)
				}
				if mode == "valid" {
					continue
				}
				query := `UPDATE session_details SET data='{' WHERE session_id=?`
				if mode == "missing" {
					query = `DELETE FROM session_details WHERE session_id=?`
				}
				if _, err := db.ExecContext(ctx, query, fixtureID); err != nil {
					t.Fatal(err)
				}
			}
			if err := rustDB.Close(); err != nil {
				t.Fatal(err)
			}
			live, err := storage.LoadLiveSessions(ctx, goDB)
			if err != nil {
				t.Fatal(err)
			}
			metadata := &FixtureMetadataBackend{Sessions: live, Fallback: &HydrationBackend{Sessions: live, Projection: BossProjection(func(context.Context, string) (*EmployeeSelection, error) { return nil, nil })}}
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			const childID = "00000000-0000-4000-8000-000000000007"
			const childRuntime = "00000000-0000-4000-8000-000000000008"
			childOwner := &retirementOwner{stopFixture: stopFixture{task: childID}}
			runtimeBackend := &StableRuntimeBackend{Hub: hub, Sessions: live}
			if err := runtimeBackend.Bind(childID, childRuntime, childOwner); err != nil {
				t.Fatal(err)
			}
			metadata.Retire = runtimeBackend.RetireRuntimeSet
			dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: metadata}
			connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
			server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
			defer server.Close()
			candidate := openFixtureClient(t, strings.TrimPrefix(server.URL, "http://"))
			defer candidate.Close()
			cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
			cmd.Env = []string{"HOME=" + rustRoot, "GODDARD_DATA_DIR=" + rustRoot, "GODDARD_DEV_DATA_DIR=" + rustRoot, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + os.Getenv("PATH")}
			stdout, err := cmd.StdoutPipe()
			if err != nil {
				t.Fatal(err)
			}
			if err = cmd.Start(); err != nil {
				t.Fatal(err)
			}
			defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
			ready := make(chan string, 1)
			go func() {
				var v struct {
					Address string `json:"address"`
				}
				if json.NewDecoder(bufio.NewReader(stdout)).Decode(&v) != nil {
					ready <- ""
					return
				}
				ready <- v.Address
			}()
			var address string
			select {
			case address = <-ready:
				if address == "" {
					t.Fatal("Rust daemon failed to start")
				}
			case <-time.After(15 * time.Second):
				t.Fatal("Rust daemon startup timed out")
			}
			rust := openFixtureClient(t, address)
			defer rust.Close()
			id := "00000000-0000-4000-8006-000000000001"
			request := map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": []any{map[string]any{"session_id": fixtureID, "edit": map[string]any{"type": "rename", "title": "cold rename"}}}}}
			read := func(client *websocket.Conn) map[string]any {
				t.Helper()
				if err := client.WriteJSON(request); err != nil {
					t.Fatal(err)
				}
				for {
					var msg map[string]any
					if err := client.ReadJSON(&msg); err != nil {
						t.Fatal(err)
					}
					if msg["type"] == "response" && msg["requestId"] == id {
						return msg["outcome"].(map[string]any)
					}
				}
			}
			want := read(rust)
			if want["status"] != "ok" {
				t.Fatalf("Rust cold rename: %+v", want)
			}
			reply := want["payload"].(map[string]any)["sessions"].([]any)[0].(map[string]any)
			metadata.Now = func() uint64 { return uint64(reply["updated_at"].(float64)) }
			got := read(candidate)
			if !reflect.DeepEqual(want, got) {
				t.Fatalf("cold rename Rust=%+v Go=%+v", want, got)
			}
			var content string
			err = goDB.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, fixtureID).Scan(&content)
			if mode == "malformed" && (err != nil || content != "{") {
				t.Fatalf("detail changed: %q %v", content, err)
			}
			if mode == "missing" && !errors.Is(err, sql.ErrNoRows) {
				t.Fatalf("missing detail created: %q %v", content, err)
			}
			var text string
			if err = goDB.QueryRowContext(ctx, `SELECT content FROM messages WHERE id=?`, "00000000-0000-4000-8000-000000000003").Scan(&text); err != nil || text != "hello <世界> 😀" {
				t.Fatalf("transcript changed: %q %v", text, err)
			}
			if mode == "valid" {
				id = "00000000-0000-4000-8006-000000000002"
				request = map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": []any{map[string]any{"session_id": fixtureID, "edit": map[string]any{"type": "workspace", "workspace": map[string]any{"kind": "worktree", "path": "/fixture-worktree"}, "moved_from": "/fixture"}}}}}
				want = read(rust)
				if want["status"] != "ok" {
					t.Fatalf("Rust workspace move: %+v", want)
				}
				reply = want["payload"].(map[string]any)["sessions"].([]any)[0].(map[string]any)
				metadata.Now = func() uint64 { return uint64(reply["updated_at"].(float64)) }
				got = read(candidate)
				if !reflect.DeepEqual(want, got) {
					t.Fatalf("cold-to-loaded workspace Rust=%+v Go=%+v", want, got)
				}
			}
			if mode == "missing" {
				id = "00000000-0000-4000-8006-000000000007"
				request = map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": []any{map[string]any{"session_id": fixtureID, "edit": map[string]any{"type": "workspace", "workspace": map[string]any{"kind": "worktree", "path": "/fixture-worktree"}, "moved_from": "/fixture"}}}}}
				want = read(rust)
				if want["status"] != "ok" {
					t.Fatalf("Rust missing-detail move: %+v", want)
				}
				reply = want["payload"].(map[string]any)["sessions"].([]any)[0].(map[string]any)
				metadata.Now = func() uint64 { return uint64(reply["updated_at"].(float64)) }
				got = read(candidate)
				if !reflect.DeepEqual(want, got) {
					t.Fatalf("missing-detail move Rust=%+v Go=%+v", want, got)
				}
				probe, err := sql.Open("sqlite3", filepath.Join(rustRoot, "app.db")+"?_busy_timeout=5000")
				if err != nil {
					t.Fatal(err)
				}
				var details, messages, entries, sessions int
				if err = probe.QueryRow(`SELECT (SELECT count(*) FROM session_details WHERE session_id=?),(SELECT count(*) FROM messages WHERE session_id=?),(SELECT count(*) FROM transcript_entries WHERE session_id=?),(SELECT count(*) FROM sessions WHERE id=?)`, fixtureID, fixtureID, fixtureID, fixtureID).Scan(&details, &messages, &entries, &sessions); err != nil {
					t.Fatal(err)
				}
				_ = probe.Close()
				if details != 0 || messages != 0 || entries != 0 || sessions != 0 {
					t.Fatalf("Rust retained missing-detail rows: %d %d %d %d", details, messages, entries, sessions)
				}
				if err = goDB.QueryRow(`SELECT (SELECT count(*) FROM session_details WHERE session_id=?),(SELECT count(*) FROM messages WHERE session_id=?),(SELECT count(*) FROM transcript_entries WHERE session_id=?),(SELECT count(*) FROM sessions WHERE id=?)`, fixtureID, fixtureID, fixtureID, fixtureID).Scan(&details, &messages, &entries, &sessions); err != nil || details != 0 || messages != 0 || entries != 0 || sessions != 0 {
					t.Fatalf("Go retained missing-detail rows: %d %d %d %d %v", details, messages, entries, sessions, err)
				}
			}
			if mode == "malformed" {
				id = "00000000-0000-4000-8006-000000000003"
				request = map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": []any{map[string]any{"session_id": fixtureID, "edit": map[string]any{"type": "workspace", "workspace": map[string]any{"kind": "worktree", "path": "/fixture-worktree"}, "moved_from": "/fixture"}}}}}
				if want, got = read(rust), read(candidate); want["status"] != "error" || got["status"] != "error" {
					t.Fatalf("malformed workspace Rust=%+v Go=%+v", want, got)
				}
				id = "00000000-0000-4000-8006-000000000004"
				request = map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": []any{map[string]any{"session_id": fixtureID, "edit": map[string]any{"type": "rename", "title": "retry rename"}}}}}
				want = read(rust)
				if want["status"] != "ok" {
					t.Fatalf("Rust rename retry: %+v", want)
				}
				reply = want["payload"].(map[string]any)["sessions"].([]any)[0].(map[string]any)
				metadata.Now = func() uint64 { return uint64(reply["updated_at"].(float64)) }
				got = read(candidate)
				if !reflect.DeepEqual(want, got) {
					t.Fatalf("rename after failed hydration Rust=%+v Go=%+v", want, got)
				}
			}
			id = "00000000-0000-4000-8006-000000000005"
			request = map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "updateTaskMetadata", "updates": []any{map[string]any{"session_id": fixtureID, "edit": map[string]any{"type": "archive", "archived_at": uint64(9999999999)}}}}}
			want = read(rust)
			if want["status"] != "ok" {
				t.Fatalf("Rust cold archive: %+v", want)
			}
			reply = want["payload"].(map[string]any)["sessions"].([]any)[0].(map[string]any)
			metadata.Now = func() uint64 { return uint64(reply["updated_at"].(float64)) }
			got = read(candidate)
			if !reflect.DeepEqual(want, got) {
				t.Fatalf("cold archive Rust=%+v Go=%+v", want, got)
			}
			if childOwner.closed.Load() != 1 {
				t.Fatal("side chat runtime was not detached")
			}
			if err := runtimeBackend.Bind(childID, childRuntime, &retirementOwner{stopFixture: stopFixture{task: childID}}); err == nil {
				t.Fatal("removed side chat runtime was rebound")
			}
			if removed, err := live.SessionRemoved("00000000-0000-4000-8000-000000000007"); err != nil || !removed {
				t.Fatalf("side chat not fenced: %v", err)
			}
			for _, target := range []*websocket.Conn{rust, candidate} {
				child := requestHydration(t, target, "00000000-0000-4000-8000-000000000007", "00000000-0000-4000-8006-000000000006")
				if child["payload"].(map[string]any)["session"] != nil {
					t.Fatalf("cold side chat retained: %+v", child)
				}
			}
		})
	}
}

func TestRustReloadsGoSubmittedPrompt(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon executable")
	}
	ctx := context.Background()
	root := t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	const messageID = "00000000-0000-4000-8000-000000000010"
	const turnID = "00000000-0000-4000-8000-000000000014"
	prompt := storage.SubmittedPrompt{Message: "queued follow-up", MessageID: messageID, TurnID: turnID, Hidden: true, Presentation: &storage.PromptPresentation{FromDurableQueue: true}}
	if err = live.RecordPromptSubmitted(ctx, fixtureID, prompt, 100, 100000); err != nil {
		t.Fatal(err)
	}
	// The experimental Go table must not prevent the older Rust daemon from
	// opening the database or erase an intent it does not yet understand.
	if _, err = db.ExecContext(ctx, `CREATE TABLE go_stable_submission_intents (submit_command_id TEXT PRIMARY KEY, permit_command_id TEXT NOT NULL UNIQUE, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, message_id TEXT NOT NULL, submission_json TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('attempting','recorded')), receipt_json TEXT, UNIQUE(task_id,message_id))`); err != nil {
		t.Fatal(err)
	}
	if _, err = db.ExecContext(ctx, `INSERT INTO go_stable_submission_intents VALUES(?,?,?,?,?,?,?,?,'attempting',NULL)`, "command", "permit", fixtureID, "instance", "runtime", 1, messageID, `{}`); err != nil {
		t.Fatal(err)
	}
	if err = db.Close(); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	ready := make(chan string, 1)
	go func() {
		var v struct {
			Address string `json:"address"`
		}
		if json.NewDecoder(bufio.NewReader(stdout)).Decode(&v) != nil {
			ready <- ""
			return
		}
		ready <- v.Address
	}()
	var address string
	select {
	case address = <-ready:
		if address == "" {
			t.Fatal("Rust daemon failed to start")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon startup timed out")
	}
	client := openFixtureClient(t, address)
	defer client.Close()
	hydrated := requestHydration(t, client, fixtureID, "00000000-0000-4000-8000-000000000031")
	session := hydrated["payload"].(map[string]any)["session"].(map[string]any)
	messages := session["messages"].([]any)
	last := messages[len(messages)-1].(map[string]any)
	if last["id"] != messageID || last["turn_id"] != turnID || last["content"] != "queued follow-up" || last["hidden"] != true {
		t.Fatalf("Rust read prompt: %+v", last)
	}
	turns := session["turns"].([]any)
	turn := turns[len(turns)-1].(map[string]any)
	if turn["id"] != turnID || turn["status"] != "running" {
		t.Fatalf("Rust read turn: %+v", turn)
	}
	if queued, ok := session["queued_messages"].([]any); ok && len(queued) != 0 {
		t.Fatalf("Rust read consumed queue: %+v", queued)
	}
	checkDB, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer checkDB.Close()
	var count int
	if err = checkDB.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_submission_intents WHERE submit_command_id='command'`).Scan(&count); err != nil || count != 1 {
		t.Fatalf("Rust did not preserve intent table: count=%d err=%v", count, err)
	}
}

func TestRustReloadsGoUserStop(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon executable")
	}
	ctx := context.Background()
	root := t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	const messageID = "00000000-0000-4000-8000-000000000010"
	const turnID = "00000000-0000-4000-8000-000000000014"
	prompt := storage.SubmittedPrompt{Message: "queued follow-up", MessageID: messageID, TurnID: turnID, Presentation: &storage.PromptPresentation{FromDurableQueue: true}}
	if err = live.RecordPromptSubmitted(ctx, fixtureID, prompt, 100, 100000); err != nil {
		t.Fatal(err)
	}
	if err = live.RecordUserStop(ctx, fixtureID, 101, storage.StopLabels{Stopped: "Stopped", BeforeStart: "Stopped before start"}, func() (string, error) { return "00000000-0000-4000-8000-000000000015", nil }); err != nil {
		t.Fatal(err)
	}
	if err = db.Close(); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	ready := make(chan string, 1)
	go func() {
		var value struct {
			Address string `json:"address"`
		}
		if json.NewDecoder(bufio.NewReader(stdout)).Decode(&value) != nil {
			ready <- ""
			return
		}
		ready <- value.Address
	}()
	var address string
	select {
	case address = <-ready:
		if address == "" {
			t.Fatal("Rust daemon failed to start")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon startup timed out")
	}
	client := openFixtureClient(t, address)
	defer client.Close()
	hydrated := requestHydration(t, client, fixtureID, "00000000-0000-4000-8000-000000000031")
	session := hydrated["payload"].(map[string]any)["session"].(map[string]any)
	turns := session["turns"].([]any)
	last := turns[len(turns)-1].(map[string]any)
	if last["id"] != turnID || last["status"] != "interrupted" || last["interruption"] != "you" || session["status"] != "idle" {
		t.Fatalf("Rust read stop: %+v status=%v", last, session["status"])
	}
	messages := session["messages"].([]any)
	notice := messages[len(messages)-1].(map[string]any)
	marker, ok := notice["notice"].(map[string]any)
	if !ok || marker["type"] != "status" || marker["kind"] != "stopped" || notice["content"] != "Stopped before start" {
		t.Fatalf("Rust read stop notice: %+v", notice)
	}
}
