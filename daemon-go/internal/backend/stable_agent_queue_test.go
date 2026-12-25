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

type queueDrainFixture struct {
	stopFixture
	calls int
}

func TestAgentSteerPublicationFollowsRuntimeRoute(t *testing.T) {
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	const runtime = "10000000-0000-4000-8000-000000000001"
	const delivery = "10000000-0000-4000-8000-000000000002"
	b := &StableRuntimeBackend{Hub: hub}
	if err = b.Bind(fixtureID, runtime, &stopFixture{task: fixtureID}); err != nil {
		t.Fatal(err)
	}
	data := json.RawMessage(`{"message":"hello"}`)
	route := b.routes[fixtureID]
	route.mu.Lock()
	err = b.PublishAgentSteer(fixtureID, runtime, delivery, "steerAccepted", data)
	route.mu.Unlock()
	if !errors.Is(err, storage.ErrAgentPromptScheduleUnavailable) {
		t.Fatalf("busy route was not deferred: %v", err)
	}
	if err = b.PublishAgentSteer(fixtureID, runtime, delivery, "steerAccepted", data); err != nil {
		t.Fatal(err)
	}
	if err = b.PublishAgentSteer(fixtureID, runtime, delivery, "steerAccepted", data); err != nil {
		t.Fatal(err)
	}
	if err = b.PublishAgentSteer(fixtureID, "10000000-0000-4000-8000-000000000003", delivery, "steerAccepted", data); err == nil {
		t.Fatal("stale runtime published steer")
	}
	if len(sub.Messages) != 1 || (<-sub.Messages).Event.Kind != "steerAccepted" {
		t.Fatal("acceptance was not emitted exactly once")
	}
}

func (o *queueDrainFixture) DrainAgentQueueOnce(_ context.Context, _, _ uint64, _ func() (string, error), notify func(storage.SubmittedPrompt)) (bool, error) {
	o.calls++
	sender := "10000000-0000-4000-8000-000000000003"
	notify(storage.SubmittedPrompt{Message: "hello", TurnID: "10000000-0000-4000-8000-000000000004", MessageID: "10000000-0000-4000-8000-000000000005", SentByTask: &sender})
	return true, nil
}

func TestAgentQueueWakeAndPublicationFollowRuntimeOwner(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err = live.BeginSessionUpdate(ctx, fixtureID); err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	const runtime = "10000000-0000-4000-8000-000000000001"
	owner := &queueDrainFixture{stopFixture: stopFixture{task: fixtureID}}
	b := &StableRuntimeBackend{Hub: hub, Sessions: live, ExperimentalAgentQueueDrain: true}
	if err = b.Bind(fixtureID, runtime, owner); err != nil {
		t.Fatal(err)
	}
	route := b.routes[fixtureID]
	route.pump = &runtimeEventPump{ctx: ctx, wake: make(chan struct{}, 1)}
	route.queuePump = route.pump
	if err = b.drainAgentQueue(ctx, fixtureID, runtime, route); err != nil || owner.calls != 0 {
		t.Fatal("queue drained before daemon route activation")
	}
	route.queueReady = true
	route.mu.Lock()
	wakeDone := make(chan bool, 1)
	go func() { wakeDone <- b.WakeAgentQueue(fixtureID, runtime) }()
	var wakeWorked bool
	select {
	case wakeWorked = <-wakeDone:
	case <-time.After(time.Second):
	}
	route.mu.Unlock()
	if !wakeWorked {
		t.Fatal("queue wake blocked on a busy runtime route")
	}
	route.mu.Lock()
	if err := b.ScheduleAgentPrompt(fixtureID); !errors.Is(err, storage.ErrAgentPromptScheduleUnavailable) {
		route.mu.Unlock()
		t.Fatalf("busy route did not defer queue publication: %v", err)
	}
	route.mu.Unlock()
	if err := b.ScheduleAgentPrompt(fixtureID); err != nil {
		t.Fatalf("queue publication: %v", err)
	}
	select {
	case message := <-sub.Messages:
		if message.Type != "event" || message.Event.Kind != "queuedMessagesChanged" {
			t.Fatalf("unexpected queued event: %+v", message)
		}
	default:
		t.Fatal("queue admission was not published")
	}
	if !b.WakeAgentQueue(fixtureID, runtime) || !b.WakeAgentQueue(fixtureID, runtime) || len(route.pump.wake) != 1 {
		t.Fatal("queue wake was not coalesced")
	}
	if b.WakeAgentQueue(fixtureID, "10000000-0000-4000-8000-000000000002") {
		t.Fatal("stale runtime accepted queue wake")
	}
	if err = b.drainAgentQueue(ctx, fixtureID, runtime, route); err != nil || owner.calls != 1 {
		t.Fatalf("queue drain: %v", err)
	}
	for _, kind := range []string{"promptSubmitted", "queuedMessagesChanged"} {
		select {
		case message := <-sub.Messages:
			if message.Type != "event" || message.Event.Kind != kind || !json.Valid(message.Event.Payload) {
				t.Fatalf("unexpected queue event: %+v", message)
			}
		default:
			t.Fatalf("missing %s event", kind)
		}
	}
	cancel()
	if b.WakeAgentQueue(fixtureID, runtime) {
		t.Fatal("stopped pump accepted queue wake")
	}
	if err = b.drainAgentQueue(context.Background(), fixtureID, runtime, route); err == nil || owner.calls != 1 {
		t.Fatal("stopped pump drained the queue")
	}
}
