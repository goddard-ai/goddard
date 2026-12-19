package transport

import (
	"context"
	"encoding/json"
	"errors"
	"sync"
	"testing"
	"time"
)

type queueBackend struct {
	started chan Request
	release chan struct{}
	mu      sync.Mutex
	order   []string
}

func (b *queueBackend) Handle(_ context.Context, r Request, _ string) (json.RawMessage, error) {
	b.started <- r
	if r.RequestID == "hold" || r.RequestID == "hold-"+r.SessionID {
		<-b.release
	}
	b.mu.Lock()
	b.order = append(b.order, r.RequestID)
	b.mu.Unlock()
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
func waitStart(t *testing.T, ch <-chan Request) Request {
	t.Helper()
	select {
	case r := <-ch:
		return r
	case <-time.After(3 * time.Second):
		t.Fatal("worker did not start")
		return Request{}
	}
}
func TestRuntimeQueuesOrderingAndIndependence(t *testing.T) {
	hub, _ := NewHub()
	backend := &queueBackend{started: make(chan Request, 10), release: make(chan struct{})}
	q := NewRuntimeQueues(&Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend})
	request := func(session, id string) Request {
		return Request{RequestID: id, SessionID: session, Command: json.RawMessage(`{"type":"prompt"}`)}
	}
	first, _ := q.Submit(context.Background(), request("a", "hold"), Admission{}, 1)
	waitStart(t, backend.started)
	second, _ := q.Submit(context.Background(), request("a", "second"), Admission{}, 1)
	other, _ := q.Submit(context.Background(), request("b", "other"), Admission{}, 1)
	if r := waitStart(t, backend.started); r.RequestID != "other" {
		t.Fatalf("started %+v", r)
	}
	select {
	case <-other:
	case <-time.After(time.Second):
		t.Fatal("other session blocked")
	}
	select {
	case <-second:
		t.Fatal("same-session order violated")
	default:
	}
	close(backend.release)
	<-first
	if r := waitStart(t, backend.started); r.RequestID != "second" {
		t.Fatalf("started %+v", r)
	}
	<-second
}
func TestRuntimeQueueCapacityAndControlReserve(t *testing.T) {
	hub, _ := NewHub()
	backend := &queueBackend{started: make(chan Request, runtimeQueueLimit+runtimeControlReserve+2), release: make(chan struct{})}
	q := NewRuntimeQueues(&Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend})
	makeRequest := func(id, kind string) Request {
		return Request{RequestID: id, SessionID: "s", Command: json.RawMessage(`{"type":"` + kind + `"}`)}
	}
	first, _ := q.Submit(context.Background(), makeRequest("hold", "prompt"), Admission{}, 1)
	waitStart(t, backend.started)
	var replies []<-chan RuntimeResult
	for i := 0; i < runtimeQueueLimit; i++ {
		result, err := q.Submit(context.Background(), makeRequest(nilRequestID, "prompt"), Admission{}, 1)
		if err != nil {
			t.Fatal(err)
		}
		replies = append(replies, result)
	}
	if _, err := q.Submit(context.Background(), makeRequest("extra", "prompt"), Admission{}, 1); !errors.Is(err, ErrRuntimeQueueFull) {
		t.Fatalf("ordinary admission: %v", err)
	}
	for i := 0; i < runtimeControlReserve; i++ {
		result, err := q.Submit(context.Background(), makeRequest(nilRequestID, "cancel"), Admission{}, 1)
		if err != nil {
			t.Fatal(err)
		}
		replies = append(replies, result)
	}
	if _, err := q.Submit(context.Background(), makeRequest("extra", "cancel"), Admission{}, 1); !errors.Is(err, ErrRuntimeQueueFull) {
		t.Fatalf("control admission: %v", err)
	}
	close(backend.release)
	<-first
	for _, result := range replies {
		<-result
	}
}
func TestRuntimeQueueByteBudgets(t *testing.T) {
	if runtimeMailboxBytes != 48*1024*1024 || runtimeTotalQueuedBytes != 4*runtimeMailboxBytes {
		t.Fatal("runtime queue budgets differ from waku-server")
	}
	hub, _ := NewHub()
	backend := &queueBackend{started: make(chan Request, 16), release: make(chan struct{})}
	q := NewRuntimeQueues(&Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend})
	req := func(session, id string) Request {
		return Request{RequestID: id, SessionID: session, Command: json.RawMessage(`{"type":"prompt"}`)}
	}
	var holds []<-chan RuntimeResult
	for _, s := range []string{"a", "b", "c", "d"} {
		result, err := q.Submit(context.Background(), req(s, "hold-"+s), Admission{}, 0)
		if err != nil {
			t.Fatal(err)
		}
		holds = append(holds, result)
		waitStart(t, backend.started)
	}
	var queued []<-chan RuntimeResult
	for _, s := range []string{"a", "b", "c", "d"} {
		result, err := q.Submit(context.Background(), req(s, "accepted-"+s), Admission{}, runtimeMailboxBytes)
		if err != nil {
			t.Fatal(err)
		}
		queued = append(queued, result)
		if _, err := q.Submit(context.Background(), req(s, "extra-"+s), Admission{}, 1); !errors.Is(err, ErrRuntimeQueueFull) {
			t.Fatalf("local byte budget not enforced for %s", s)
		}
	}
	if _, err := q.Submit(context.Background(), req("e", "extra"), Admission{}, 1); !errors.Is(err, ErrRuntimeQueueFull) {
		t.Fatal("global byte budget not enforced")
	}
	q.mu.Lock()
	_, created := q.mailboxes["e"]
	q.mu.Unlock()
	if created {
		t.Fatal("rejected request created a mailbox")
	}
	close(backend.release)
	for _, ch := range append(holds, queued...) {
		checkRuntimeReply(t, ch, "ok", true)
	}
	recovered, err := q.Submit(context.Background(), req("e", "recovered"), Admission{}, runtimeMailboxBytes)
	if err != nil {
		t.Fatal(err)
	}
	checkRuntimeReply(t, recovered, "ok", true)
}
