package main

import (
	"bufio"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"runtime"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestScratchWireMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	goRoot, migrations := prepareFixture(t)
	rustRoot, _ := prepareFixture(t)
	rustProjectPath := filepath.Join(rustRoot, ".goddard", "projects", "parity-task")
	createdAt := time.Now().Unix()
	db, err := sql.Open("sqlite3", filepath.Join(rustRoot, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(`UPDATE projects SET path=?,created_at=? WHERE id=?`, rustProjectPath, createdAt, fixtureProject); err != nil {
		t.Fatal(err)
	}
	if err = db.Close(); err != nil {
		t.Fatal(err)
	}
	const stalePool = "00000000-0000-4000-8000-000000000088"
	const stagedPool = "00000000000040008000000000000089"
	for _, root := range []string{goRoot, rustRoot} {
		for _, id := range []string{fixtureSession, stalePool, stagedPool, "unrelated"} {
			if err := os.MkdirAll(filepath.Join(root, "scratch", id), 0755); err != nil {
				t.Fatal(err)
			}
		}
		for _, id := range []string{fixtureSession, stalePool} {
			for _, dir := range []string{filepath.Join(root, "plan-delivery", id), filepath.Join(root, "agent", id, "approved-plans")} {
				if err := os.MkdirAll(dir, 0755); err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(filepath.Join(dir, "plan.md"), []byte("synthetic"), 0600); err != nil {
					t.Fatal(err)
				}
			}
		}
	}
	_, goOut := startFixture(t, goRoot, migrations)
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + rustRoot, "GODDARD_DATA_DIR=" + rustRoot, "GODDARD_DEV_DATA_DIR=" + rustRoot, "GODDARD_DAEMON_TOKEN=fixture-secret", "PATH=" + os.Getenv("PATH")}
	rustOut, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	ready := func(decoder *json.Decoder) string {
		t.Helper()
		ch := make(chan string, 1)
		go func() {
			var v struct {
				Address string `json:"address"`
			}
			_ = decoder.Decode(&v)
			ch <- v.Address
		}()
		select {
		case address := <-ch:
			if address == "" {
				t.Fatal("daemon did not start")
			}
			return address
		case <-time.After(15 * time.Second):
			t.Fatal("daemon readiness timeout")
			return ""
		}
	}
	connect := func(address string) *websocket.Conn {
		t.Helper()
		c, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		_ = c.SetReadDeadline(time.Now().Add(10 * time.Second))
		if err = c.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
			t.Fatal(err)
		}
		var msg map[string]any
		if err = c.ReadJSON(&msg); err != nil || msg["type"] != "hello" {
			t.Fatalf("hello: %+v %v", msg, err)
		}
		return c
	}
	goClient := connect(ready(json.NewDecoder(bufio.NewReader(goOut))))
	defer goClient.Close()
	rustClient := connect(ready(json.NewDecoder(bufio.NewReader(rustOut))))
	defer rustClient.Close()
	for _, root := range []string{goRoot, rustRoot} {
		for _, dir := range []string{filepath.Join(root, "plan-delivery", stalePool), filepath.Join(root, "agent", stalePool, "approved-plans")} {
			if _, err := os.Stat(dir); !os.IsNotExist(err) {
				t.Fatalf("stale generated plans retained: %v", err)
			}
		}
		for _, dir := range []string{filepath.Join(root, "plan-delivery", fixtureSession), filepath.Join(root, "agent", fixtureSession, "approved-plans")} {
			if _, err := os.Stat(filepath.Join(dir, "plan.md")); err != nil {
				t.Fatalf("live generated plans lost: %v", err)
			}
		}
	}
	for _, root := range []string{goRoot, rustRoot} {
		deadline := time.Now().Add(5 * time.Second)
		for {
			_, staleErr := os.Stat(filepath.Join(root, "scratch", stalePool))
			_, stageErr := os.Stat(filepath.Join(root, "scratch", stagedPool))
			if os.IsNotExist(staleErr) && os.IsNotExist(stageErr) {
				break
			}
			if time.Now().After(deadline) {
				t.Fatalf("startup sweep incomplete for %s: %v %v", root, staleErr, stageErr)
			}
			time.Sleep(10 * time.Millisecond)
		}
		for _, id := range []string{fixtureSession, "unrelated"} {
			if _, err := os.Stat(filepath.Join(root, "scratch", id)); err != nil {
				t.Fatalf("startup sweep lost %s: %v", id, err)
			}
		}
	}
	send := func(c *websocket.Conn, id string, operation map[string]any) map[string]any {
		t.Helper()
		if err := c.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "agentScratch", "operation": operation}}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := c.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == id {
				return msg["outcome"].(map[string]any)
			}
		}
	}
	for i, operation := range []map[string]any{{"type": "list"}, {"type": "get", "name": "cache"}, {"type": "get", "name": "fixtures"}, {"type": "list"}, {"type": "get"}, {"type": "get", "name": "../escape"}} {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", 700+i)
		want, got := send(rustClient, id, operation), send(goClient, id, operation)
		if want["status"] != got["status"] {
			t.Fatalf("operation %+v: Rust=%+v Go=%+v", operation, want, got)
		}
		if want["status"] != "ok" {
			continue
		}
		wp, gp := want["payload"].(map[string]any), got["payload"].(map[string]any)
		if wp["type"] != gp["type"] {
			t.Fatalf("payload: %v %v", wp, gp)
		}
		wr, e1 := filepath.Rel(rustRoot, wp["path"].(string))
		gr, e2 := filepath.Rel(goRoot, gp["path"].(string))
		if e1 != nil || e2 != nil || wr != gr {
			t.Fatalf("paths Rust=%q Go=%q errors=%v %v", wr, gr, e1, e2)
		}
		names := func(p map[string]any) []string {
			result := []string{}
			for _, entry := range p["entries"].([]any) {
				result = append(result, entry.(map[string]any)["name"].(string))
			}
			return result
		}
		if !reflect.DeepEqual(names(wp), names(gp)) {
			t.Fatalf("entries Rust=%v Go=%v", wp, gp)
		}
	}
	for _, root := range []string{goRoot, rustRoot} {
		pool := filepath.Join(root, "scratch", fixtureSession, "cache")
		if err := os.WriteFile(filepath.Join(pool, "payload"), []byte("fixture"), 0600); err != nil {
			t.Fatal(err)
		}
		if runtime.GOOS != "windows" {
			if err := os.Symlink("payload", filepath.Join(pool, "link")); err != nil {
				t.Fatal(err)
			}
		}
	}
	workspace := func(c *websocket.Conn, id, operation, task string) map[string]any {
		t.Helper()
		if err := c.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "workspace", "operation": map[string]any{"type": operation, "session_id": task}}}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := c.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == id {
				return msg["outcome"].(map[string]any)
			}
		}
	}
	for i, tc := range []struct{ operation, task string }{{"inspectTaskScratch", fixtureSession}, {"inspectTaskScratch", "00000000-0000-4000-8000-000000000099"}, {"reclaimTaskScratch", fixtureSession}, {"inspectTaskScratch", fixtureSession}, {"reclaimTaskScratch", fixtureSession}} {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", 900+i)
		want, got := workspace(rustClient, id, tc.operation, tc.task), workspace(goClient, id, tc.operation, tc.task)
		if want["status"] != "ok" || got["status"] != "ok" {
			t.Fatalf("workspace Rust=%+v Go=%+v", want, got)
		}
		wr, gr := want["payload"].(map[string]any)["result"].(map[string]any), got["payload"].(map[string]any)["result"].(map[string]any)
		if path, ok := wr["path"].(string); ok && path != "" {
			relative, err := filepath.Rel(rustRoot, path)
			if err != nil {
				t.Fatal(err)
			}
			wr["path"] = relative
		}
		if path, ok := gr["path"].(string); ok && path != "" {
			relative, err := filepath.Rel(goRoot, path)
			if err != nil {
				t.Fatal(err)
			}
			gr["path"] = relative
		}
		if !reflect.DeepEqual(wr, gr) {
			t.Fatalf("workspace %s Rust=%+v Go=%+v", tc.operation, wr, gr)
		}
	}
	const catalogOrphan = "00000000-0000-4000-8000-000000000090"
	for _, root := range []string{goRoot, rustRoot} {
		if err := os.MkdirAll(filepath.Join(root, "scratch", catalogOrphan), 0755); err != nil {
			t.Fatal(err)
		}
	}
	for _, c := range []*websocket.Conn{rustClient, goClient} {
		id := "00000000-0000-4000-8000-000000000800"
		if err := c.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "loadTaskState"}}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := c.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == id {
				if msg["outcome"].(map[string]any)["status"] != "ok" {
					t.Fatalf("catalog: %+v", msg)
				}
				break
			}
		}
	}
	for _, root := range []string{goRoot, rustRoot} {
		deadline := time.Now().Add(5 * time.Second)
		for {
			_, err := os.Stat(filepath.Join(root, "scratch", catalogOrphan))
			if os.IsNotExist(err) {
				break
			}
			if time.Now().After(deadline) {
				t.Fatalf("catalog sweep incomplete: %v", err)
			}
			time.Sleep(10 * time.Millisecond)
		}
	}
	request := func(c *websocket.Conn, id string, command map[string]any) map[string]any {
		t.Helper()
		if err := c.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := c.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == id {
				return msg["outcome"].(map[string]any)
			}
		}
	}
	for i, command := range []map[string]any{
		{"type": "removeSession"},
		{"type": "removeSession"},
		{"type": "hydrateSession", "sessionId": fixtureSession},
	} {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", 950+i)
		want, got := request(rustClient, id, command), request(goClient, id, command)
		if !reflect.DeepEqual(want, got) {
			t.Fatalf("%s Rust=%+v Go=%+v", command["type"], want, got)
		}
	}
	for _, root := range []string{goRoot, rustRoot} {
		for _, path := range []string{filepath.Join(root, "scratch", fixtureSession), filepath.Join(root, "plan-delivery", fixtureSession), filepath.Join(root, "agent", fixtureSession, "approved-plans")} {
			if _, err := os.Stat(path); !os.IsNotExist(err) {
				t.Fatalf("task-owned data remains at %s: %v", path, err)
			}
		}
	}
	// Removing the last task removes the projectless row, but unlike explicit
	// removeProject it does not tombstone the project ID against a later save.
	before := request(rustClient, "00000000-0000-4000-8000-000000000955", map[string]any{"type": "loadTaskState"})
	if projects := before["payload"].(map[string]any)["projects"].([]any); len(projects) != 0 {
		t.Fatalf("Rust retained projectless project after removal: %+v", before)
	}
	reviveID := "00000000-0000-4000-8000-000000000953"
	project := map[string]any{"id": fixtureProject, "name": "Fixture", "path": rustProjectPath, "created_at": createdAt}
	revived := request(rustClient, reviveID, map[string]any{"type": "saveTaskState", "projects": []any{project}, "liveSessionIds": []any{}, "sessions": []any{}})
	if revived["status"] != "ok" {
		t.Fatalf("Rust project save failed: %+v", revived)
	}
	catalog := request(rustClient, "00000000-0000-4000-8000-000000000954", map[string]any{"type": "loadTaskState"})
	projects := catalog["payload"].(map[string]any)["projects"].([]any)
	if len(projects) != 1 || projects[0].(map[string]any)["id"] != fixtureProject {
		t.Fatalf("Rust did not restore projectless project: %+v", catalog)
	}
}
