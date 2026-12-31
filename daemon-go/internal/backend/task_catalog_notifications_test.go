package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestTaskCatalogSaveNotificationsOverWebSocket(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	session, _, err := live.BeginSessionUpdate(ctx, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	projects, _ := live.CatalogSnapshot()
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	runtime := &StableRuntimeBackend{Hub: hub}
	metadata := &FixtureMetadataBackend{Sessions: live, Hub: hub, SaveGate: runtime.WithTaskStateSave, Projectless: storage.NewProjectlessStore(filepath.Join(root, "projects")), Blobs: storage.NewBlobStore(root), Now: func() uint64 { return 100 }}
	source := &LiveCatalogSource{Sessions: live, Boss: func(context.Context) (BossCatalogView, error) { return BossCatalogView{}, nil }}
	catalog := &CatalogBackend{Prepare: func(context.Context) error { return nil }, Snapshot: source.Snapshot, Fallback: metadata}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: catalog}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	address := strings.TrimPrefix(server.URL, "http://")
	writer := openFixtureClient(t, address)
	defer writer.Close()
	observer := openFixtureClient(t, address)
	defer observer.Close()
	requestCatalog(t, observer, "00000000-0000-4000-8000-000000000030")
	requestCatalog(t, writer, "00000000-0000-4000-8000-000000000031")
	send := func(id int, state map[string]json.RawMessage) {
		t.Helper()
		reqID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		command := map[string]any{"type": "saveTaskState", "projects": projects, "sessions": []any{state}, "liveSessionIds": []string{}, "sessionTails": []any{}}
		if err := writer.WriteJSON(map[string]any{"type": "request", "requestId": reqID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": command}); err != nil {
			t.Fatal(err)
		}
		var reply map[string]any
		if err := writer.ReadJSON(&reply); err != nil {
			t.Fatal(err)
		}
		if reply["type"] != "response" || reply["requestId"] != reqID || reply["outcome"].(map[string]any)["status"] != "ok" {
			t.Fatalf("save: %+v", reply)
		}
	}
	barrier := func(id int, wantChange bool) {
		t.Helper()
		reqID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		if err := observer.WriteJSON(map[string]any{"type": "request", "requestId": reqID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "loadTaskState"}}); err != nil {
			t.Fatal(err)
		}
		seen := false
		for {
			var message map[string]any
			if err := observer.ReadJSON(&message); err != nil {
				t.Fatal(err)
			}
			if message["type"] == "taskStateChanged" {
				if seen || !wantChange || message["revision"] != float64(1) {
					t.Fatalf("unexpected notification %+v", message)
				}
				seen = true
				continue
			}
			if message["type"] == "response" && message["requestId"] == reqID {
				break
			}
			t.Fatalf("unexpected message %+v", message)
		}
		if seen != wantChange {
			t.Fatalf("notification received %v, want %v", seen, wantChange)
		}
	}
	send(32, session)
	barrier(33, false)
	session["pinned_at"] = json.RawMessage(`77`)
	send(34, session)
	barrier(35, true)
	send(36, session)
	barrier(37, false)
}

