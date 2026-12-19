//go:build darwin || linux

package storage

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// Exercise real admitted attachments with their ingress and event supervisors
// at a task count greater than the Rust host's ordinary connection limit.
func TestManyManagedTasksShareHostConnections(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "runtime")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	host := exec.Command(binary, "--root", root, "--namespace", "go-many-tasks", "--enable-fake-codex")
	if err := host.Start(); err != nil {
		t.Fatal(err)
	}
	var sockets []struct {
		path string
		info os.FileInfo
	}
	defer func() {
		_ = host.Process.Kill()
		_ = host.Wait()
		for _, socket := range sockets {
			if info, err := os.Lstat(socket.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(socket.info, info) {
				_ = os.Remove(socket.path)
			}
		}
	}()
	deadline := time.Now().Add(15 * time.Second)
	for {
		endpoint, err := runtimeipc.ReadEndpoint(root)
		if err == nil {
			paths := []string{endpoint.Socket}
			if endpoint.EmergencySocket != nil {
				paths = append(paths, *endpoint.EmergencySocket)
			}
			for _, path := range paths {
				if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, struct {
						path string
						info os.FileInfo
					}{path, info})
				}
			}
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("runtime fixture did not publish endpoint")
		}
		time.Sleep(10 * time.Millisecond)
	}
	data, err := os.ReadFile(filepath.Join(root, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct {
		Controller string `json:"controller"`
	}
	if err := json.Unmarshal(data, &identity); err != nil || identity.Controller == "" {
		t.Fatal("invalid runtime identity")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	fixture := newSavedTranscript(t, 1)
	fixture.save(t)
	const count = 10
	var ids [count]string
	conn, err := fixture.writer.db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	for i := range ids {
		ids[i] = fmt.Sprintf("10000000-0000-4000-8000-%012d", i+1)
		columns := SessionColumns{ID: ids[i], ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
		detail, err := ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		delete(detail, "detail_loaded")
		detail["messages"] = []any{map[string]any{"id": fmt.Sprintf("30000000-0000-4000-8000-%012d", i+1), "role": "user", "content": "hello", "created_at": 1, "streaming": false}}
		raw, err := json.Marshal(detail)
		if err != nil {
			t.Fatal(err)
		}
		var fields map[string]json.RawMessage
		if err := json.Unmarshal(raw, &fields); err != nil {
			t.Fatal(err)
		}
		write, err := PrepareNewSessionWrite(columns, fields)
		if err != nil {
			t.Fatal(err)
		}
		if err := write.Write(ctx, conn); err != nil {
			t.Fatal(err)
		}
	}
	_ = conn.Close()
	live, err := LoadLiveSessions(ctx, fixture.writer.db)
	if err != nil {
		t.Fatal(err)
	}
	manager := NewStableRuntimeManager(live, &runtimeipc.ControllerRegistry{})
	var handles [count]*ManagedStableAttachment
	var waiters [count]*StableEventWaiter
	var ingress [count]<-chan error
	for i := range ids {
		runtime := fmt.Sprintf("20000000-0000-4000-8000-%012d", i+1)
		opts := StableAdmissionOptions{Provider: "codex", Mode: "autoAcceptEdits", CWD: t.TempDir(), Binary: "/fixture/codex"}
		handles[i], err = manager.Admit(ctx, ids[i], runtime, root, identity.Controller, runtimeipc.CurrentHello(), opts, 1)
		if err != nil {
			t.Fatalf("admit task %d: %v", i, err)
		}
		defer handles[i].Close()
		ingress[i], err = handles[i].StartIngressService(ctx, "40000000-0000-4000-8000-000000000001", func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage {
			return json.RawMessage(`{"outcome":"completed","result":null}`)
		})
		if err != nil {
			t.Fatalf("task %d ingress: %v", i, err)
		}
		waiters[i], err = handles[i].OpenEventWaiter(ctx)
		if err != nil {
			t.Fatalf("task %d waiter: %v", i, err)
		}
		defer waiters[i].Close()
	}
	type waitResult struct {
		index int
		err   error
	}
	results := make(chan waitResult, count)
	for i, waiter := range waiters {
		go func(i int, waiter *StableEventWaiter) { results <- waitResult{i, waiter.Wait(ctx)} }(i, waiter)
	}
	var idCount atomic.Uint64
	newID := func() (string, error) {
		return fmt.Sprintf("50000000-0000-4000-8000-%012d", idCount.Add(1)), nil
	}
	polls := make(chan waitResult, count)
	for i, handle := range handles {
		// Poll is a gated task operation and exercises leased control streams
		// while all ingress services and waiters are active.
		go func(i int, handle *ManagedStableAttachment) {
			_, err := handle.Poll(ctx, 0, 1, 1000, newID)
			polls <- waitResult{i, err}
		}(i, handle)
	}
	for range handles {
		result := <-polls
		if result.err != nil {
			t.Fatalf("task %d poll: %v", result.index, result.err)
		}
	}
	for i := range handles {
		select {
		case err := <-ingress[i]:
			t.Fatalf("task %d ingress stopped: %v", i, err)
		default:
		}
	}
	if err := handles[0].Close(); err != nil {
		t.Fatal(err)
	}
	if _, err := handles[count-1].Poll(ctx, 0, 1, 1000, newID); err != nil {
		t.Fatalf("remaining task after retirement: %v", err)
	}
	for i := 1; i < count; i++ {
		select {
		case err := <-ingress[i]:
			t.Fatalf("task %d ingress stopped: %v", i, err)
		default:
		}
	}
	remaining := count
	for len(results) > 0 {
		result := <-results
		remaining--
		if result.err != nil && result.index != 0 {
			t.Fatalf("task %d waiter stopped: %v", result.index, result.err)
		}
	}
	cancel()
	for range remaining {
		select {
		case result := <-results:
			if result.err != nil && !errors.Is(result.err, context.Canceled) && result.index != 0 {
				t.Fatalf("task %d waiter: %v", result.index, result.err)
			}
		case <-time.After(3 * time.Second):
			t.Fatal("waiters did not cancel")
		}
	}
}
