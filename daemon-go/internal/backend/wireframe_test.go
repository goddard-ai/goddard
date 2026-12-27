package backend

import (
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

const testWireframe = `<head><meta name="goddard-wireframe-version" content="1"><meta name="goddard-wireframe-id" content="tasks"></head><main data-wireframe-screen="list"><button data-wireframe-id="add"> Add   task </button></main>`

func wireframeBackend(t *testing.T, root, project string) *WireframeBackend {
	t.Helper()
	db := seedHydrationDB(t, root, true, false, false, false)
	t.Cleanup(func() { db.Close() })
	if _, err := db.Exec("UPDATE projects SET path=?", project); err != nil {
		t.Fatal(err)
	}
	sessions, err := storage.LoadLiveSessions(t.Context(), db)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	return &WireframeBackend{DB: db, Root: root, Sessions: sessions, Hub: hub, ReadSettings: func() ([]byte, error) {
		return []byte(`{"agent_tools_enabled":true,"wireframes_experiment_enabled":true}`), nil
	}}
}
func wireframeCall(t *testing.T, b *WireframeBackend, agent string, cmd map[string]any) map[string]any {
	t.Helper()
	raw, _ := json.Marshal(cmd)
	out, err := b.Handle(t.Context(), transport.Request{SessionID: fixtureID, Command: raw}, agent)
	if err != nil {
		t.Fatal(err)
	}
	var response map[string]any
	if err := json.Unmarshal(out, &response); err != nil {
		t.Fatal(err)
	}
	return response
}
func TestWireframeCommentsRoundTripRust(t *testing.T) {
	root, project := t.TempDir(), t.TempDir()
	b := wireframeBackend(t, root, project)
	path := "tasks.wireframe.html"
	write := func(content string) {
		if err := os.WriteFile(filepath.Join(project, path), []byte(content), 0600); err != nil {
			t.Fatal(err)
		}
	}
	write(testWireframe)
	add := map[string]any{"type": "add", "key": "first", "body": "Review <A> & B\u2028", "screen": "list", "anchor": "add"}
	cmd := map[string]any{"type": "wireframeComments", "path": path, "operation": add}
	first := wireframeCall(t, b, "", cmd)
	page := func(r map[string]any) map[string]any { return r["payload"].(map[string]any)["page"].(map[string]any) }
	thread := func(r map[string]any) map[string]any { return page(r)["threads"].([]any)[0].(map[string]any) }
	id := thread(first)["id"]
	if thread(first)["label"] != "Add task" {
		t.Fatal(first)
	}
	rustRoot := t.TempDir()
	if _, err := b.DB.Exec("VACUUM INTO ?", filepath.Join(rustRoot, "app.db")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(rustRoot, "settings.json"), []byte(`{"wireframes_experiment_enabled":true,"agent_tools_enabled":true}`), 0600); err != nil {
		t.Fatal(err)
	}
	_, rust := worktreeOracleClientsIn(t, b, rustRoot)
	n := 0
	call := func() map[string]any {
		t.Helper()
		n++
		rid := fmt.Sprintf("00000000-0000-4000-8000-%012d", n+400)
		if err := rust.WriteJSON(map[string]any{"type": "request", "requestId": rid, "sessionId": fixtureID, "runtimeId": fixtureID, "command": cmd}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := rust.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == rid {
				return msg["outcome"].(map[string]any)
			}
		}
	}
	if got := call(); !reflect.DeepEqual(got, first) {
		t.Fatalf("Rust %v Go %v", got, first)
	}
	write(strings.ReplaceAll(testWireframe, "data-wireframe-id", "data-old-id"))
	cmd["revision"] = page(first)["revision"]
	if want, got := call(), wireframeCall(t, b, "", cmd); !reflect.DeepEqual(want, got) {
		t.Fatalf("retry after removal: Rust %v Go %v", want, got)
	}
	cmd["operation"] = map[string]any{"type": "reply", "key": "second", "thread": id, "body": "Ready"}
	reply := call()
	if reply["status"] != "ok" {
		t.Fatal(reply)
	}
	// Copy only the committed discussion back from the isolated Rust daemon.
	db, err := sql.Open("sqlite3", "file:"+filepath.Join(rustRoot, "app.db")+"?mode=ro")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	var data string
	if err = db.QueryRow("SELECT data FROM wireframe_discussions").Scan(&data); err != nil {
		t.Fatal(err)
	}
	if _, err = b.DB.Exec("UPDATE wireframe_discussions SET data=?", data); err != nil {
		t.Fatal(err)
	}
	if got := wireframeCall(t, b, "", cmd); !reflect.DeepEqual(got, reply) {
		t.Fatalf("reply retry: Rust %v Go %v", reply, got)
	}
	cmd["operation"] = map[string]any{"type": "get", "thread": id}
	if thread(wireframeCall(t, b, fixtureID, cmd))["unread"] != true {
		t.Fatal("agent did not see unread user messages")
	}
	last := thread(reply)["messages"].([]any)[1].(map[string]any)["id"]
	cmd["operation"] = map[string]any{"type": "read", "thread": id, "message": last}
	if thread(wireframeCall(t, b, fixtureID, cmd))["unread"] != false {
		t.Fatal("read cursor failed")
	}
	for _, op := range []map[string]any{{"type": "resolve", "thread": id, "resolved": true}, {"type": "list", "offset": 0}, {"type": "get", "thread": id}} {
		cmd["operation"] = op
		if want, got := call(), wireframeCall(t, b, "", cmd); !reflect.DeepEqual(want, got) {
			t.Fatalf("%v Rust %v Go %v", op, want, got)
		}
	}
}

func TestWireframePreview(t *testing.T) {
	dir := t.TempDir()
	b := wireframeBackend(t, t.TempDir(), dir)
	sub, err := b.Hub.Subscribe(transport.Admission{Primary: true}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer b.Hub.Unsubscribe(sub)
	for path, text := range map[string]string{"test.wireframe.html": testWireframe, "test.wireframe.json": `{"version":1,"name":"Example","screens":[{"name":"s","width":80,"height":90,"root":{"type":"frame","children":[{"type":"text","text":"hello"}]}}]}`} {
		if err := os.WriteFile(filepath.Join(dir, path), []byte(text), 0600); err != nil {
			t.Fatal(err)
		}
		wireframeCall(t, b, fixtureID, map[string]any{"type": "agentWireframe", "path": path})
		select {
		case event := <-sub.Messages:
			if event.Type != "wireframePreviewRequested" {
				t.Fatal(event)
			}
		default:
			t.Fatal("missing preview")
		}
	}
	outside := filepath.Join(t.TempDir(), "outside")
	if err := os.WriteFile(outside, []byte(testWireframe), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(outside, filepath.Join(dir, "escape.wireframe.html")); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{"escape.wireframe.html", "../test.wireframe.html", "test.txt"} {
		raw, _ := json.Marshal(map[string]any{"type": "agentWireframe", "path": path})
		if _, err := b.Handle(t.Context(), transport.Request{Command: raw}, fixtureID); err == nil {
			t.Fatal(path)
		}
	}
	for _, extra := range []string{"<script></script>", `<p onclick="x">`, `<div data-wireframe-screen="list">`, "<template></template>", strings.Repeat("<p></p>", 2001)} {
		if _, err := parseWireframeHTML(testWireframe + extra); err == nil {
			t.Fatal("unsafe or invalid HTML accepted")
		}
	}
}

func TestWireframeDiscussionIdentity(t *testing.T) {
	dir := t.TempDir()
	b := wireframeBackend(t, t.TempDir(), dir)
	for _, file := range []string{"a.wireframe.html", "b.wireframe.html"} {
		if err := os.WriteFile(filepath.Join(dir, file), []byte(testWireframe), 0600); err != nil {
			t.Fatal(err)
		}
	}
	op := map[string]any{"type": "add", "screen": "list", "body": "Hello", "key": "0"}
	cmd := map[string]any{"type": "wireframeComments", "path": "./a.wireframe.html", "operation": op}
	reject := func(agent, reason string) {
		t.Helper()
		raw, _ := json.Marshal(cmd)
		if _, err := b.Handle(t.Context(), transport.Request{SessionID: fixtureID, Command: raw}, agent); err == nil || !strings.Contains(err.Error(), reason) {
			t.Fatalf("wanted %q got %v", reason, err)
		}
	}
	reject("00000000-0000-4000-8000-000000000099", "calling task")
	cmd["revision"] = "stale"
	reject("", "changed on disk")
	delete(cmd, "revision")
	sub, err := b.Hub.Subscribe(transport.Admission{Primary: true}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer b.Hub.Unsubscribe(sub)
	for i := range 11 {
		op["key"] = fmt.Sprint(i)
		wireframeCall(t, b, "", cmd)
		select {
		case msg := <-sub.Messages:
			if msg.Type != "wireframeCommentsChanged" {
				t.Fatal(msg)
			}
		default:
			t.Fatal("missing mutation event")
		}
	}
	op["body"] = "Changed"
	reject("", "idempotency key")
	cmd["operation"] = map[string]any{"type": "list"}
	cmd["path"] = "b.wireframe.html"
	reject("", "another file")
	if err := os.Remove(filepath.Join(dir, "a.wireframe.html")); err != nil {
		t.Fatal(err)
	}
	page := func() map[string]any {
		return wireframeCall(t, b, "", cmd)["payload"].(map[string]any)["page"].(map[string]any)
	}
	first := page()
	if first["nextOffset"] != float64(10) || len(first["threads"].([]any)) != 10 || first["path"] != "b.wireframe.html" {
		t.Fatal(first)
	}
	cmd["operation"] = map[string]any{"type": "list", "offset": 10}
	last := page()
	if last["nextOffset"] != nil || len(last["threads"].([]any)) != 1 {
		t.Fatal(last)
	}
	select {
	case <-sub.Messages:
		t.Fatal("read triggered a mutation event")
	default:
	}
}
