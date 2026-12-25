//go:build darwin || linux

package runtimeipc

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestSharedEventSubscriptionsAgainstRustHost(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "runtime")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	host := exec.Command(binary, "--root", root, "--namespace", "go-shared-events", "--enable-fake-adapter", "--event-stdin")
	stdin, err := host.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := host.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = host.Start(); err != nil {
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
		endpoint, err := ReadEndpoint(root)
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
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	registry := &ControllerRegistry{}
	owner, err := registry.Get(ctx, root, identity.Controller, CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	const count = 12
	var subscriptions [count]*EventSubscription
	var cursors [count]EventCursor
	var results [count]chan error
	var stops [count]context.CancelFunc
	stream := owner.TaskStream()
	defer stream.Close()
	for i := range subscriptions {
		id := fmt.Sprintf("10000000-0000-4000-8000-%012d", i+1)
		command := fmt.Sprintf("20000000-0000-4000-8000-%012d", i+1)
		action := json.RawMessage(fmt.Sprintf(`{"op":"admitSession","sessionId":%q,"adapter":"fake","launch":null,"requested":{"options":null}}`, id))
		receipt, err := owner.Execute(ctx, command, nil, action)
		if err != nil || !strings.Contains(string(receipt.Disposition), `"state":"terminal"`) {
			t.Fatalf("admit %d: %s %v", i, receipt.Disposition, err)
		}
		cursors[i] = EventCursor{SessionID: id, Generation: 1}
		page, err := stream.Events(ctx, owner.Grant().Epoch, cursors[i], 0)
		if err != nil {
			t.Fatal(err)
		}
		cursors[i].Applied = page.HighWater
		if err := stream.Acknowledge(ctx, owner.Grant().Epoch, cursors[i]); err != nil {
			t.Fatal(err)
		}
		subscriptions[i], err = owner.OpenEventSubscription(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer subscriptions[i].Close()
		life, stop := context.WithCancel(ctx)
		stops[i] = stop
		defer stop()
		results[i] = make(chan error, 1)
		go func(i int) { results[i] <- subscriptions[i].Wait(life, owner.Grant().Epoch, cursors[i]) }(i)
	}
	// Wait until all cursors have actually entered the shared monitor.
	for {
		owner.eventHub.mu.Lock()
		n := len(owner.eventHub.pending)
		owner.eventHub.mu.Unlock()
		if n == count {
			break
		}
		if ctx.Err() != nil {
			t.Fatalf("only %d subscriptions registered", n)
		}
		time.Sleep(time.Millisecond)
	}
	stops[0]()
	if err := <-results[0]; !errors.Is(err, context.Canceled) {
		t.Fatalf("canceled subscription: %v", err)
	}
	if _, err := stream.Reconcile(ctx, owner.Grant().Epoch); err != nil {
		t.Fatalf("control request while waiting: %v", err)
	}
	replies := bufio.NewReader(stdout)
	localWake := make(chan struct{}, 1)
	woken := make(chan error, 1)
	go func() {
		local, err := subscriptions[0].WaitOrWake(ctx, owner.Grant().Epoch, cursors[0], localWake)
		if err == nil && !local {
			err = errors.New("host readiness arrived before local work")
		}
		woken <- err
	}()
	for {
		owner.eventHub.mu.Lock()
		pending := owner.eventHub.pending[subscriptions[0]] != nil
		owner.eventHub.mu.Unlock()
		if pending {
			break
		}
		if ctx.Err() != nil {
			t.Fatal("local wake subscription did not start")
		}
		time.Sleep(time.Millisecond)
	}
	localWake <- struct{}{}
	if err := <-woken; err != nil {
		t.Fatalf("local wake: %v", err)
	}
	go func() { results[0] <- subscriptions[0].Wait(ctx, owner.Grant().Epoch, cursors[0]) }()
	payload, _ := json.Marshal(map[string]any{"sessionId": cursors[0].SessionID, "event": map[string]any{"kind": "terminated", "reason": map[string]any{"kind": "requested"}}})
	if _, err := fmt.Fprintln(stdin, string(payload)); err != nil {
		t.Fatal(err)
	}
	if line, err := replies.ReadString('\n'); err != nil || strings.TrimSpace(line) != `{"accepted":true}` {
		t.Fatalf("fixture event after local wake: %q %v", line, err)
	}
	select {
	case err := <-results[0]:
		if err != nil {
			t.Fatalf("host readiness after local wake: %v", err)
		}
	case <-ctx.Done():
		t.Fatal("host event did not arrive after local wake")
	}
	if page, err := stream.Events(ctx, owner.Grant().Epoch, cursors[0], 0); err != nil || len(page.Events) == 0 {
		t.Fatalf("host event lost after local wake: %+v %v", page, err)
	}
	for i := count - 1; i >= 1; i-- {
		payload, _ := json.Marshal(map[string]any{"sessionId": cursors[i].SessionID, "event": map[string]any{"kind": "terminated", "reason": map[string]any{"kind": "requested"}}})
		if _, err := fmt.Fprintln(stdin, string(payload)); err != nil {
			t.Fatal(err)
		}
		line, err := replies.ReadString('\n')
		if err != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("fixture event: %q %v", line, err)
		}
		select {
		case err := <-results[i]:
			if err != nil {
				t.Fatalf("session %d: %v", i, err)
			}
		case <-ctx.Done():
			t.Fatalf("session %d did not wake: %v", i, ctx.Err())
		}
		page, err := stream.Events(ctx, owner.Grant().Epoch, cursors[i], 0)
		if err != nil || len(page.Events) == 0 {
			t.Fatalf("session %d lost its event: %+v %v", i, page, err)
		}
		cursors[i].Applied = page.HighWater
		if err := stream.Acknowledge(ctx, owner.Grant().Epoch, cursors[i]); err != nil {
			t.Fatal(err)
		}
		if i > 1 {
			select {
			case err := <-results[i-1]:
				t.Fatalf("unrelated session woke: %v", err)
			default:
			}
		}
	}
	for _, i := range []int{1, 2} {
		go func(i int) { results[i] <- subscriptions[i].Wait(ctx, owner.Grant().Epoch, cursors[i]) }(i)
	}
	for {
		owner.eventHub.mu.Lock()
		n := len(owner.eventHub.pending)
		owner.eventHub.mu.Unlock()
		if n == 2 {
			break
		}
		if ctx.Err() != nil {
			t.Fatalf("only %d host-loss waiters registered", n)
		}
		time.Sleep(time.Millisecond)
	}
	if err := host.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	for _, i := range []int{1, 2} {
		select {
		case err := <-results[i]:
			if err == nil {
				t.Fatalf("session %d missed host loss", i)
			}
		case <-ctx.Done():
			t.Fatalf("session %d did not report host loss", i)
		}
	}
}
