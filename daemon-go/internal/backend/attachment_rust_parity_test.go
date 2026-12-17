package backend

import (
	"bufio"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestAttachmentWireAndDiskMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to the Rust daemon")
	}
	goRoot, rustRoot := t.TempDir(), t.TempDir()
	backend := &AttachmentBackend{Store: storage.NewAttachmentStore(goRoot)}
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
	send := func(c *websocket.Conn, id string, command any) map[string]any {
		t.Helper()
		if err := c.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": command}); err != nil {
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
	commands := []map[string]any{
		{"type": "importAttachment", "name": "notes.txt", "upload": map[string]any{"kind": "file", "data_base64": base64.StdEncoding.EncodeToString([]byte("original"))}},
		{"type": "importAttachment", "name": "folder", "upload": map[string]any{"kind": "directory", "entries": []any{map[string]any{"relativePath": "nested/notes.txt", "dataBase64": base64.StdEncoding.EncodeToString([]byte("original"))}}}},
	}
	source := filepath.Join(t.TempDir(), "source.txt")
	if err := os.WriteFile(source, []byte("original"), 0600); err != nil {
		t.Fatal(err)
	}
	commands = append(commands, map[string]any{"type": "importPathAttachment", "path": source})
	var rustDirectory, goDirectory map[string]any
	for i, command := range commands {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", 400+i)
		want, got := send(rust, id, command), send(candidate, id, command)
		if want["status"] != "ok" || got["status"] != "ok" {
			t.Fatalf("import Rust=%+v Go=%+v", want, got)
		}
		wa := want["payload"].(map[string]any)["attachment"].(map[string]any)
		ga := got["payload"].(map[string]any)["attachment"].(map[string]any)
		if i == 1 {
			rustDirectory, goDirectory = wa, ga
		}
		if want["payload"].(map[string]any)["type"] != got["payload"].(map[string]any)["type"] || wa["name"] != ga["name"] || wa["isDir"] != ga["isDir"] {
			t.Fatalf("metadata Rust=%+v Go=%+v", wa, ga)
		}
		if i == 2 {
			if err := os.WriteFile(source, []byte("source changed"), 0600); err != nil {
				t.Fatal(err)
			}
		}
		for _, item := range []struct {
			from, to string
			a        map[string]any
			c        *websocket.Conn
		}{{rustRoot, goRoot, wa, candidate}, {goRoot, rustRoot, ga, rust}} {
			ref := item.a["reference"].(string)
			if !strings.HasPrefix(ref, "waku-attachment:v2:") {
				t.Fatalf("bad reference %q", ref)
			}
			relative, err := filepath.Rel(item.from, item.a["path"].(string))
			if err != nil {
				t.Fatal(err)
			}
			sourcePath := filepath.Join(item.from, "attachments", strings.TrimPrefix(ref, "waku-attachment:v2:"))
			destPath := filepath.Join(item.to, "attachments", strings.TrimPrefix(ref, "waku-attachment:v2:"))
			if i == 2 && runtime.GOOS != "windows" {
				archive, err := os.Stat(filepath.Join(sourcePath, "archive", item.a["name"].(string)))
				if err != nil {
					t.Fatal(err)
				}
				working, err := os.Stat(item.a["path"].(string))
				if err != nil {
					t.Fatal(err)
				}
				if archive.Mode().Perm()&0222 != 0 || working.Mode().Perm()&0200 == 0 {
					t.Fatalf("archive or working permissions: archive=%v working=%v", archive.Mode(), working.Mode())
				}
			}
			err = filepath.Walk(sourcePath, func(path string, info os.FileInfo, err error) error {
				if err != nil {
					return err
				}
				rel, err := filepath.Rel(sourcePath, path)
				if err != nil {
					return err
				}
				target := filepath.Join(destPath, rel)
				if info.IsDir() {
					return os.MkdirAll(target, 0755)
				}
				data, err := os.ReadFile(path)
				if err != nil {
					return err
				}
				return os.WriteFile(target, data, 0600)
			})
			if err != nil {
				t.Fatal(err)
			}
			workingPath := filepath.Join(item.to, relative)
			path := workingPath
			if item.a["isDir"] == true {
				path = filepath.Join(path, "nested", "notes.txt")
			}
			if err := os.WriteFile(path, []byte("provider edit"), 0600); err != nil {
				t.Fatal(err)
			}
			out := send(item.c, fmt.Sprintf("00000000-0000-4000-8000-%012d", 500+i), map[string]any{"type": "readAttachment", "reference": ref, "path": path})
			if out["status"] != "ok" || out["payload"].(map[string]any)["bytes"] != base64.StdEncoding.EncodeToString([]byte("original")) {
				t.Fatalf("cross-read: %+v", out)
			}
			if i == 1 || i == 2 {
				if err := os.RemoveAll(workingPath); err != nil {
					t.Fatal(err)
				}
				out = send(item.c, fmt.Sprintf("00000000-0000-4000-8000-%012d", 700+i), map[string]any{"type": "readAttachment", "reference": ref, "path": path})
				if out["status"] != "ok" || out["payload"].(map[string]any)["bytes"] != base64.StdEncoding.EncodeToString([]byte("original")) {
					t.Fatalf("cross-read after removal: %+v", out)
				}
			}
		}
	}
	for _, side := range []struct {
		root      string
		client    *websocket.Conn
		directory map[string]any
	}{{rustRoot, rust, rustDirectory}, {goRoot, candidate, goDirectory}} {
		for i, name := range []string{"working", "archive"} {
			legacyID := fmt.Sprintf("00000000-0000-4000-8000-%012d", 800+i)
			legacyRoot := filepath.Join(side.root, "attachments", legacyID)
			if err := os.MkdirAll(legacyRoot, 0755); err != nil {
				t.Fatal(err)
			}
			legacyPath := filepath.Join(legacyRoot, name)
			if err := os.WriteFile(legacyPath, []byte("legacy"), 0600); err != nil {
				t.Fatal(err)
			}
			legacyRef := "waku-attachment:" + legacyID
			id := func(n int) string { return fmt.Sprintf("00000000-0000-4000-8000-%012d", n+10*i) }
			out := send(side.client, id(810), map[string]any{"type": "readAttachment", "reference": legacyRef, "path": legacyPath})
			if out["status"] != "ok" || out["payload"].(map[string]any)["bytes"] != base64.StdEncoding.EncodeToString([]byte("legacy")) {
				t.Fatalf("legacy %s read: %+v", name, out)
			}
			for j, command := range []map[string]any{
				{"type": "readAttachment", "reference": side.directory["reference"], "path": legacyPath},
				{"type": "readAttachment", "reference": legacyRef, "path": filepath.Join(side.directory["path"].(string), "nested", "notes.txt")},
			} {
				if out := send(side.client, id(811+j), command); out["status"] != "error" {
					t.Fatalf("cross-reference accepted: %+v", out)
				}
			}
		}
	}
	invalid := []map[string]any{
		{"type": "importAttachment", "name": "../secret", "upload": map[string]any{"kind": "file", "data_base64": "eA=="}},
		{"type": "importAttachment", "name": "folder", "upload": map[string]any{"kind": "directory", "entries": []any{map[string]any{"relativePath": "../secret", "dataBase64": "eA=="}}}},
		{"type": "importAttachment", "name": "file", "upload": map[string]any{"kind": "file", "data_base64": "%%%"}},
		{"type": "importPathAttachment", "path": "relative"},
	}
	for i, command := range invalid {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", 600+i)
		for _, out := range []map[string]any{send(rust, id, command), send(candidate, id, command)} {
			if out["status"] != "error" {
				t.Fatalf("invalid command accepted: %+v", out)
			}
		}
	}
	if os.Getenv("GODDARD_LARGE_COMPAT") == "1" {
		// The encoded requests are roughly 43 MiB each, so keep this
		// boundary comparison opt-in rather than slowing ordinary runs.
		part := make([]byte, 16*1024*1024+1)
		half := base64.StdEncoding.EncodeToString(part[:len(part)-1])
		over := base64.StdEncoding.EncodeToString(part)
		for i, second := range []string{half, over} {
			command := map[string]any{"type": "importAttachment", "name": "boundary", "upload": map[string]any{"kind": "directory", "entries": []any{
				map[string]any{"relativePath": "first", "dataBase64": half},
				map[string]any{"relativePath": "nested/second", "dataBase64": second},
			}}}
			for _, side := range []struct {
				conn *websocket.Conn
				root string
			}{{rust, rustRoot}, {candidate, goRoot}} {
				entries := func() []string {
					t.Helper()
					items, err := os.ReadDir(filepath.Join(side.root, "attachments"))
					if err != nil {
						t.Fatal(err)
					}
					names := make([]string, 0, len(items))
					for _, item := range items {
						names = append(names, item.Name())
					}
					return names
				}
				before := entries()
				_ = side.conn.SetReadDeadline(time.Now().Add(60 * time.Second))
				out := send(side.conn, fmt.Sprintf("00000000-0000-4000-8000-%012d", 900+i), command)
				want := "ok"
				if i == 1 {
					want = "error"
				}
				if out["status"] != want {
					t.Fatalf("directory size boundary %d: %+v", i, out)
				}
				if i == 1 && !reflect.DeepEqual(before, entries()) {
					t.Fatal("oversized directory left an attachment or staging entry")
				}
			}
		}
	} else {
		t.Log("set GODDARD_LARGE_COMPAT=1 to compare the directory size boundary")
	}
}
