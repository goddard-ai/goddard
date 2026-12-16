package storage

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func seedProjectDatabase(t *testing.T, root string) {
	t.Helper()
	db, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	if _, err := ApplyMigrations(context.Background(), conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	_, err := conn.ExecContext(context.Background(), `INSERT INTO projects(id,name,path,position,created_at,bookmark,temporary,starred,friend_peer_id,kind,submissions_enabled,qa_branch) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)`, "67e55044-10b1-426f-9247-bb680e5fe0c8", "Example", "/fixture", 0, 42, []byte{0, 1, 255}, 0, 1, "peer", "friends", 1, "release")
	if err != nil {
		t.Fatal(err)
	}
	conn.Close()
	db.Close()
}
func TestLoadProjectsFromDatabase(t *testing.T) {
	root := t.TempDir()
	seedProjectDatabase(t, root)
	_, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	projects, err := LoadProjects(context.Background(), conn)
	if err != nil || len(projects) != 1 {
		t.Fatalf("projects %+v: %v", projects, err)
	}
	p := projects[0]
	if p.Name != "Example" || !p.Starred || !p.SubmissionsEnabled || p.Kind == nil || *p.Kind != "friends" || p.Bookmark == nil || !reflect.DeepEqual(*p.Bookmark, []int{0, 1, 255}) {
		t.Fatalf("project %+v", p)
	}
}
func TestLoadProjectsMatchesRustDaemon(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon executable")
	}
	root := t.TempDir()
	seedProjectDatabase(t, root)
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=project-test-token", "PATH=" + os.Getenv("PATH")}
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
			t.Fatal("daemon failed to initialize")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("readiness timed out")
	}
	conn, _, err := websocket.DefaultDialer.Dial((&url.URL{Scheme: "ws", Host: address, Path: "/v1"}).String(), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	const id = "00000000-0000-4000-8000-000000000001"
	if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "project-test-token", "clientId": id}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err := conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello %+v %v", hello, err)
	}
	if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "loadTaskState"}}); err != nil {
		t.Fatal(err)
	}
	var response struct {
		Type    string `json:"type"`
		Outcome struct {
			Status  string `json:"status"`
			Payload struct {
				Projects []json.RawMessage `json:"projects"`
			} `json:"payload"`
		} `json:"outcome"`
	}
	for {
		if err := conn.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response.Type == "response" {
			break
		}
	}
	if response.Outcome.Status != "ok" || len(response.Outcome.Payload.Projects) != 1 {
		t.Fatalf("unexpected project response: %+v", response)
	}
	_, dbConn := sqliteConn(t, filepath.Join(root, "app.db"))
	projects, err := LoadProjects(context.Background(), dbConn)
	if err != nil || len(projects) != 1 {
		t.Fatalf("Go projects %+v %v", projects, err)
	}
	encoded, err := json.Marshal(projects[0])
	if err != nil {
		t.Fatal(err)
	}
	var rust, goValue any
	if err = json.Unmarshal(response.Outcome.Payload.Projects[0], &rust); err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(encoded, &goValue); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(rust, goValue) {
		t.Fatalf("project mismatch: Rust %s Go %s", response.Outcome.Payload.Projects[0], encoded)
	}
	incoming := []Project{{ID: projects[0].ID, Name: "Renamed", Path: "/renamed", CreatedAt: 43}, {ID: "00000000-0000-4000-8000-000000000099", Name: "New", Path: "/new", CreatedAt: 44, Starred: true}}
	batch, err := prepareProjectSave(projects, incoming, nil)
	if err != nil {
		t.Fatal(err)
	}
	requestID := "00000000-0000-4000-8000-000000000088"
	if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "saveTaskState", "projects": incoming, "liveSessionIds": []string{}, "sessions": []any{}}}); err != nil {
		t.Fatal(err)
	}
	for {
		var message map[string]any
		if err := conn.ReadJSON(&message); err != nil {
			t.Fatal(err)
		}
		if message["type"] == "response" && message["requestId"] == requestID {
			if outcome := message["outcome"].(map[string]any); outcome["status"] != "ok" {
				t.Fatalf("Rust project save: %+v", outcome)
			}
			break
		}
	}
	saved, err := LoadProjects(context.Background(), dbConn)
	if err != nil || !reflect.DeepEqual(saved, batch.projects) {
		t.Fatalf("project save: Rust=%+v Go=%+v error=%v", saved, batch.projects, err)
	}
}

func TestLoadProjectsSkipsInvalidIDsAndUnknownKinds(t *testing.T) {
	root := t.TempDir()
	seedProjectDatabase(t, root)
	_, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	ctx := context.Background()
	if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at,temporary,starred,submissions_enabled,kind) VALUES('invalid','bad','/bad',1,1,0,0,0,'future')`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `UPDATE projects SET kind='future' WHERE name='Example'`); err != nil {
		t.Fatal(err)
	}
	projects, err := LoadProjects(ctx, conn)
	if err != nil || len(projects) != 1 || projects[0].Kind != nil {
		t.Fatalf("projects %+v %v", projects, err)
	}
}
