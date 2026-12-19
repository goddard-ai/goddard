package backend

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestDesktopQueuedPromptCommand(t *testing.T) {
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	b := &FixtureMetadataBackend{Sessions: live, SaveGate: func(run func(map[string]string, func([]string, func() error) error) error) error {
		return run(nil, func(_ []string, commit func() error) error { return commit() })
	}}
	id := "00000000-0000-4000-8000-000000000022"
	req := transport.Request{SessionID: fixtureID, Command: json.RawMessage(`{"type":"setDesktopQueuedPrompt","queuedMessageId":"` + id + `","message":{"id":"` + id + `","content":"user follow-up","created_at":6}}`)}
	if _, err = b.Handle(ctx, req, fixtureID); err == nil {
		t.Fatal("agent queue edit accepted")
	}
	foreign := req
	foreign.Command = json.RawMessage(`{"type":"setDesktopQueuedPrompt","queuedMessageId":"00000000-0000-4000-8000-000000000010","message":{"id":"00000000-0000-4000-8000-000000000010","content":"take over","created_at":5}}`)
	if _, err = b.Handle(ctx, foreign, ""); err == nil {
		t.Fatal("replaced an agent-owned queue entry")
	}
	out, err := b.Handle(ctx, req, "")
	if err != nil || string(out) != `{"status":"ok","payload":{"type":"ack"}}` {
		t.Fatalf("queue response %s: %v", out, err)
	}
	// Reload from the database, not the original in-memory task.
	restarted, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	snapshot, _, err := restarted.BeginSessionUpdate(ctx, fixtureID)
	if err != nil || !strings.Contains(string(snapshot["queued_messages"]), "user follow-up") || !strings.Contains(string(snapshot["queued_messages"]), `"durable":true`) {
		t.Fatalf("reload %s: %v", snapshot["queued_messages"], err)
	}
}

func TestDesktopQueueCrossDaemonRestart(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	ctx := context.Background()
	root := t.TempDir()
	db := seedHydrationDB(t, root, true, false, false, false)
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	id := "00000000-0000-4000-8000-000000000022"
	msg := json.RawMessage(`{"id":"` + id + `","content":"follow up from Go","created_at":6}`)
	if err = live.SetDesktopQueuedPrompt(ctx, fixtureID, id, msg); err != nil {
		t.Fatal(err)
	}
	if err = db.Close(); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		if cmd.ProcessState == nil {
			_ = cmd.Process.Kill()
			_ = cmd.Wait()
		}
	}()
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
	client := openFixtureClient(t, address)
	hydrated := requestHydration(t, client, fixtureID, "00000000-0000-4000-8000-000000000031")
	session := hydrated["payload"].(map[string]any)["session"].(map[string]any)
	queue, _ := json.Marshal(session["queued_messages"])
	if !strings.Contains(string(queue), "follow up from Go") || !strings.Contains(string(queue), `"durable":true`) {
		t.Fatalf("Rust lost follow-up: %s", queue)
	}
	requestID := "00000000-0000-4000-8000-000000000032"
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "setDesktopQueuedPrompt", "queuedMessageId": id, "message": nil}}); err != nil {
		t.Fatal(err)
	}
	for {
		var response map[string]any
		if err = client.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response["type"] == "response" && response["requestId"] == requestID {
			if response["outcome"].(map[string]any)["status"] != "ok" {
				t.Fatalf("Rust delete: %+v", response)
			}
			break
		}
	}
	_ = client.Close()
	if err = cmd.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	_ = cmd.Wait()
	db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_journal_mode=WAL&_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	restarted, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	snapshot, _, err := restarted.BeginSessionUpdate(ctx, fixtureID)
	if err != nil || strings.Contains(string(snapshot["queued_messages"]), id) {
		t.Fatalf("Go reload after Rust delete: %s %v", snapshot["queued_messages"], err)
	}
}

func TestDesktopQueueWaitsForRuntimeEvent(t *testing.T) {
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	runtime := "00000000-0000-4000-8000-000000000042"
	runtimeBackend := &StableRuntimeBackend{Hub: hub}
	owner := &blockingRetirementOwner{stopFixture: stopFixture{task: fixtureID}, entered: make(chan struct{}), proceed: make(chan struct{})}
	if err = runtimeBackend.Bind(fixtureID, runtime, owner); err != nil {
		t.Fatal(err)
	}
	poll := make(chan error, 1)
	go func() { _, err := runtimeBackend.PollRuntime(ctx, fixtureID, runtime); poll <- err }()
	<-owner.entered
	b := &FixtureMetadataBackend{Sessions: live, SaveGate: runtimeBackend.WithTaskStateSave}
	id := "00000000-0000-4000-8000-000000000022"
	req := transport.Request{SessionID: fixtureID, Command: json.RawMessage(`{"type":"setDesktopQueuedPrompt","queuedMessageId":"` + id + `","message":{"id":"` + id + `","content":"follow up","created_at":6}}`)}
	done := make(chan error, 1)
	go func() { _, err := b.Handle(ctx, req, ""); done <- err }()
	select {
	case err := <-done:
		close(owner.proceed)
		t.Fatalf("queue edit passed in-flight event: %v", err)
	case <-time.After(25 * time.Millisecond):
	}
	close(owner.proceed)
	if err = <-poll; err != nil {
		t.Fatal(err)
	}
	if err = <-done; err != nil {
		t.Fatal(err)
	}
	snapshot, _, err := live.BeginSessionUpdate(ctx, fixtureID)
	if err != nil || !strings.Contains(string(snapshot["queued_messages"]), id) {
		t.Fatalf("missing committed queue: %s %v", snapshot["queued_messages"], err)
	}
}
