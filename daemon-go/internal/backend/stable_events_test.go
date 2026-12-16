package backend

import (
	"context"
	"encoding/json"
	"errors"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type pollingFixture struct {
	stopFixture
	result storage.StablePageResult
	err    error
}

func (p *pollingFixture) PollAndNotify(_ context.Context, wait, _, _ uint64, _ func() (string, error), notify func([]storage.StableDriverEvent), _ func() bool) (storage.StablePageResult, error) {
	if wait != 0 {
		panic("poll must not block task operations")
	}
	if p.result.Committed {
		notify(p.result.Events)
	}
	return p.result, p.err
}

func TestPollRuntimePublishesCommittedEventsOnLostAckAndFencesOldOwner(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const replacement = "00000000-0000-4000-8000-000000000003"
	lost := errors.New("lost acknowledgement")
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	fixture := &pollingFixture{stopFixture: stopFixture{task: task}, result: storage.StablePageResult{Committed: true, AckErr: lost, Events: []storage.StableDriverEvent{{Kind: "textDelta", Payload: json.RawMessage(`"hello"`)}}}}
	backend := &StableRuntimeBackend{Hub: hub}
	if err = backend.Bind(task, runtime, fixture); err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	committed, err := backend.PollRuntime(context.Background(), task, runtime)
	if !committed || !errors.Is(err, lost) {
		t.Fatalf("commit %v err %v", committed, err)
	}
	select {
	case event := <-sub.Messages:
		if event.Event.Kind != "textDelta" || string(event.Event.Payload) != `"hello"` {
			t.Fatalf("event %+v", event)
		}
	case <-time.After(time.Second):
		t.Fatal("committed event missing")
	}
	fixture.result = storage.StablePageResult{Events: []storage.StableDriverEvent{{Kind: "error", Payload: json.RawMessage(`"partial"`)}}}
	if _, err = backend.PollRuntime(context.Background(), task, runtime); err != nil {
		t.Fatal(err)
	}
	select {
	case event := <-sub.Messages:
		t.Fatalf("uncommitted event leaked: %+v", event)
	default:
	}
	if err = backend.Bind(task, replacement, &stopFixture{task: task}); err != nil {
		t.Fatal(err)
	}
	if _, err = backend.PollRuntime(context.Background(), task, runtime); err == nil {
		t.Fatal("old runtime was not fenced")
	}
}
