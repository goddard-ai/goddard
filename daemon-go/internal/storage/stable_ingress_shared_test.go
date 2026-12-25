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
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type cancelledQuestionBackend struct{ started chan struct{} }

func (b cancelledQuestionBackend) Handle(ctx context.Context, _ transport.Request, _ string) (json.RawMessage, error) {
	close(b.started)
	<-ctx.Done()
	return json.RawMessage(`{"status":"ok","payload":{"type":"agentAskResult","outcome":{"type":"cancelled"}}}`), nil
}

func TestSharedIngressKeepsOtherTasksAlive(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "host")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	host := exec.Command(binary, "--root", root, "--namespace", "go-shared-ingress")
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
			if info, err := os.Lstat(socket.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(info, socket.info) {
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
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	registry := &runtimeipc.ControllerRegistry{}
	controller, err := registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	fixture := newSavedTranscript(t, 1)
	manager := NewStableRuntimeManager(fixture.writer, registry)
	const daemon = "10000000-0000-4000-8000-000000000100"
	var handles [2]*ManagedStableAttachment
	var refs [2]runtimeipc.SessionRef
	var cancels [2]context.CancelFunc
	var results [2]<-chan error
	started := make(chan struct{})
	askStarted := make(chan struct{})
	for i := range handles {
		task := fmt.Sprintf("10000000-0000-4000-8000-%012d", i+1)
		refs[i] = runtimeipc.SessionRef{SessionID: fmt.Sprintf("20000000-0000-4000-8000-%012d", i+1), Generation: 1}
		a := &ManagedStableAttachment{manager: manager, taskID: task, owner: controller, attachment: &StableAttachment{row: StableLink{SessionID: task, RuntimeSessionID: refs[i].SessionID, Generation: 1, Status: "live"}}}
		manager.attachments[task] = a
		life, stop := context.WithCancel(ctx)
		cancels[i] = stop
		want := task
		results[i], err = a.StartIngressService(life, daemon, func(ctx context.Context, task, runtime string, request runtimeipc.ForwardedRequest) json.RawMessage {
			if task != want || runtime != daemon {
				return json.RawMessage(`"wrong owner"`)
			}
			if string(request.Subject) == `"wait"` {
				close(started)
				<-ctx.Done()
				return json.RawMessage(`"canceled"`)
			}
			if string(request.Subject) == `{"type":"agentAsk"}` {
				return transport.ExecuteDeferredAgentIngress(ctx, cancelledQuestionBackend{started: askStarted}, task, runtime, request.RequestID, request.Subject)
			}
			return json.RawMessage(fmt.Sprintf("%q", task))
		})
		if err != nil {
			t.Fatal(err)
		}
		handles[i] = a
	}
	defer cancels[0]()
	defer cancels[1]()
	route := manager.IngressRoute(controller, func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage {
		return json.RawMessage(`"wrong executor"`)
	})
	check := func(i int) {
		t.Helper()
		request := runtimeipc.ForwardedRequest{Session: refs[i]}
		task, _, run, release := route(ctx, request, false)
		if run == nil || release == nil {
			t.Fatalf("task %d was not routed", i)
		}
		got := string(run(ctx, request))
		release()
		if got != fmt.Sprintf("%q", task) {
			t.Fatalf("task %d used wrong executor: %s", i, got)
		}
	}
	check(0)
	check(1)
	manager.mu.Lock()
	shared := manager.ingressServices[controller]
	count := len(manager.ingressServices)
	members := shared.members
	manager.mu.Unlock()
	if count != 1 || members != 2 {
		t.Fatalf("expected one shared service for two tasks, got %d services and %d members", count, members)
	}
	request := runtimeipc.ForwardedRequest{Session: refs[0], Subject: json.RawMessage(`"wait"`)}
	_, _, run, release := route(ctx, request, false)
	if run == nil || release == nil {
		t.Fatal("task with in-flight request was not routed")
	}
	finished := make(chan json.RawMessage, 1)
	go func() { defer release(); finished <- run(ctx, request) }()
	select {
	case <-started:
	case <-ctx.Done():
		t.Fatal(ctx.Err())
	}
	question := runtimeipc.ForwardedRequest{RequestID: "30000000-0000-4000-8000-000000000001", Session: refs[0], Class: "cli", Subject: json.RawMessage(`{"type":"agentAsk"}`)}
	task, session, runQuestion, releaseQuestion := route(ctx, question, false)
	if runQuestion == nil || releaseQuestion == nil {
		t.Fatal("question was not routed")
	}
	questionResult := make(chan json.RawMessage, 1)
	go func() {
		defer releaseQuestion()
		questionResult <- ServeStableIngress(ctx, fixture.writer.db, task, session, question, 1, runQuestion)
	}()
	select {
	case <-askStarted:
	case <-ctx.Done():
		t.Fatal("question did not start")
	}
	cancels[0]()
	select {
	case outcome := <-questionResult:
		if !strings.Contains(string(outcome), `"outcome":"uncertain"`) {
			t.Fatalf("retired attachment reported a completed question: %s", outcome)
		}
	case <-ctx.Done():
		t.Fatal("retired question did not finish")
	}
	if outcome := ServeStableIngress(ctx, fixture.writer.db, task, session, question, 2, runQuestion); !strings.Contains(string(outcome), `"outcome":"uncertain"`) {
		t.Fatalf("interrupted question receipt changed on retry: %s", outcome)
	}
	select {
	case got := <-finished:
		if string(got) != `"canceled"` {
			t.Fatalf("in-flight request returned %s", got)
		}
	case <-ctx.Done():
		t.Fatal("retiring task did not cancel its in-flight request")
	}
	select {
	case err := <-results[0]:
		if !errors.Is(err, context.Canceled) {
			t.Fatalf("first task: %v", err)
		}
	case <-ctx.Done():
		t.Fatal(ctx.Err())
	}
	if _, _, run, _ := route(ctx, runtimeipc.ForwardedRequest{Session: refs[0]}, false); run != nil {
		t.Fatal("retired task was routed")
	}
	check(1)
	select {
	case err := <-results[1]:
		t.Fatalf("remaining task stopped: %v", err)
	default:
	}
	cancels[1]()
	select {
	case err := <-results[1]:
		if !errors.Is(err, context.Canceled) {
			t.Fatalf("second task: %v", err)
		}
	case <-ctx.Done():
		t.Fatal(ctx.Err())
	}
	select {
	case <-shared.done:
	case <-ctx.Done():
		t.Fatal("shared service did not stop")
	}
}
