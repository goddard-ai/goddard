package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type stablePrompter interface {
	SubmitPromptAndEnqueue(context.Context, storage.SubmittedPrompt, storage.StableSubmission, string, json.RawMessage, uint64, uint64, func(), func(func()) error) (runtimeipc.CommandReceipt, error)
}
type parsedStablePrompt struct {
	prompt        storage.SubmittedPrompt
	input, mode   string
	configuration json.RawMessage
}

func parseStablePrompt(raw json.RawMessage, kind string, newID func() (string, error)) (parsedStablePrompt, error) {
	var out parsedStablePrompt
	names := []string{"type", "prompt", "turnId", "messageId", "hidden", "attachments"}
	if kind == "prompt" {
		names = append(names, "runtimeMode")
	} else {
		names = append(names, "configuration", "presentation")
	}
	fields, err := exactObject(raw, names...)
	if err != nil {
		return out, err
	}
	if value := bytes.TrimSpace(fields["prompt"]); len(value) == 0 || bytes.Equal(value, []byte("null")) || json.Unmarshal(value, &out.input) != nil {
		return out, errors.New("invalid prompt")
	}
	for name, dest := range map[string]*string{"turnId": &out.prompt.TurnID, "messageId": &out.prompt.MessageID} {
		raw := bytes.TrimSpace(fields[name])
		if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
			*dest, err = newID()
		} else {
			err = json.Unmarshal(raw, dest)
		}
		if err != nil {
			return out, err
		}
		*dest, err = wireuuid.Normalize(*dest)
		if err != nil {
			return out, err
		}
	}
	if raw, ok := fields["hidden"]; ok && (bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &out.prompt.Hidden) != nil) {
		return out, errors.New("invalid prompt visibility")
	}
	if raw, ok := fields["attachments"]; ok {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &out.prompt.Attachments) != nil {
			return out, errors.New("invalid prompt attachments")
		}
	}
	out.prompt.Message = out.input
	if kind == "prompt" {
		if raw := bytes.TrimSpace(fields["runtimeMode"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
			if json.Unmarshal(raw, &out.mode) != nil || !validRuntimeMode(out.mode) {
				return out, errors.New("invalid runtime permission mode")
			}
			if out.mode == "plan" {
				out.mode = "ask"
			}
		}
		return out, nil
	}
	raw = bytes.TrimSpace(fields["configuration"])
	if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
		return out, errors.New("prompt configuration is required")
	}
	out.configuration = append(json.RawMessage(nil), raw...)
	if raw = bytes.TrimSpace(fields["presentation"]); len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
		return out, nil
	}
	presentation, err := exactObject(raw, "content", "displayContent", "atoms", "fromDurableQueue")
	if err != nil {
		return out, err
	}
	value := &storage.PromptPresentation{}
	var content *string
	for name, dest := range map[string]**string{"content": &content, "displayContent": &value.DisplayContent} {
		raw := bytes.TrimSpace(presentation[name])
		if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
			continue
		}
		var s string
		if json.Unmarshal(raw, &s) != nil {
			return out, errors.New("invalid prompt presentation")
		}
		*dest = &s
	}
	if raw, ok := presentation["atoms"]; ok {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &value.Atoms) != nil {
			return out, errors.New("invalid prompt atoms")
		}
	}
	if raw, ok := presentation["fromDurableQueue"]; ok {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &value.FromDurableQueue) != nil {
			return out, errors.New("invalid prompt queue flag")
		}
	}
	if !out.prompt.Hidden {
		out.prompt.Presentation = value
		if content != nil {
			out.prompt.Message = *content
		}
	}
	return out, nil
}
func validRuntimeMode(mode string) bool {
	return mode == "ask" || mode == "autoAcceptEdits" || mode == "auto" || mode == "fullAccess" || mode == "plan"
}

func (b *StableRuntimeBackend) handlePrompt(ctx context.Context, task, runtime string, route *stableStopRoute, request transport.Request, kind string) (json.RawMessage, error) {
	owner, ok := route.owner.(stablePrompter)
	if !ok {
		return nil, errors.New("stable prompt delivery is unavailable")
	}
	newID := b.NewID
	if newID == nil {
		newID = runtimeUUID
	}
	parsed, err := parseStablePrompt(request.Command, kind, newID)
	if err != nil {
		return nil, err
	}
	delivery := storage.StableSubmission{MessageID: parsed.prompt.MessageID, ProductTurnID: parsed.prompt.TurnID, Input: parsed.input}
	for _, dest := range []*string{&delivery.DeliveryID, &delivery.RuntimeTurnID, &delivery.PermitCommandID, &delivery.SubmitCommandID} {
		*dest, err = newID()
		if err != nil {
			return nil, err
		}
	}
	var gate func(func()) error
	if cancellation := transport.CancellationFromContext(ctx); cancellation != nil {
		if err = cancellation.BindRuntime(runtime, func() {}); err != nil {
			return nil, err
		}
		gate = func(enqueue func()) error { return cancellation.Deliver(func() error { enqueue(); return nil }) }
	}
	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	payload, err := json.Marshal(map[string]any{"message": parsed.prompt.Message, "turnId": parsed.prompt.TurnID, "messageId": parsed.prompt.MessageID, "sentByTask": nil, "hidden": parsed.prompt.Hidden, "reportTrigger": nil, "referenceContext": nil})
	if err != nil {
		return nil, err
	}
	notified := false
	receipt, submitErr := owner.SubmitPromptAndEnqueue(ctx, parsed.prompt, delivery, parsed.mode, parsed.configuration, now, now*1000, func() {
		notified = true
		b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "promptSubmitted", Payload: payload}, true)
	}, gate)
	if !notified {
		if submitErr == nil {
			return nil, errors.New("prompt was not recorded")
		}
		return nil, submitErr
	}
	if errors.Is(submitErr, transport.ErrRuntimeStopped) {
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if submitErr != nil {
		body, _ := json.Marshal("runtime prompt outcome is uncertain: " + submitErr.Error())
		b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "error", Payload: body}, true)
	} else {
		var result struct {
			State  string `json:"state"`
			Detail string `json:"detail"`
		}
		if json.Unmarshal(receipt.Disposition, &result) == nil && (result.State == "rejected" || result.State == "uncertain") {
			body, _ := json.Marshal("runtime prompt " + result.State + ": " + result.Detail)
			b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "error", Payload: body}, true)
		}
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
