package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	osexec "os/exec"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/gorilla/websocket"
)

// This oracle uses an isolated Rust daemon to write its own Boss database,
// then compares the reconstructed store with the daemon's human Boss view.
func TestSnapshotMatchesRustBossView(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to the Rust daemon executable")
	}
	root := t.TempDir()
	if err := os.WriteFile(filepath.Join(root, "settings.json"), []byte(`{"boss_experiment_enabled":true}`), 0600); err != nil {
		t.Fatal(err)
	}
	cmd := osexec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	ready := make(chan string, 1)
	go func() {
		var message struct {
			Address string `json:"address"`
		}
		if json.NewDecoder(stdout).Decode(&message) != nil {
			ready <- ""
			return
		}
		ready <- message.Address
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
	conn, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(10 * time.Second))
	const id = "00000000-0000-4000-8000-000000000001"
	if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-token", "clientId": id}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err = conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello: %v %v", hello, err)
	}
	request := func(operation map[string]any, requestID string) map[string]any {
		t.Helper()
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "boss", "operation": operation}}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := conn.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] == "response" && response["requestId"] == requestID {
				outcome, ok := response["outcome"].(map[string]any)
				if !ok || outcome["status"] != "ok" {
					t.Fatalf("Boss request %s: %v", requestID, response)
				}
				return outcome["payload"].(map[string]any)
			}
		}
	}
	request(map[string]any{"type": "instructionPin", "action": map[string]any{"type": "pin", "instruction": "Keep the fixture deterministic.", "retireWhen": "The test finishes."}}, "00000000-0000-4000-8000-000000000002")
	view := request(map[string]any{"type": "view"}, "00000000-0000-4000-8000-000000000003")
	result, ok := view["result"].(map[string]any)
	if !ok {
		t.Fatalf("unexpected Boss view: %v", view)
	}
	state, ok := result["state"].(map[string]any)
	if !ok {
		t.Fatalf("unexpected Boss state: %v", result)
	}
	if len(state["personas"].([]any)) == 0 || len(state["instructionPins"].([]any)) != 1 {
		t.Fatalf("Rust fixture missing expected records: %v", state)
	}
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?mode=ro")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	raw, revision, err := ReadSnapshot(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	var actual map[string]any
	if err = json.Unmarshal(raw, &actual); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(actual, state) {
		want, _ := json.Marshal(state)
		t.Fatalf("snapshot differs from Rust view\nGo: %s\nRust: %s", raw, want)
	}
	// Stop the single Rust owner, change a valid persisted pin in Go, then
	// reopen the same isolated data with Rust and read it over the protocol.
	_ = conn.Close()
	_ = cmd.Process.Kill()
	_ = cmd.Wait()
	_ = db.Close()
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	var edited map[string]any
	if err = decoder.Decode(&edited); err != nil {
		t.Fatal(err)
	}
	pins := edited["instructionPins"].([]any)
	pins[0].(map[string]any)["instruction"] = "Changed by Go; preserved by Rust."
	const bossSession = "00000000-0000-4000-8000-000000000005"
	edited["sessionId"] = bossSession
	projectID := edited["identity"].(map[string]any)["id"].(string)
	changed, err := json.Marshal(edited)
	if err != nil {
		t.Fatal(err)
	}
	db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000&_journal_mode=WAL&_synchronous=FULL")
	if err != nil {
		t.Fatal(err)
	}
	unchangedRevision, err := SaveSnapshot(context.Background(), db, &revision, raw)
	if err != nil || unchangedRevision != revision {
		t.Fatalf("unchanged Rust snapshot bumped revision: %d, %v", unchangedRevision, err)
	}
	columns := storage.SessionColumns{ID: bossSession, ProjectID: projectID, Title: "Boss fixture", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 1, BossManaged: true}
	session, err := storage.ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(session, "detail_loaded")
	session["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000007", "role": "user", "content": "Go-written message", "created_at": 3, "streaming": false}}
	sessionJSON, err := json.Marshal(session)
	if err != nil {
		t.Fatal(err)
	}
	var sessionFields map[string]json.RawMessage
	if err = json.Unmarshal(sessionJSON, &sessionFields); err != nil {
		t.Fatal(err)
	}
	batch, err := storage.PrepareIndexedNewSessionWrite(columns, sessionFields)
	if err != nil {
		t.Fatal(err)
	}
	newRevision, err := SaveSnapshotWithSession(context.Background(), db, &revision, changed, func(ctx context.Context, conn *sql.Conn) error {
		return batch.Write(ctx, conn)
	})
	if err != nil || newRevision != revision+1 {
		t.Fatalf("Go write: revision %d, %v", newRevision, err)
	}
	if err = db.Close(); err != nil {
		t.Fatal(err)
	}
	cmd = osexec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + os.Getenv("PATH")}
	stdout, err = cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	go func() {
		var message struct {
			Address string `json:"address"`
		}
		if json.NewDecoder(stdout).Decode(&message) != nil {
			ready <- ""
			return
		}
		ready <- message.Address
	}()
	select {
	case address = <-ready:
		if address == "" {
			t.Fatal("Rust restart failed")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust restart timed out")
	}
	conn, _, err = websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(10 * time.Second))
	if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-token", "clientId": id}); err != nil {
		t.Fatal(err)
	}
	if err = conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("restart hello: %v %v", hello, err)
	}
	view = request(map[string]any{"type": "view"}, "00000000-0000-4000-8000-000000000004")
	result, ok = view["result"].(map[string]any)
	if !ok {
		t.Fatalf("unexpected restarted Boss view: %v", view)
	}
	state, ok = result["state"].(map[string]any)
	want, _ := json.Marshal(edited)
	got, _ := json.Marshal(state)
	if !ok || !bytes.Equal(got, want) {
		t.Fatalf("Rust restart differs after Go write\nRust: %s\nGo: %s", got, want)
	}
	if err = conn.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000006", "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "loadTaskState"}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err = conn.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] != "response" || response["requestId"] != "00000000-0000-4000-8000-000000000006" {
			continue
		}
		outcome := response["outcome"].(map[string]any)
		if outcome["status"] != "ok" {
			t.Fatalf("load task state: %v", outcome)
		}
		payload := outcome["payload"].(map[string]any)
		found := false
		for _, item := range payload["sessions"].([]any) {
			if item.(map[string]any)["id"] == bossSession {
				found = true
			}
		}
		if !found {
			t.Fatal("Rust did not load the Go-committed Boss session")
		}
		break
	}

}
