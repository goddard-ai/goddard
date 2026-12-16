package backend

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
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

func seedHydrationDB(t *testing.T, root string) *sql.DB {
	t.Helper()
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
	detail["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "hello", "created_at": 3, "streaming": false}}
	encoded, err := json.Marshal(detail)
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	prepared, err := storage.PrepareNewSessionWrite(columns, fields)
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
	if err := conn.Close(); err != nil {
		t.Fatal(err)
	}
	return db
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
	t.Run("unconverted", func(t *testing.T) { testHydrationBackendOverWebSocketMatchesRust(t, false) })
	t.Run("go_index", func(t *testing.T) { testHydrationBackendOverWebSocketMatchesRust(t, true) })
}

func testHydrationBackendOverWebSocketMatchesRust(t *testing.T, goIndex bool) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon executable")
	}
	goRoot, rustRoot := t.TempDir(), t.TempDir()
	goDB := seedHydrationDB(t, goRoot)
	defer goDB.Close()
	rustDB := seedHydrationDB(t, rustRoot)
	if goIndex {
		columns := storage.SessionColumns{ID: fixtureID, ProjectID: fixtureProject, Title: "Task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
		header, err := storage.ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		delete(header, "messages")
		delete(header, "transcript_blocks")
		delete(header, "turns")
		delete(header, "queued_messages")
		headerJSON, err := json.Marshal(header)
		if err != nil {
			t.Fatal(err)
		}
		index, err := storage.PrepareTranscriptIndex(storage.TranscriptIndexInput{SessionID: fixtureID, QueuedMessages: `[]`, SessionHeader: string(headerJSON), MessageCount: 1, Entries: []storage.TranscriptIndexEntry{{ID: "00000000-0000-4000-8000-000000000003", Kind: "message", AfterMessage: 0, Fingerprint: 0}}})
		if err != nil {
			t.Fatal(err)
		}
		dbConn, err := rustDB.Conn(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		if _, err = dbConn.ExecContext(context.Background(), "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if revision, err := index.Write(context.Background(), dbConn); err != nil || revision != 1 {
			t.Fatalf("Go index write: %d %v", revision, err)
		}
		if _, err = dbConn.ExecContext(context.Background(), "COMMIT"); err != nil {
			t.Fatal(err)
		}
		dbConn.Close()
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
	catalogBackend := &CatalogBackend{Prepare: func(context.Context) error { return nil }, Snapshot: source.Snapshot, Fallback: backend}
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

	for i, id := range []string{fixtureID, "00000000-0000-4000-8000-000000000099"} {
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", i+10)
		expected := requestHydration(t, rust, id, requestID)
		actual := requestHydration(t, candidate, id, requestID)
		if !reflect.DeepEqual(expected, actual) {
			t.Fatalf("Rust %+v Go %+v", expected, actual)
		}
	}
	if err := rust.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000022", "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "readTranscriptWindow", "request": map[string]any{"sessionId": fixtureID, "target": map[string]any{"kind": "latest"}}}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err := rust.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] != "response" || response["requestId"] != "00000000-0000-4000-8000-000000000022" {
			continue
		}
		outcome := response["outcome"].(map[string]any)
		if outcome["status"] != "ok" {
			t.Fatalf("Rust transcript conversion: %v", outcome)
		}
		payload := outcome["payload"].(map[string]any)
		window, ok := payload["window"].(map[string]any)
		if !ok || window["converted"] != true || window["messageCount"] != float64(1) || window["entryCount"] != float64(1) {
			t.Fatalf("Rust transcript conversion: %v", payload)
		}
		entries, _ := json.Marshal(window["entries"])
		if !strings.Contains(string(entries), "hello") {
			t.Fatalf("Rust transcript lost message: %s", entries)
		}
		break
	}
	rustAfter := requestCatalog(t, rust, "00000000-0000-4000-8000-000000000021")
	goAfter := requestCatalog(t, candidate, "00000000-0000-4000-8000-000000000021")
	if !reflect.DeepEqual(rustAfter, goAfter) {
		t.Fatalf("Rust catalog after hydration %+v Go %+v", rustAfter, goAfter)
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
