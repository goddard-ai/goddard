package backend

import (
	"context"
	"encoding/json"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type closingRuntimeFixture struct {
	pollingFixture
	entered, release chan struct{}
}

func (f *closingRuntimeFixture) Close() error { close(f.entered); <-f.release; return nil }

func TestAttachWaitsForTerminatedRuntimeRetirement(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	fixture := &closingRuntimeFixture{pollingFixture: pollingFixture{stopFixture: stopFixture{task: task}, result: storage.StablePageResult{Committed: true, Terminated: true}}, entered: make(chan struct{}), release: make(chan struct{})}
	backend := &StableRuntimeBackend{Hub: hub}
	if err = backend.Bind(task, runtime, fixture); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { _, err := backend.PollRuntime(context.Background(), task, runtime); done <- err }()
	select {
	case <-fixture.entered:
	case <-time.After(time.Second):
		t.Fatal("retirement did not begin")
	}
	request := transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"attachSession"}`)}
	started := make(chan struct{})
	result := make(chan json.RawMessage, 1)
	go func() {
		close(started)
		raw, err := backend.Handle(context.Background(), request, "")
		if err != nil {
			result <- nil
		} else {
			result <- raw
		}
	}()
	<-started
	select {
	case got := <-result:
		t.Fatalf("attach returned before retirement: %s", got)
	default:
	}
	close(fixture.release)
	if err = <-done; err != nil {
		t.Fatal(err)
	}
	select {
	case raw := <-result:
		var response struct {
			Payload struct {
				RuntimeID                *string `json:"runtimeId"`
				SupportsSteer            bool    `json:"supportsSteer"`
				SupportsUserInputActions bool    `json:"supportsUserInputActions"`
			} `json:"payload"`
		}
		if err = json.Unmarshal(raw, &response); err != nil || response.Payload.RuntimeID != nil || response.Payload.SupportsSteer || response.Payload.SupportsUserInputActions {
			t.Fatalf("retired response: %s %v", raw, err)
		}
	case <-time.After(time.Second):
		t.Fatal("attach did not finish")
	}
	if _, err = backend.Handle(context.Background(), request, "agent"); err == nil {
		t.Fatal("agent was allowed to attach")
	}
}
