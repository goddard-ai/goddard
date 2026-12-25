package storage

import (
	"context"
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestIngressRouteRequiresCurrentControllerAndGeneration(t *testing.T) {
	controller := &runtimeipc.SharedController{}
	other := &runtimeipc.SharedController{}
	manager := NewStableRuntimeManager(nil, nil)
	const task = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	ref := runtimeipc.SessionRef{SessionID: runtime, Generation: 1}
	a := &ManagedStableAttachment{manager: manager, taskID: task, owner: controller, ingressRuntime: "10000000-0000-4000-8000-000000000003", attachment: &StableAttachment{row: StableLink{SessionID: task, RuntimeSessionID: runtime, Generation: 1, Status: "live"}}}
	a.ingress = &stableIngressWorker{cancel: func() {}, session: ref}
	manager.attachments[task] = a
	manager.indexIngressLocked(a)
	execute := func(_ context.Context, gotTask, gotRuntime string, _ runtimeipc.ForwardedRequest) json.RawMessage {
		if gotTask != task || gotRuntime != "10000000-0000-4000-8000-000000000003" {
			t.Fatal("wrong ingress owner")
		}
		return json.RawMessage(`{"outcome":"completed","result":null}`)
	}
	route := manager.IngressRoute(controller, execute)
	request := runtimeipc.ForwardedRequest{Session: ref}
	gotTask, gotRef, run, release := route(context.Background(), request, false)
	if gotTask != task || gotRef != ref || run == nil || release == nil {
		t.Fatal("matching attachment was not routed")
	}
	_ = run(context.Background(), request)
	release()
	life, stop := context.WithCancel(context.Background())
	a.ingress.life = life
	stop()
	if _, _, run, _ := route(context.Background(), request, true); run != nil {
		t.Fatal("retired ingress worker was routed for receipt replay")
	}
	a.ingress.life = nil
	certified := manager.certifiedIngressRoute(controller, execute)
	for _, tc := range []struct {
		enabled        bool
		class, subject string
		want           bool
	}{
		{false, "cli", `{"type":"agentReadSession"}`, false},
		{true, "cli", `{"type":"agentReadSession"}`, true},
		{true, "mcp", `{"type":"agentReadSession"}`, false},
		{true, "cli", `{"type":"agentScratch"}`, false},
		{true, "cli", `{"type":`, false},
	} {
		a.ingress.certifyRead = tc.enabled
		r := request
		r.Class = tc.class
		r.Subject = json.RawMessage(tc.subject)
		_, _, run, release, got := certified(context.Background(), r, false)
		if run == nil || release == nil || got != tc.want {
			t.Fatalf("certification %q %q = %v", tc.class, tc.subject, got)
		}
		release()
	}
	turn := "10000000-0000-4000-8000-000000000007"
	a.resourceOwner = struct{}{}
	a.attachment.gate.active = turn
	acquire := request
	acquire.Subject = json.RawMessage(`{"type":"agentResources","operation":{"action":"acquire"}}`)
	if _, _, run, _ := route(context.Background(), acquire, false); run != nil {
		t.Fatal("resource acquisition routed before turn observation")
	}
	if _, _, run, release := route(context.Background(), acquire, true); run == nil || release == nil {
		t.Fatal("receipt replay waited for resource turn observation")
	} else {
		release()
	}
	if _, _, run, release := route(context.Background(), request, false); run == nil || release == nil {
		t.Fatal("unrelated ingress waited for resource turn observation")
	} else {
		release()
	}
	a.resourceObservedTurn = turn
	if _, _, run, release := route(context.Background(), acquire, false); run == nil || release == nil {
		t.Fatal("unusable resource owner did not report a failure")
	} else {
		outcome := run(context.Background(), acquire)
		release()
		if string(outcome) != `{"detail":"resource preflight requires reconciliation","outcome":"failed"}` {
			t.Fatalf("unexpected preflight failure: %s", outcome)
		}
	}
	a.attachment.gate.active = ""
	a.resourceOwner = nil
	// A busy attachment must not block a service page or let an ambiguous
	// duplicate session route to the other task.
	a.mu.Lock()
	if _, _, run, _ := route(context.Background(), request, false); run != nil {
		a.mu.Unlock()
		t.Fatal("busy attachment was routed")
	}
	a.mu.Unlock()
	otherTask := "10000000-0000-4000-8000-000000000004"
	otherRef := runtimeipc.SessionRef{SessionID: "10000000-0000-4000-8000-000000000005", Generation: 1}
	busy := &ManagedStableAttachment{manager: manager, taskID: otherTask, owner: controller, ingressRuntime: "10000000-0000-4000-8000-000000000006", attachment: &StableAttachment{row: StableLink{SessionID: otherTask, RuntimeSessionID: otherRef.SessionID, Generation: 1, Status: "live"}}, ingress: &stableIngressWorker{cancel: func() {}, session: otherRef}}
	manager.attachments[otherTask] = busy
	manager.indexIngressLocked(busy)
	busy.mu.Lock()
	if _, _, run, release := route(context.Background(), request, false); run == nil || release == nil {
		busy.mu.Unlock()
		t.Fatal("unrelated busy attachment blocked ingress")
	} else {
		release()
	}
	busy.mu.Unlock()
	manager.unindexIngressLocked(busy)
	busy.ingress.session = ref
	busy.attachment.row.RuntimeSessionID = ref.SessionID
	manager.indexIngressLocked(busy)
	busy.mu.Lock()
	if _, _, run, _ := route(context.Background(), request, false); run != nil {
		busy.mu.Unlock()
		t.Fatal("ambiguous busy attachment was routed")
	}
	busy.mu.Unlock()
	manager.unindexIngressLocked(busy)
	delete(manager.attachments, otherTask)
	request.Session.Generation++
	if _, _, run, _ := route(context.Background(), request, false); run != nil {
		t.Fatal("wrong generation routed")
	}
	request.Session = ref
	if _, _, run, _ := manager.IngressRoute(other, execute)(context.Background(), request, false); run != nil {
		t.Fatal("foreign controller routed")
	}
	a.attachment.stopped = true
	if _, _, run, _ := route(context.Background(), request, false); run != nil {
		t.Fatal("stopped attachment routed")
	}
	a.attachment.stopped = false
	delete(manager.attachments, task)
	if _, _, run, _ := route(context.Background(), request, false); run != nil {
		t.Fatal("detached attachment routed")
	}
}
