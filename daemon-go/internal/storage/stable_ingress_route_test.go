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
	manager.attachments[task] = a
	execute := func(_ context.Context, gotTask, gotRuntime string, _ runtimeipc.ForwardedRequest) json.RawMessage {
		if gotTask != task || gotRuntime != "10000000-0000-4000-8000-000000000003" {
			t.Fatal("wrong ingress owner")
		}
		return json.RawMessage(`{"outcome":"completed","result":null}`)
	}
	route := manager.IngressRoute(controller, execute)
	request := runtimeipc.ForwardedRequest{Session: ref}
	gotTask, gotRef, run, release := route(request)
	if gotTask != task || gotRef != ref || run == nil || release == nil {
		t.Fatal("matching attachment was not routed")
	}
	_ = run(context.Background(), request)
	release()
	request.Session.Generation++
	if _, _, run, _ := route(request); run != nil {
		t.Fatal("wrong generation routed")
	}
	request.Session = ref
	if _, _, run, _ := manager.IngressRoute(other, execute)(request); run != nil {
		t.Fatal("foreign controller routed")
	}
	a.attachment.stopped = true
	if _, _, run, _ := route(request); run != nil {
		t.Fatal("stopped attachment routed")
	}
	a.attachment.stopped = false
	delete(manager.attachments, task)
	if _, _, run, _ := route(request); run != nil {
		t.Fatal("detached attachment routed")
	}
}
