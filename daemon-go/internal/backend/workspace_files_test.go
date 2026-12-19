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

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestWorkspaceFilesOverWebSocketMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	goRoot, rustRoot := t.TempDir(), t.TempDir()
	for _, root := range []string{goRoot, rustRoot} {
		if err := os.Mkdir(filepath.Join(root, "dir"), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.Mkdir(filepath.Join(root, ".git"), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.Mkdir(filepath.Join(root, "dir", "nested"), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.Symlink(filepath.Join(root, "dir"), filepath.Join(root, "dir-link")); err != nil {
			t.Fatal(err)
		}
		for name, data := range map[string][]byte{"dir/text.txt": []byte("hello\n世界\x00"), "bytes.bin": {0, 255, 3}, "empty.txt": {}, "outside.txt": []byte("linked")} {
			if err := os.WriteFile(filepath.Join(root, name), data, 0600); err != nil {
				t.Fatal(err)
			}
		}
		if err := os.Symlink(filepath.Join(root, "outside.txt"), filepath.Join(root, "dir", "link")); err != nil {
			t.Fatal(err)
		}
		f, err := os.Create(filepath.Join(root, "large.bin"))
		if err != nil {
			t.Fatal(err)
		}
		if err = f.Truncate(maxWorkspaceBinaryBytes + 1); err != nil {
			t.Fatal(err)
		}
		if err = f.Close(); err != nil {
			t.Fatal(err)
		}
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	d := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: &WorkspaceFileBackend{}}
	connection := &transport.ExperimentalConnection{Dispatcher: d, Runtime: transport.NewRuntimeQueues(d)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	goClient := openFixtureClient(t, strings.TrimPrefix(server.URL, "http://"))
	defer goClient.Close()
	daemonRoot := t.TempDir()
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + daemonRoot, "GODDARD_DATA_DIR=" + daemonRoot, "GODDARD_DEV_DATA_DIR=" + daemonRoot, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + os.Getenv("PATH")}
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
	rustClient := openFixtureClient(t, address)
	defer rustClient.Close()
	send := func(conn *websocket.Conn, root, action, path string, id int, content *string) map[string]any {
		t.Helper()
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		op := map[string]any{"type": action, "root": root, "relative_path": path}
		if content != nil {
			op["content"] = *content
		}
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": op}}); err != nil {
			t.Fatal(err)
		}
		for {
			var message map[string]any
			if err := conn.ReadJSON(&message); err != nil {
				t.Fatal(err)
			}
			if message["type"] == "response" && message["requestId"] == requestID {
				return message["outcome"].(map[string]any)
			}
		}
	}
	cases := []struct {
		action, path string
		ok           bool
	}{
		{"readTextFile", "dir/text.txt", true}, {"readTextFile", "empty.txt", true}, {"readTextFile", "dir/./text.txt", true}, {"readTextFile", "dir/link", true},
		{"readBinaryFile", "bytes.bin", true}, {"readBinaryFile", "empty.txt", true}, {"readBinaryFile", "large.bin", false}, {"readTextFile", "bytes.bin", false},
		{"readTextFile", "../outside.txt", false}, {"readTextFile", "./outside.txt", false}, {"readTextFile", "", false}, {"readTextFile", "/tmp/absolute", false},
	}
	for i, tc := range cases {
		t.Run(fmt.Sprintf("%s_%d", tc.action, i), func(t *testing.T) {
			expected := send(rustClient, rustRoot, tc.action, tc.path, 100+i, nil)
			actual := send(goClient, goRoot, tc.action, tc.path, 100+i, nil)
			if tc.ok {
				if !reflect.DeepEqual(expected, actual) {
					t.Fatalf("Rust %+v Go %+v", expected, actual)
				}
			} else if expected["status"] != "error" || actual["status"] != "error" {
				t.Fatalf("expected errors: Rust %+v Go %+v", expected, actual)
			}
		})
	}
	for i, tc := range []struct {
		expanded bool
		suffix   string
	}{{false, ""}, {true, ""}, {true, "/."}, {true, "/dir/.."}} {
		expanded := tc.expanded
		tree := func(conn *websocket.Conn, root string, id int) map[string]any {
			t.Helper()
			requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
			paths := []string{}
			if expanded {
				paths = append(paths, filepath.Join(root, "dir"), filepath.Join(root, "dir-link"))
			}
			op := map[string]any{"type": "listTree", "root": root, "expanded_paths": paths}
			if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": op}}); err != nil {
				t.Fatal(err)
			}
			for {
				var message map[string]any
				if err := conn.ReadJSON(&message); err != nil {
					t.Fatal(err)
				}
				if message["type"] == "response" && message["requestId"] == requestID {
					return message["outcome"].(map[string]any)
				}
			}
		}
		expected, actual := tree(rustClient, rustRoot+tc.suffix, 200+i), tree(goClient, goRoot+tc.suffix, 200+i)
		rustJSON, _ := json.Marshal(expected)
		goJSON, _ := json.Marshal(actual)
		if strings.ReplaceAll(string(rustJSON), rustRoot, "ROOT") != strings.ReplaceAll(string(goJSON), goRoot, "ROOT") {
			t.Fatalf("tree expanded=%v suffix=%q: Rust %s Go %s", expanded, tc.suffix, rustJSON, goJSON)
		}
	}
	browse := func(conn *websocket.Conn, path string, id int) map[string]any {
		t.Helper()
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": map[string]any{"type": "browseDirectory", "path": path}}}); err != nil {
			t.Fatal(err)
		}
		for {
			var message map[string]any
			if err := conn.ReadJSON(&message); err != nil {
				t.Fatal(err)
			}
			if message["type"] == "response" && message["requestId"] == requestID {
				return message["outcome"].(map[string]any)
			}
		}
	}
	for i, suffix := range []string{"", "dir-link", "missing", "bytes.bin"} {
		expected, actual := browse(rustClient, filepath.Join(rustRoot, suffix), 230+i), browse(goClient, filepath.Join(goRoot, suffix), 230+i)
		if suffix == "missing" || suffix == "bytes.bin" {
			if expected["status"] != "error" || actual["status"] != "error" {
				t.Fatalf("browse error Rust %+v Go %+v", expected, actual)
			}
			continue
		}
		rustJSON, _ := json.Marshal(expected)
		goJSON, _ := json.Marshal(actual)
		rustResolved, _ := filepath.EvalSymlinks(rustRoot)
		goResolved, _ := filepath.EvalSymlinks(goRoot)
		goHome, _ := os.UserHomeDir()
		want := strings.ReplaceAll(strings.ReplaceAll(string(rustJSON), rustResolved, "ROOT"), daemonRoot, "HOME")
		got := strings.ReplaceAll(strings.ReplaceAll(string(goJSON), goResolved, "ROOT"), goHome, "HOME")
		if want != got {
			t.Fatalf("browse %q Rust %s Go %s", suffix, want, got)
		}
	}
	content := "changed\nλ"
	expected := send(rustClient, rustRoot, "writeTextFile", "dir/new.txt", 300, &content)
	actual := send(goClient, goRoot, "writeTextFile", "dir/new.txt", 300, &content)
	if !reflect.DeepEqual(expected, actual) {
		t.Fatalf("write: Rust %+v Go %+v", expected, actual)
	}
	for _, root := range []string{rustRoot, goRoot} {
		data, err := os.ReadFile(filepath.Join(root, "dir", "new.txt"))
		if err != nil || string(data) != content {
			t.Fatalf("written data %q %v", data, err)
		}
	}
}

func TestWorkspaceFilesRejectAgentAuthority(t *testing.T) {
	b := &WorkspaceFileBackend{}
	root := t.TempDir()
	raw, _ := json.Marshal(map[string]any{"type": "workspace", "operation": map[string]any{"type": "writeTextFile", "root": root, "relative_path": "file", "content": "no"}})
	if _, err := b.Handle(context.Background(), transport.Request{Command: raw}, fixtureID); err == nil {
		t.Fatal("agent wrote workspace file")
	}
	if _, err := os.Stat(filepath.Join(root, "file")); !os.IsNotExist(err) {
		t.Fatalf("agent altered file: %v", err)
	}
}
