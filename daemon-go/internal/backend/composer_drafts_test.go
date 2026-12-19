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
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestComposerDraftBackendGate(t *testing.T) {
	b := &ComposerDraftBackend{Store: storage.NewComposerDraftStore(t.TempDir()), Enabled: func(context.Context) bool { return false }}
	r := transport.Request{Command: json.RawMessage(`{"type":"loadComposerDrafts"}`)}
	if _, err := b.Handle(context.Background(), r, ""); err == nil {
		t.Fatal("disabled drafts were accessible")
	}
	b.Enabled = func(context.Context) bool { return true }
	if _, err := b.Handle(context.Background(), r, "agent"); err == nil {
		t.Fatal("agent credential accessed drafts")
	}
}

func TestComposerDraftWireMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to the Rust daemon")
	}
	goRoot, rustRoot := t.TempDir(), t.TempDir()
	if err := os.WriteFile(filepath.Join(rustRoot, "settings.json"), []byte(`{"composer_drafts_experiment_enabled":true}`), 0600); err != nil {
		t.Fatal(err)
	}
	backend := &ComposerDraftBackend{Store: storage.NewComposerDraftStore(goRoot), Enabled: func(context.Context) bool { return true }}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	dispatch := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatch, Runtime: transport.NewRuntimeQueues(dispatch)}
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
		_ = json.NewDecoder(bufio.NewReader(stdout)).Decode(&v)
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
	sendAs := func(c *websocket.Conn, id, session string, command any) map[string]any {
		t.Helper()
		if err := c.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": session, "runtimeId": session, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := c.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] == "response" && response["requestId"] == id {
				return response["outcome"].(map[string]any)
			}
		}
	}
	send := func(c *websocket.Conn, id string, command any) map[string]any {
		t.Helper()
		return sendAs(c, id, fixtureID, command)
	}
	const sess = "00000000-0000-4000-8000-000000000011"
	const project = "00000000-0000-4000-8000-000000000012"
	commands := []any{
		map[string]any{"type": "loadComposerDrafts"},
		map[string]any{"type": "saveComposerDrafts", "generation": uint64(8), "drafts": map[string]any{"sessions": map[string]any{sess: map[string]any{"text": "draft 😀", "attachments": []any{map[string]any{"path": "/tmp/a", "mention": "a", "name": "a", "is_dir": false, "is_image": true, "blob_reference": "waku-blob:abc"}}, "annotations": []any{map[string]any{"id": 1, "message_id": sess, "spans": []any{map[string]any{"row": "message-1", "index": 0, "start": 0, "end": 2, "text": "hi", "block_break": false}}, "comment": "note"}}}}}},
		map[string]any{"type": "applyComposerDraftChanges", "changes": []any{map[string]any{"target": map[string]any{"type": "newSession", "projectId": project}, "draft": map[string]any{"text": "new task"}}}},
		map[string]any{"type": "saveComposerDrafts", "generation": uint64(8), "drafts": map[string]any{}},
		map[string]any{"type": "loadComposerDrafts"},
		map[string]any{"type": "applyComposerDraftChanges", "changes": []any{map[string]any{"target": map[string]any{"type": "session", "sessionId": sess}, "draft": map[string]any{}}}},
		map[string]any{"type": "loadComposerDrafts"},
		map[string]any{"type": "applyComposerDraftChanges", "changes": []any{map[string]any{"target": map[string]any{"type": "session", "sessionId": sess}, "draft": map[string]any{"text": "rich", "attachments": []any{map[string]any{"path": "/tmp/a", "mention": "a", "name": "a", "is_dir": false, "is_image": true, "blob_reference": "waku-blob:abc"}}, "annotations": []any{map[string]any{"id": 1, "message_id": sess, "spans": []any{map[string]any{"row": "message-1", "index": 0, "start": 0, "end": 2, "text": "hi", "block_break": false}}}}}}}},
	}
	for i, command := range commands {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", i+20)
		want, got := send(rust, id, command), send(candidate, id, command)
		if !reflect.DeepEqual(want, got) {
			t.Fatalf("command %d Rust=%+v Go=%+v", i, want, got)
		}
	}
	// A relaunched blank task has a new runtime identity. The desktop keys
	// its draft by project, while follow-ups belong to individual sessions.
	const other = "00000000-0000-4000-8000-000000000013"
	const relaunched = "00000000-0000-4000-8000-000000000014"
	for _, c := range []*websocket.Conn{rust, candidate} {
		update := map[string]any{"type": "applyComposerDraftChanges", "changes": []any{
			map[string]any{"target": map[string]any{"type": "session", "sessionId": other}, "draft": map[string]any{"text": "other follow-up"}},
		}}
		if response := sendAs(c, "00000000-0000-4000-8000-000000000091", other, update); response["status"] != "ok" {
			t.Fatalf("second session update: %+v", response)
		}
		response := sendAs(c, "00000000-0000-4000-8000-000000000092", relaunched, map[string]any{"type": "loadComposerDrafts"})
		payload, _ := response["payload"].(map[string]any)
		drafts, _ := payload["drafts"].(map[string]any)
		for _, want := range []struct{ group, key, text string }{
			{"new_sessions", project, "new task"}, {"sessions", sess, "rich"}, {"sessions", other, "other follow-up"},
		} {
			group, _ := drafts[want.group].(map[string]any)
			draft, _ := group[want.key].(map[string]any)
			if draft["text"] != want.text {
				t.Fatalf("draft %s/%s after relaunch: %+v", want.group, want.key, response)
			}
		}
	}
	rustFile, err := os.ReadFile(filepath.Join(rustRoot, "composer-drafts.json"))
	if err != nil {
		t.Fatal(err)
	}
	goFile, err := os.ReadFile(filepath.Join(goRoot, "composer-drafts.json"))
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(rustRoot, "composer-drafts.json"), goFile, 0600); err != nil {
		t.Fatal(err)
	}
	readID := "00000000-0000-4000-8000-000000000099"
	if want, got := send(rust, readID, map[string]any{"type": "loadComposerDrafts"}), send(candidate, readID, map[string]any{"type": "loadComposerDrafts"}); !reflect.DeepEqual(want, got) {
		t.Fatalf("Rust could not read Go drafts: Rust=%+v Go=%+v", want, got)
	}
	if err = os.WriteFile(filepath.Join(goRoot, "composer-drafts.json"), rustFile, 0600); err != nil {
		t.Fatal(err)
	}
	got, err := backend.Store.Load()
	if err != nil {
		t.Fatal(err)
	}
	var a, b any
	if json.Unmarshal(rustFile, &a) != nil || json.Unmarshal(got, &b) != nil || !reflect.DeepEqual(a, b) {
		t.Fatalf("Rust file did not round trip: %s %s", rustFile, got)
	}
}
