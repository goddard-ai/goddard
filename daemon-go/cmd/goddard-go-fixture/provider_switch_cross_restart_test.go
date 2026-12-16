package main

import (
	"bufio"
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/gorilla/websocket"
)

// Each direction runs against one real database, handing its ownership to the
// other daemon only after the first process exits.
func TestProviderSwitchSurvivesCrossDaemonRestart(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	for _, first := range []string{"go", "rust"} {
		t.Run(first+"-first", func(t *testing.T) {
			root, migrations := prepareFixture(t)
			db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
			if err != nil {
				t.Fatal(err)
			}
			if _, err = db.Exec(`UPDATE session_details SET data=json_set(data,'$.provider_cursor',json(?)) WHERE session_id=?`, `{"provider":"codex","threadId":"original-thread"}`, fixtureSession); err != nil {
				t.Fatal(err)
			}
			if err = db.Close(); err != nil {
				t.Fatal(err)
			}
			type process struct {
				cmd        *exec.Cmd
				ws         *websocket.Conn
				bossBefore json.RawMessage
			}
			start := func(kind string) process {
				t.Helper()
				var bossBefore json.RawMessage
				if kind == "go" {
					check, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
					if err != nil {
						t.Fatal(err)
					}
					bossBefore, _, err = boss.ReadSnapshot(context.Background(), check)
					_ = check.Close()
					if err != nil {
						t.Fatal(err)
					}
				}
				var cmd *exec.Cmd
				var stdout io.ReadCloser
				var stderr bytes.Buffer
				if kind == "go" {
					args := []string{"--fixture-dir", root, "--migration-dir", migrations, "--default-cwd", "/fixture"}
					if executable := os.Getenv("GODDARD_GO_FIXTURE_BINARY"); executable != "" {
						cmd = exec.Command(executable, args...)
					} else {
						cmd = exec.Command(os.Args[0], append([]string{"-test.run=^TestFixtureHelperProcess$", "--"}, args...)...)
					}
					cmd.Env = append(os.Environ(), "GODDARD_FIXTURE_TEST_CHILD=1", "GODDARD_DAEMON_TOKEN=fixture-secret")
					cmd.Stderr = &stderr
					var err error
					stdout, err = cmd.StdoutPipe()
					if err != nil {
						t.Fatal(err)
					}
					if err = cmd.Start(); err != nil {
						t.Fatal(err)
					}
					t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
				} else {
					cmd = exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
					cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-secret", "PATH=" + os.Getenv("PATH")}
					var err error
					stdout, err = cmd.StdoutPipe()
					if err != nil {
						t.Fatal(err)
					}
					cmd.Stderr = &stderr
					if err = cmd.Start(); err != nil {
						t.Fatal(err)
					}
					t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
				}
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
					t.Fatal("daemon did not become ready")
				}
				if address == "" {
					_ = cmd.Wait()
					t.Fatalf("%s daemon did not publish an address: %s", kind, stderr.String())
				}
				ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
				if err != nil {
					t.Fatal(err)
				}
				_ = ws.SetReadDeadline(time.Now().Add(15 * time.Second))
				if err = ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
					t.Fatal(err)
				}
				var hello map[string]any
				if err = ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
					t.Fatalf("hello: %v %v", hello, err)
				}
				return process{cmd, ws, bossBefore}
			}
			stop := func(p process) {
				t.Helper()
				_ = p.ws.Close()
				if err := p.cmd.Process.Kill(); err != nil {
					t.Fatal(err)
				}
				_ = p.cmd.Wait()
				if p.bossBefore != nil {
					check, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
					if err != nil {
						t.Fatal(err)
					}
					after, _, err := boss.ReadSnapshot(context.Background(), check)
					_ = check.Close()
					if err != nil || !bytes.Equal(p.bossBefore, after) {
						t.Fatalf("Go fixture changed Boss state: %v", err)
					}
				}
			}
			request := func(p process, n int, command map[string]any) map[string]any {
				t.Helper()
				id := fmt.Sprintf("00000000-0000-4000-8000-%012d", n)
				if err := p.ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}); err != nil {
					t.Fatal(err)
				}
				for {
					var msg map[string]any
					if err := p.ws.ReadJSON(&msg); err != nil {
						t.Fatal(err)
					}
					if msg["type"] == "response" && msg["requestId"] == id {
						outcome := msg["outcome"].(map[string]any)
						if outcome["status"] != "ok" {
							t.Fatalf("request failed: %+v", outcome)
						}
						return outcome["payload"].(map[string]any)
					}
				}
			}
			hydrate := func(p process, n int) map[string]any {
				return request(p, n, map[string]any{"type": "hydrateSession", "sessionId": fixtureSession})["session"].(map[string]any)
			}
			switchProvider := func(p process, n int, session map[string]any, target string, resume any, handoff string) {
				history := session["history_generation"]
				if history == nil {
					history = 0
				}
				body := map[string]any{"source": session["provider"], "historyGeneration": history, "boundary": map[string]any{"messages": len(session["messages"].([]any)), "blocks": len(session["transcript_blocks"].([]any))}, "configuration": map[string]any{"provider": target, "options": map[string]any{"mode": "ask"}}, "resumeCursor": resume, "handoff": handoff}
				request(p, n, map[string]any{"type": "switchSessionProvider", "request": body})
			}
			p := start(first)
			stale := hydrate(p, 71)
			if stale["provider_cursor"].(map[string]any)["threadId"] != "original-thread" {
				t.Fatal("seed cursor missing")
			}
			switchProvider(p, 72, stale, "claude", nil, "forward context")
			stop(p)
			second := "rust"
			if first == "rust" {
				second = "go"
			}
			p = start(second)
			current := hydrate(p, 73)
			suspended, ok := current["suspended_provider_sessions"].([]any)
			if current["provider"] != "claude" || current["pending_provider_context"] != "forward context" || !ok || len(suspended) != 1 {
				t.Fatalf("cross-daemon switch lost state: %+v", current)
			}
			cursor := suspended[0].(map[string]any)["cursor"].(map[string]any)
			if cursor["threadId"] != "original-thread" {
				t.Fatalf("lost resume cursor: %+v", cursor)
			}
			request(p, 74, map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{stale}})
			current = hydrate(p, 75)
			if current["provider"] != "claude" || current["pending_provider_context"] != "forward context" {
				t.Fatalf("stale save undid switch: %+v", current)
			}
			switchProvider(p, 76, current, "codex", cursor, "return context")
			stop(p)
			p = start(first)
			defer stop(p)
			current = hydrate(p, 77)
			resumed, ok := current["provider_cursor"].(map[string]any)
			if current["provider"] != "codex" || current["pending_provider_context"] != "return context" || !ok || resumed["threadId"] != "original-thread" {
				t.Fatalf("return switch did not survive restart: %+v", current)
			}
		})
	}
}
