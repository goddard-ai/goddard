package transport

import (
	"context"
	"encoding/json"
	"errors"
	"sync/atomic"
	"testing"
	"time"
)

type cancelBackend struct {
	started     chan struct{}
	signal      chan struct{}
	release     chan struct{}
	stopReceipt chan bool
	calls       atomic.Int32
}

func (b *cancelBackend) Handle(ctx context.Context, r Request, _ string) (json.RawMessage, error) {
	c := CancellationFromContext(ctx)
	b.calls.Add(1)
	if r.RequestID == "active" {
		if err := c.BindRuntime("runtime", func() { b.signal <- struct{}{} }); err != nil {
			return nil, err
		}
		close(b.started)
		<-b.release
		c.SettleOperation()
	} else if r.RequestID == "stop" {
		b.stopReceipt <- c.SignalledOperationSettled()
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
func TestRuntimeStopSignalsOnlyOwnedOperation(t *testing.T) {
	hub, _ := NewHub()
	backend := &cancelBackend{started: make(chan struct{}), signal: make(chan struct{}, 4), release: make(chan struct{}), stopReceipt: make(chan bool, 1)}
	cache := &ResponseCache{}
	q := NewRuntimeQueues(&Dispatcher{Hub: hub, Cache: cache, Backend: backend})
	request := func(id, kind, runtime string) Request {
		return Request{RequestID: id, SessionID: "s", RuntimeID: runtime, Command: json.RawMessage(`{"type":"` + kind + `"}`)}
	}
	active, err := q.Submit(context.Background(), request("active", "prompt", "runtime"), Admission{}, 1)
	if err != nil {
		t.Fatal(err)
	}
	select {
	case <-backend.started:
	case <-time.After(time.Second):
		t.Fatal("operation did not bind")
	}
	wrong, _ := q.Submit(context.Background(), request("wrong", "cancel", "other"), Admission{}, 1)
	agent, _ := q.Submit(context.Background(), request("agent", "cancel", "runtime"), Admission{AgentTask: "scoped"}, 1)
	if err := cache.Store("cached", json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`)); err != nil {
		t.Fatal(err)
	}
	cached, _ := q.Submit(context.Background(), request("cached", "cancel", "runtime"), Admission{}, 1)
	select {
	case <-backend.signal:
		t.Fatal("wrong, agent or cached stop signalled")
	default:
	}
	stop, _ := q.Submit(context.Background(), request("stop", "cancel", "runtime"), Admission{}, 1)
	select {
	case <-backend.signal:
	case <-time.After(time.Second):
		t.Fatal("stop did not signal promptly")
	}
	select {
	case <-stop:
		t.Fatal("stop bypassed FIFO")
	default:
	}
	close(backend.release)
	<-active
	<-wrong
	<-agent
	<-cached
	<-stop
	if !<-backend.stopReceipt {
		t.Fatal("stop lost its settled operation receipt")
	}
}
func TestRuntimeCancellationDeliveryGate(t *testing.T) {
	c := &RuntimeCancellation{}
	var called atomic.Int32
	if err := c.BindRuntime("r", func() { called.Add(1) }); err != nil {
		t.Fatal(err)
	}
	if c.signal("other") || c.IsCancelled() {
		t.Fatal("wrong runtime signalled")
	}
	if !c.signal("r") || called.Load() != 1 || !c.IsCancelled() {
		t.Fatal("signal missing")
	}
	if err := c.Deliver(func() error { t.Error("delivered after stop"); return nil }); !errors.Is(err, ErrRuntimeStopped) {
		t.Fatalf("delivery error %v", err)
	}
}

func TestRuntimeCancellationBeforeOptionsBinding(t *testing.T) {
	c := &RuntimeCancellation{runtime: "r", prebind: true}
	done := c.Done()
	if c.signal("other") || c.IsCancelled() {
		t.Fatal("wrong runtime signalled")
	}
	if !c.signal("r") || !c.IsCancelled() {
		t.Fatal("early stop was lost")
	}
	select {
	case <-done:
	default:
		t.Fatal("cancellation did not wake gate waiters")
	}
	var called atomic.Int32
	if err := c.BindRuntime("r", func() { called.Add(1) }); err != nil {
		t.Fatal(err)
	}
	if called.Load() != 1 {
		t.Fatal("late binding did not receive stop")
	}
	if err := c.Deliver(func() error { t.Fatal("delivered after early stop"); return nil }); !errors.Is(err, ErrRuntimeStopped) {
		t.Fatalf("delivery error %v", err)
	}
}

func TestRuntimeCancellationSerializesDeliveryAndStop(t *testing.T) {
	c := &RuntimeCancellation{}
	wire := make(chan string, 3)
	if err := c.BindRuntime("r", func() { wire <- "stop" }); err != nil {
		t.Fatal(err)
	}
	entered := make(chan struct{})
	release := make(chan struct{})
	delivered := make(chan error, 1)
	go func() {
		delivered <- c.Deliver(func() error {
			close(entered)
			<-release
			wire <- "prompt"
			return nil
		})
	}()
	<-entered
	stopped := make(chan bool, 1)
	started := make(chan struct{})
	go func() { close(started); stopped <- c.signal("r") }()
	<-started
	select {
	case <-wire:
		t.Fatal("stop passed active enqueue")
	default:
	}
	close(release)
	if err := <-delivered; err != nil {
		t.Fatal(err)
	}
	if !<-stopped {
		t.Fatal("stop did not signal")
	}
	if len(wire) != 2 || <-wire != "prompt" || <-wire != "stop" {
		t.Fatal("expected prompt followed by stop")
	}
	if err := c.Deliver(func() error { wire <- "late"; return nil }); !errors.Is(err, ErrRuntimeStopped) || len(wire) != 0 {
		t.Fatalf("late enqueue: %v", err)
	}
}
