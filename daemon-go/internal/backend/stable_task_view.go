package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const nilTask = "00000000-0000-0000-0000-000000000000"

type stableTaskViewer interface {
	TaskViewSnapshot(context.Context, bool, bool) (map[string]json.RawMessage, bool, error)
}

func parseTaskView(raw json.RawMessage) (transport.TaskViewInterest, error) {
	var result transport.TaskViewInterest
	fields, err := exactObject(raw, "type", "detail", "generation", "payloads")
	if err != nil {
		return result, err
	}
	var detail *bool
	var generation *uint64
	if json.Unmarshal(fields["detail"], &detail) != nil || detail == nil || json.Unmarshal(fields["generation"], &generation) != nil || generation == nil {
		return result, errors.New("invalid task view interest")
	}
	result.Detail, result.Generation = *detail, *generation
	if raw, ok := fields["payloads"]; ok {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			return result, errors.New("invalid task view payload interest")
		}
		payload, err := exactObject(raw, "kind")
		if err != nil {
			return result, err
		}
		var kind string
		if json.Unmarshal(payload["kind"], &kind) != nil || (kind != "all" && kind != "compact") {
			return result, errors.New("invalid task view payload interest")
		}
		result.Compact = kind == "compact"
	}
	return result, nil
}

func (b *StableRuntimeBackend) handleTaskView(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if b.Hub == nil {
		return nil, errors.New("task view backend is unavailable")
	}
	interest, err := parseTaskView(request.Command)
	if err != nil {
		return nil, err
	}
	task, err := wireuuid.Normalize(request.SessionID)
	if err != nil {
		return nil, err
	}
	runtime, err := wireuuid.Normalize(request.RuntimeID)
	if err != nil {
		return nil, err
	}
	target := transport.SubscriptionFromContext(ctx)
	ack := json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`)
	if task == nilTask {
		interest.Detail = false
		b.Hub.SetTaskView(target, task, interest)
		return ack, nil
	}
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route != nil {
		route.mu.Lock()
		defer route.mu.Unlock()
		b.mu.Lock()
		current := b.routes[task] == route && route.runtime == runtime
		b.mu.Unlock()
		if current {
			viewer, ok := route.owner.(stableTaskViewer)
			if !ok {
				return nil, errors.New("stable runtime cannot provide task views")
			}
			session, settle, err := viewer.TaskViewSnapshot(ctx, interest.Detail, interest.Compact)
			if err != nil {
				return nil, err
			}
			payload, err := json.Marshal(map[string]any{"session": session, "detail": interest.Detail, "settle": settle})
			if err != nil {
				return nil, err
			}
			if b.Hub.SetTaskViewAndSend(target, task, runtime, interest, transport.DriverEvent{Kind: "taskViewSnapshot", Payload: payload}) {
				b.Hub.RestoreAttention(task, runtime, target)
				if interest.Detail {
					b.Hub.RestoreTaskOutput(task, runtime, target)
				}
			}
			return ack, nil
		}
	}
	// A late release still fences stale generations after runtime teardown.
	if !interest.Detail && b.Sessions != nil {
		session, err := b.Sessions.Get(task)
		if err != nil {
			return nil, err
		}
		if session != nil {
			b.Hub.SetTaskView(target, task, interest)
		}
	}
	return ack, nil
}
