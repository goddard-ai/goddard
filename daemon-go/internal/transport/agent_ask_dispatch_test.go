package transport

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"sync/atomic"
	"testing"
)

type heldAgentAskBackend struct {
	started chan struct{}
	release chan struct{}
	calls   atomic.Int32
}

func TestCompletedAgentAskCacheEvictsOldest(t *testing.T) {
	d := &Dispatcher{Cache: &ResponseCache{}}
	req := Request{SessionID: "task", RuntimeID: "runtime", Command: json.RawMessage(`{"type":"agentAsk"}`)}
	admission := Admission{AgentTask: "agent"}
	for i := 0; i <= maxCachedResponses; i++ {
		req.RequestID = fmt.Sprint(i)
		pending, leader, cached, err := d.beginAgentAskDispatch(req, admission)
		if err != nil || !leader || cached != nil {
			t.Fatalf("begin %d: leader=%v cached=%s err=%v", i, leader, cached, err)
		}
		d.finishAgentAskDispatch(req.RequestID, pending, DispatchResult{Respond: true, Outcome: json.RawMessage(`{"status":"ok"}`)}, nil)
	}
	if d.agentAskCompletionOrder.Len() != maxCachedResponses {
		t.Fatalf("retained %d responses", d.agentAskCompletionOrder.Len())
	}
	req.RequestID = "0"
	pending, leader, _, err := d.beginAgentAskDispatch(req, admission)
	if err != nil || !leader {
		t.Fatalf("oldest was not evicted: leader=%v err=%v", leader, err)
	}
	d.finishAgentAskDispatch(req.RequestID, pending, DispatchResult{}, errors.New("not completed"))
	req.RequestID = fmt.Sprint(maxCachedResponses)
	_, leader, cached, err := d.beginAgentAskDispatch(req, admission)
	if err != nil || leader || string(cached) != `{"status":"ok"}` {
		t.Fatalf("newest not retained: leader=%v cached=%s err=%v", leader, cached, err)
	}
}

func (b *heldAgentAskBackend) Handle(context.Context, Request, string) (json.RawMessage, error) {
	if b.calls.Add(1) == 1 {
		close(b.started)
	}
	<-b.release
	return json.RawMessage(`{"status":"ok","payload":{"type":"agentAskResult","outcome":{"type":"dismissed"}}}`), nil
}

func TestConcurrentAgentAskRetriesShareResult(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &heldAgentAskBackend{started: make(chan struct{}), release: make(chan struct{})}
	d := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	req := Request{RequestID: "ask", SessionID: "task", RuntimeID: "runtime", Command: json.RawMessage(`{"type":"agentAsk","questions":[]}`)}
	admission := Admission{AgentTask: "agent"}
	type response struct {
		result DispatchResult
		err    error
	}
	first := make(chan response, 1)
	go func() {
		result, err := d.Dispatch(context.Background(), req, admission)
		first <- response{result, err}
	}()
	<-backend.started

	// A cancelled retry must not cancel the original question.
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, err := d.Dispatch(ctx, req, admission); !errors.Is(err, context.Canceled) {
		t.Fatalf("cancelled retry: %v", err)
	}
	if _, err := d.Dispatch(context.Background(), req, Admission{AgentTask: "other"}); err == nil {
		t.Fatal("different agent joined a pending question")
	}
	changed := req
	changed.Command = json.RawMessage(`{"type":"agentAsk","questions":[1]}`)
	if _, err := d.Dispatch(context.Background(), changed, admission); err == nil {
		t.Fatal("different question reused a pending request ID")
	}
	second := make(chan response, 1)
	go func() {
		result, err := d.Dispatch(context.Background(), req, admission)
		second <- response{result, err}
	}()
	close(backend.release)
	a, b := <-first, <-second
	if a.err != nil || b.err != nil || !a.result.Executed || b.result.Executed || string(a.result.Outcome) != string(b.result.Outcome) || backend.calls.Load() != 1 {
		t.Fatalf("responses: first=%+v second=%+v calls=%d", a, b, backend.calls.Load())
	}
	if _, ok := d.Cache.Lookup(req.RequestID); ok {
		t.Fatal("agent answer entered the shared response cache")
	}
	if _, err := d.Dispatch(context.Background(), req, Admission{AgentTask: "other"}); err == nil {
		t.Fatal("different agent received a completed answer")
	}
	if _, err := d.Dispatch(context.Background(), changed, admission); err == nil {
		t.Fatal("different question reused a completed request ID")
	}
	if err := d.Cache.Store(req.RequestID, json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`)); err != nil {
		t.Fatal(err)
	}
	retry, err := d.Dispatch(context.Background(), req, admission)
	if err != nil || retry.Executed || string(retry.Outcome) != string(a.result.Outcome) || backend.calls.Load() != 1 {
		t.Fatalf("completed retry: %+v %v", retry, err)
	}
}
