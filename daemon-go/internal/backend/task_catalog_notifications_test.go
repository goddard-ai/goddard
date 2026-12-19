package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"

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
