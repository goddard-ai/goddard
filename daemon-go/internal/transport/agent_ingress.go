package transport

import (
	"context"
	"encoding/json"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ExecuteAgentIngress runs a single already-accepted ingress effect under its
// attached task's authority and returns the runtime ForwardedOutcome shape.
// The caller must verify the controller epoch and route ownership, and persist
// an acceptance receipt before calling. This deliberately bypasses the socket
// response cache: the runtime's durable receipt owns ingress deduplication.
func ExecuteAgentIngress(ctx context.Context, backend RequestBackend, taskID, runtimeID, requestID string, subject json.RawMessage) json.RawMessage {
	return executeAgentIngress(ctx, backend, taskID, runtimeID, requestID, subject, false)
}

// ExecuteDeferredAgentIngress is used only after a bounded service worker has
// durably reserved the forwarded effect outside the serial ingress gate.
func ExecuteDeferredAgentIngress(ctx context.Context, backend RequestBackend, taskID, runtimeID, requestID string, subject json.RawMessage) json.RawMessage {
	return executeAgentIngress(ctx, backend, taskID, runtimeID, requestID, subject, true)
}

func executeAgentIngress(ctx context.Context, backend RequestBackend, taskID, runtimeID, requestID string, subject json.RawMessage, deferred bool) json.RawMessage {
	outcome := func(kind string, value any) json.RawMessage {
		field := "detail"
		if kind == "completed" {
			field = "result"
		}
		raw, _ := json.Marshal(map[string]any{"outcome": kind, field: value})
		return raw
	}
	task, taskErr := wireuuid.Normalize(taskID)
	runtime, runtimeErr := wireuuid.Normalize(runtimeID)
	request, requestErr := wireuuid.Normalize(requestID)
	if backend == nil || taskErr != nil || runtimeErr != nil || requestErr != nil || task == nilRequestID || runtime == nilRequestID || request == nilRequestID {
		return outcome("failed", "invalid agent ingress owner")
	}
	if len(subject) > MaxWireMessageBytes || !utf8.Valid(subject) || !wirejson.ValidSurrogates(subject) {
		return outcome("failed", "invalid agent ingress command")
	}
	fields, err := objectFields(subject, map[string]bool{"type": true})
	if err != nil {
		return outcome("failed", "invalid agent ingress command")
	}
	kind, err := stringField(fields, "type")
	if err != nil {
		return outcome("failed", "invalid agent ingress command")
	}
	if !isAgentCommand(kind) {
		return outcome("failed", "an agent credential may only run agent commands")
	}
	if deferred && ctx.Err() != nil {
		return outcome("uncertain", "the agent command was interrupted before its outcome was confirmed")
	}
	raw, err := backend.Handle(ctx, Request{RequestID: request, SessionID: task, RuntimeID: runtime, Command: append(json.RawMessage(nil), subject...), StableIngress: true, DeferredIngress: deferred}, task)
	// A deferred question reports cancellation to its local waiter when its
	// attachment is retired. That is not evidence of a human dismissal: the
	// shared service may still be alive and able to persist this outcome.
	if deferred && ctx.Err() != nil {
		return outcome("uncertain", "the agent command was interrupted before its outcome was confirmed")
	}
	if err != nil {
		return outcome("failed", err.Error())
	}
	response, err := objectFields(raw, map[string]bool{"status": true, "payload": true, "error": true})
	if err != nil {
		return outcome("uncertain", "the agent command returned an invalid response")
	}
	status, err := stringField(response, "status")
	if err != nil {
		return outcome("uncertain", "the agent command returned an invalid response")
	}
	switch status {
	case "ok":
		if len(response["payload"]) == 0 {
			return outcome("uncertain", "the agent command returned an invalid response")
		}
		return outcome("completed", response["payload"])
	case "error":
		fields, err := objectFields(response["error"], map[string]bool{"message": true})
		if err == nil {
			if message, err := stringField(fields, "message"); err == nil {
				return outcome("failed", message)
			}
		}
	}
	return outcome("uncertain", "the agent command returned an invalid response")
}
