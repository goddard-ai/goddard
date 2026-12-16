package main

import (
	"bufio"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

// Check independent consistent snapshots, so neither process shares a data
// owner. The Rust guard must reject insufficient proof and admit valid proof.
func verifyRustRetiredCheckpoint(t *testing.T, source *sql.DB, task string) {
	t.Helper()
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		return
	}
	for _, valid := range []bool{false, true} {
		root := t.TempDir()
		path := filepath.Join(root, "app.db")
		if _, err := source.Exec(`VACUUM INTO ?`, path); err != nil {
			t.Fatal(err)
		}
		if !valid {
			db, err := sql.Open("sqlite3", path)
			if err != nil {
				t.Fatal(err)
			}
			if _, err = db.Exec(`UPDATE go_stable_retired_checkpoints SET applied_seq=0 WHERE task_id=?`, task); err != nil {
				t.Fatal(err)
			}
			if err = db.Close(); err != nil {
				t.Fatal(err)
			}
		}
		cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
		cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-secret", "PATH=" + os.Getenv("PATH")}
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
			var row struct {
				Address string `json:"address"`
			}
			_ = json.NewDecoder(bufio.NewReader(stdout)).Decode(&row)
			ready <- row.Address
		}()
		var address string
		select {
		case address = <-ready:
		case <-time.After(15 * time.Second):
			t.Fatal("Rust daemon readiness timed out")
		}
		if address == "" {
			t.Fatal("Rust daemon did not start")
		}
		ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		_ = ws.SetReadDeadline(time.Now().Add(10 * time.Second))
		if err = ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
			t.Fatal(err)
		}
		var hello map[string]any
		if err = ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
			t.Fatalf("hello: %v %v", hello, err)
		}
		id := "00000000-0000-4000-8000-000000000080"
		command := map[string]any{"type": "start", "options": map[string]any{"provider": "devin", "binary": "/usr/bin/true", "cwd": root, "mode": "ask", "computerUseEnabled": false}}
		if err = ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": task, "runtimeId": "00000000-0000-4000-8000-000000000081", "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var message map[string]any
			if err = ws.ReadJSON(&message); err != nil {
				t.Fatal(err)
			}
			if message["type"] != "response" || message["requestId"] != id {
				continue
			}
			outcome := message["outcome"].(map[string]any)
			if !valid {
				failure, ok := outcome["error"].(map[string]any)
				if outcome["status"] != "error" || !ok || !strings.Contains(fmt.Sprint(failure["message"]), "Go runtime work requiring reconciliation") {
					t.Fatalf("insufficient proof accepted: %+v", outcome)
				}
			} else if outcome["status"] != "ok" {
				t.Fatalf("Rust rejected Go's completed retirement: %+v", outcome)
			}
			break
		}
		_ = ws.Close()
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
	}
}
