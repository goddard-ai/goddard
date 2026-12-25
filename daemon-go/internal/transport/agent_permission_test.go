package transport

import (
	"encoding/json"
	"testing"
)

func TestDurableAgentPermissionClaimsOneAnswer(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("task", "runtime")
	const id = "agent-rename-1"
	result, err := hub.ParkDurableAgentPermission("task", "runtime", id, json.RawMessage(`{"requestId":"agent-rename-1"}`))
	if err != nil {
		t.Fatal(err)
	}
	if hub.ResolveAgentPermission("task", "runtime", id, "once") {
		t.Fatal("durable card bypassed intent")
	}
	claim, durable, found := hub.ClaimAgentPermissionReply("task", "runtime", id)
	if !found || !durable || claim == nil {
		t.Fatal("durable card was not claimed")
	}
	if _, _, found := hub.ClaimAgentPermissionReply("task", "runtime", id); found {
		t.Fatal("concurrent answer was accepted")
	}
	select {
	case <-result:
		t.Fatal("claimed answer was delivered before persistence")
	default:
	}
	if !hub.CompleteAgentPermissionReply(claim, "once") || hub.CompleteAgentPermissionReply(claim, "deny") {
		t.Fatal("answer was not consumed exactly once")
	}
	if choice := <-result; choice == nil || *choice != "once" {
		t.Fatalf("choice: %v", choice)
	}

	result, err = hub.ParkDurableAgentPermission("task", "runtime", id, json.RawMessage(`{"requestId":"agent-rename-1"}`))
	if err != nil {
		t.Fatal(err)
	}
	claim, _, _ = hub.ClaimAgentPermissionReply("task", "runtime", id)
	hub.CancelAgentPermission("task", "runtime", id)
	if hub.CompleteAgentPermissionReply(claim, "once") || <-result != nil {
		t.Fatal("cancelled card accepted an answer")
	}
}