// The Rust daemon is the wire-behavior oracle for this fixture-level port.
func TestRustTaskCatalogSaveNotificationsOverWebSocket(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to the Rust daemon")
	}
	root := t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	if err := db.Close(); err != nil {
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
			t.Fatal("Rust daemon did not start")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon timed out")
	}
	writer := openFixtureClient(t, address)
	defer writer.Close()
	observer := openFixtureClient(t, address)
	defer observer.Close()
	catalog := requestCatalog(t, observer, "00000000-0000-4000-8000-000000000040")
	requestCatalog(t, writer, "00000000-0000-4000-8000-000000000041")
	projects := catalog["payload"].(map[string]any)["projects"]
	hydrated := requestHydration(t, writer, fixtureID, "00000000-0000-4000-8000-000000000042")
	session := hydrated["payload"].(map[string]any)["session"].(map[string]any)
	send := func(id int) {
		t.Helper()
		reqID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		command := map[string]any{"type": "saveTaskState", "projects": projects, "sessions": []any{session}, "liveSessionIds": []string{}, "sessionTails": []any{}}
		if err := writer.WriteJSON(map[string]any{"type": "request", "requestId": reqID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var reply map[string]any
			if err := writer.ReadJSON(&reply); err != nil {
				t.Fatal(err)
			}
			if reply["type"] == "response" && reply["requestId"] == reqID {
				if reply["outcome"].(map[string]any)["status"] != "ok" {
					t.Fatalf("save: %+v", reply)
				}
				return
			}
		}
	}
	barrier := func(id int, wantChange bool) {
		t.Helper()
		reqID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		if err := observer.WriteJSON(map[string]any{"type": "request", "requestId": reqID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "loadTaskState"}}); err != nil {
			t.Fatal(err)
		}
		seen := false
		for {
			var message map[string]any
			if err := observer.ReadJSON(&message); err != nil {
				t.Fatal(err)
			}
			if message["type"] == "taskStateChanged" {
				if seen || !wantChange || message["revision"] != float64(1) {
					t.Fatalf("unexpected notification %+v", message)
				}
				seen = true
				continue
			}
			if message["type"] == "response" && message["requestId"] == reqID {
				break
			}
			t.Fatalf("unexpected message %+v", message)
		}
		if seen != wantChange {
			t.Fatalf("notification received %v, want %v", seen, wantChange)
		}
	}
	send(43)
	barrier(44, false)
	session["pinned_at"] = 77
	send(45)
	barrier(46, true)
	send(47)
	barrier(48, false)
}

// Mirrors Rust task_metadata_incognito_adoption_keeps_the_client_high_water.
func TestIncognitoMetadataAdoption(t *testing.T) {
	ctx, root := t.Context(), t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	session, _, err := live.BeginSessionUpdate(ctx, fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	const privateID = "00000000-0000-4000-8000-000000000099"
	session["id"] = json.RawMessage(`"` + privateID + `"`)
	session["incognito"] = json.RawMessage("true")
	session["metadata_revision"] = json.RawMessage("17")
	projects, _ := live.CatalogSnapshot()
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	runtime := &StableRuntimeBackend{Hub: hub}
	metadata := &FixtureMetadataBackend{Sessions: live, Hub: hub, SaveGate: runtime.WithTaskStateSave, Projectless: storage.NewProjectlessStore(filepath.Join(root, "projects")), Blobs: storage.NewBlobStore(root), Now: func() uint64 { return 100 }}
	check := func(command any, revision int) {
		t.Helper()
		data, err := json.Marshal(command)
		if err != nil {
			t.Fatal(err)
		}
		reply, err := metadata.Handle(ctx, transport.Request{Command: data}, "")
		if err != nil {
			t.Fatal(err)
		}
		var response struct {
			Payload struct {
				Sessions []struct {
					Revision int `json:"metadata_revision"`
					Title    string
				}
			}
		}
		if err = json.Unmarshal(reply, &response); err != nil || len(response.Payload.Sessions) != 1 || response.Payload.Sessions[0].Revision != revision || revision == 18 && response.Payload.Sessions[0].Title != "Private name" {
			t.Fatalf("metadata acknowledgement: %s", reply)
		}
		var count int
		if err = db.QueryRowContext(ctx, "SELECT COUNT(*) FROM sessions WHERE id=?", privateID).Scan(&count); err != nil || count != 0 {
			t.Fatalf("private session persisted: %d %v", count, err)
		}
	}
	check(map[string]any{"type": "saveTaskState", "projects": projects, "sessions": []any{session}, "liveSessionIds": []string{privateID}, "sessionTails": []any{}}, 17)
	check(map[string]any{"type": "updateTaskMetadata", "updates": []any{map[string]any{"session_id": privateID, "edit": map[string]any{"type": "rename", "title": "Private name"}}}}, 18)
}
