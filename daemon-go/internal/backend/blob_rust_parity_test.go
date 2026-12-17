package backend

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/base64"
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
	"github.com/gorilla/websocket"
	_ "github.com/mattn/go-sqlite3"
)

func TestBlobWireAndDiskMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to the Rust daemon")
	}
	goRoot, rustRoot := t.TempDir(), t.TempDir()
	db, err := sql.Open("sqlite3", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	for _, q := range []string{`CREATE TABLE session_details(session_id TEXT, data TEXT, tool_text_fields INTEGER)`, `CREATE TABLE messages(attachments TEXT)`, `CREATE TABLE transcript_payloads(session_id TEXT, field TEXT, content TEXT)`} {
		if _, err := db.Exec(q); err != nil {
			t.Fatal(err)
		}
	}
	backend := &BlobBackend{Store: storage.NewBlobStore(goRoot), Sweep: func(ctx context.Context) { _ = storage.SweepAssets(ctx, db, goRoot, time.Now()) }}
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
	for i, tc := range []struct {
		mime  string
		bytes []byte
	}{{"image/png", []byte("synthetic payload")}, {"image/jpeg", []byte{0, 1, 2, 255}}, {"application/octet-stream", []byte{}}, {"image/avif", []byte("unknown extension")}} {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", 100+i)
		encoded := base64.StdEncoding.EncodeToString(tc.bytes)
		command := map[string]any{"type": "storeBlob", "mimeType": tc.mime, "bytes": encoded}
		want, got := send(rust, id, command), send(candidate, id, command)
		if want["status"] != "ok" || got["status"] != "ok" {
			t.Fatalf("store Rust=%+v Go=%+v", want, got)
		}
		wp, gp := want["payload"].(map[string]any), got["payload"].(map[string]any)
		if wp["reference"] != gp["reference"] || wp["type"] != gp["type"] {
			t.Fatalf("reference Rust=%+v Go=%+v", wp, gp)
		}
		wr, e1 := filepath.Rel(rustRoot, wp["path"].(string))
		gr, e2 := filepath.Rel(goRoot, gp["path"].(string))
		if e1 != nil || e2 != nil || wr != gr {
			t.Fatalf("path Rust=%q Go=%q errors=%v %v", wr, gr, e1, e2)
		}
		ref := wp["reference"].(string)
		goBytes, e1 := os.ReadFile(gp["path"].(string))
		rustBytes, e2 := os.ReadFile(wp["path"].(string))
		if e1 != nil || e2 != nil {
			t.Fatalf("read stored files: %v %v", e1, e2)
		}
		if err = os.WriteFile(gp["path"].(string), rustBytes, 0600); err != nil {
			t.Fatal(err)
		}
		if err = os.WriteFile(wp["path"].(string), goBytes, 0600); err != nil {
			t.Fatal(err)
		}
		read := map[string]any{"type": "readBlob", "reference": ref}
		rid := fmt.Sprintf("00000000-0000-4000-8000-%012d", 200+i)
		for _, out := range []map[string]any{send(rust, rid, read), send(candidate, rid, read)} {
			if out["status"] != "ok" || out["payload"].(map[string]any)["bytes"] != encoded {
				t.Fatalf("cross-read: %+v", out)
			}
		}
	}
	invalid := map[string]any{"type": "readBlob", "reference": "waku-blob:../secret"}
	for _, out := range []map[string]any{send(rust, "00000000-0000-4000-8000-000000000301", invalid), send(candidate, "00000000-0000-4000-8000-000000000301", invalid)} {
		if out["status"] != "error" {
			t.Fatalf("invalid reference accepted: %+v", out)
		}
	}
	// Both implementations must preserve old referenced assets and fresh
	// unreferenced assets, while reclaiming old unreferenced ones.
	for _, root := range []string{rustRoot, goRoot} {
		for i, name := range []string{"aa-live.bin", "aa-dead.bin", "aa-recent.bin"} {
			path := filepath.Join(root, "blobs", "aa", name)
			if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(path, []byte("synthetic"), 0600); err != nil {
				t.Fatal(err)
			}
			if i < 2 {
				old := time.Now().Add(-2 * time.Hour)
				if err := os.Chtimes(path, old, old); err != nil {
					t.Fatal(err)
				}
			}
		}
		for i, id := range []string{"00000000-0000-4000-8000-000000000011", "00000000-0000-4000-8000-000000000012", "00000000-0000-4000-8000-000000000013", "00000000-0000-4000-8000-000000000014"} {
			dir := filepath.Join(root, "attachments", id)
			if err := os.MkdirAll(dir, 0755); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(filepath.Join(dir, "payload"), []byte("synthetic"), 0600); err != nil {
				t.Fatal(err)
			}
			if i < 2 || i == 3 {
				old := time.Now().Add(-2 * time.Hour)
				if err := os.Chtimes(dir, old, old); err != nil {
					t.Fatal(err)
				}
			}
		}
		draft := `{"refs":["waku-blob:aa-live.bin","waku-attachment:v2:00000000-0000-4000-8000-000000000011","waku-attachment:00000000-0000-4000-8000-000000000014"]}`
		if err := os.WriteFile(filepath.Join(root, "composer-drafts.json"), []byte(draft), 0600); err != nil {
			t.Fatal(err)
		}
	}
	sweep := map[string]any{"type": "sweepBlobs"}
	for _, out := range []map[string]any{send(rust, "00000000-0000-4000-8000-000000000302", sweep), send(candidate, "00000000-0000-4000-8000-000000000302", sweep)} {
		if out["status"] != "ok" || out["payload"].(map[string]any)["type"] != "ack" {
			t.Fatalf("sweep response: %+v", out)
		}
	}
	for _, root := range []string{rustRoot, goRoot} {
		for i, name := range []string{"aa-live.bin", "aa-dead.bin", "aa-recent.bin"} {
			_, err := os.Stat(filepath.Join(root, "blobs", "aa", name))
			if (err == nil) != (i != 1) {
				t.Fatalf("blob sweep %s %s: %v", root, name, err)
			}
		}
		for i, id := range []string{"00000000-0000-4000-8000-000000000011", "00000000-0000-4000-8000-000000000012", "00000000-0000-4000-8000-000000000013", "00000000-0000-4000-8000-000000000014"} {
			_, err := os.Stat(filepath.Join(root, "attachments", id))
			if (err == nil) != (i != 1) {
				t.Fatalf("attachment sweep %s %s: %v", root, id, err)
			}
		}
	}

}
