package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const nilTask = "00000000-0000-0000-0000-000000000000"

type stableTaskViewer interface {
	TaskViewSnapshot(context.Context, bool, bool) (map[string]json.RawMessage, bool, error)
}

func parseTaskView(raw json.RawMessage) (transport.TaskViewInterest, error) {
	var result transport.TaskViewInterest
	fields, err := exactObject(raw, "type", "detail", "generation", "payloads", "pendingAgentAsk", "pendingAgentRename")
	if err != nil {
		return result, err
	}
	var detail *bool
	var generation *uint64
	if json.Unmarshal(fields["detail"], &detail) != nil || detail == nil || json.Unmarshal(fields["generation"], &generation) != nil || generation == nil {
		return result, errors.New("invalid task view interest")
	}
	result.Detail, result.Generation = *detail, *generation
	if raw, ok := fields["pendingAgentAsk"]; ok {
		card, err := requiredString(raw)
		id, idErr := wireuuid.Normalize(strings.TrimPrefix(card, "agent-ask-"))
		if err != nil || idErr != nil || card != "agent-ask-"+id || id == nilTask {
			return result, errors.New("invalid pending agent question")
		}
		result.PendingAgentAsk = card
	}
	if raw, ok := fields["pendingAgentRename"]; ok {
		card, err := requiredString(raw)
		id, idErr := wireuuid.Normalize(strings.TrimPrefix(card, "agent-rename-"))
		if err != nil || idErr != nil || card != "agent-rename-"+id || id == nilTask {
			return result, errors.New("invalid pending agent rename")
		}
		result.PendingAgentRename = card
	}
	if raw, ok := fields["payloads"]; ok {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			return result, errors.New("invalid task view payload interest")
		}
		payload, err := exactObject(raw, "kind")
		if err != nil {
			return result, err
		}
		var kind string
		if json.Unmarshal(payload["kind"], &kind) != nil || (kind != "all" && kind != "compact" && kind != "recoveryWindow" && kind != "recoveryWindowWithProviderReset") {
			return result, errors.New("invalid task view payload interest")
		}
		result.Compact = kind != "all"
		result.ProviderReset = kind == "recoveryWindowWithProviderReset"
		result.Recovery = kind == "recoveryWindow" || result.ProviderReset
		if result.Recovery && !result.Detail {
			return result, errors.New("recovery requires task detail")
		}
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
	if interest.Recovery && !b.Hub.SupportsHistoricalRecovery(target) {
		return nil, errors.New("historical recovery was not negotiated")
	}
	ack := json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`)
	if task == nilTask {
		if interest.Recovery {
			return nil, errors.New("recovery requires an active task")
		}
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
			settled := false
			renameSettled := false
			if interest.PendingAgentAsk != "" {
				if owner, ok := route.owner.(interface {
					CompletedAgentAsk(context.Context, string) (bool, error)
				}); ok {
					settled, err = owner.CompletedAgentAsk(ctx, interest.PendingAgentAsk)
					if err != nil {
						return nil, err
					}
				}
			}
			if interest.PendingAgentRename != "" {
				if owner, ok := route.owner.(interface {
					CompletedAgentRename(context.Context, string) (bool, error)
				}); ok {
					renameSettled, err = owner.CompletedAgentRename(ctx, interest.PendingAgentRename)
					if err != nil {
						return nil, err
					}
				}
			}
			sendSettlement := func() bool {
				if settled {
					payload, _ := json.Marshal(map[string]string{"requestId": interest.PendingAgentAsk})
					if !b.Hub.EmitTaskViewControl(target, task, runtime, interest.Generation, transport.DriverEvent{Kind: "requestSettled", Payload: payload}) {
						return false
					}
				}
				if renameSettled {
					payload, _ := json.Marshal(map[string]string{"requestId": interest.PendingAgentRename})
					return b.Hub.EmitTaskViewControl(target, task, runtime, interest.Generation, transport.DriverEvent{Kind: "requestSettled", Payload: payload})
				}
				return true
			}
			if interest.Recovery {
				if !route.canRecover() {
					return nil, errors.New("runtime recovery replay is not ready")
				}
				providerOwner, ok := route.owner.(interface {
					RecoveryProviderRequests(context.Context) ([]storage.StableRequestEvent, error)
				})
				if !ok {
					return nil, errors.New("runtime provider request recovery is unavailable")
				}
				providerRequests, err := providerOwner.RecoveryProviderRequests(ctx)
				if err != nil {
					return nil, err
				}
				providerEvents := make([]transport.DriverEvent, 0, len(providerRequests))
				for _, event := range providerRequests {
					providerEvents = append(providerEvents, transport.DriverEvent{Kind: event.Kind, Payload: event.Payload})
				}
				if b.RecoveryWindow == nil {
					return nil, errors.New("ordered transcript recovery is unavailable")
				}
				const maxRecoveryPayload = 512 << 10
				entryBytes := uint32(128 << 10)
				entries := uint32(64)
				metadataBytes := uint64(maxRecoveryPayload)
				window, err := b.RecoveryWindow(ctx, storage.TranscriptWindowRequest{SessionID: task, Target: storage.TranscriptWindowTarget{Kind: "latest"}, MaxEntries: &entries, MaxBytes: &entryBytes, DeferNavigation: true, MetadataBudget: &metadataBytes})
				if err != nil {
					return nil, err
				}
				if window == nil || !window.Converted || window.SessionHeader == nil {
					return nil, errors.New("transcript recovery index is unavailable")
				}
				var snapshotTask string
				if json.Unmarshal(window.SessionHeader["id"], &snapshotTask) != nil || snapshotTask != task || window.SessionID != task {
					return nil, errors.New("transcript recovery belongs to another task")
				}
				// The event sequence, assigned under the hub lock, is the
				// barrier; the saved session cursor is not that watermark.
				window.EventCursor = nil
				delete(window.SessionHeader, "runtime_event_cursor")
				payload, err := json.Marshal(map[string]any{"window": window, "viewGeneration": interest.Generation})
				if err != nil {
					return nil, err
				}
				if len(payload) > maxRecoveryPayload {
					return nil, errors.New("transcript recovery metadata exceeds the byte budget")
				}
				if !route.canRecover() {
					return nil, errors.New("runtime recovery replay stopped")
				}
				if !b.Hub.SetTaskViewAndSend(target, task, runtime, interest, transport.DriverEvent{Kind: "taskViewWindow", Payload: payload}) {
					return nil, errors.New("recovery task view was superseded or disconnected")
				}
				if !b.Hub.RestoreRecoveryStateMatchingProviders(task, runtime, interest.Generation, target, providerEvents, interest.ProviderReset) {
					return nil, errors.New("recovery state could not be delivered")
				}
				if !sendSettlement() {
					return nil, errors.New("recovered agent question settlement could not be delivered")
				}
				complete, err := json.Marshal(map[string]any{"viewGeneration": interest.Generation})
				if err != nil {
					return nil, err
				}
				if !route.canRecover() {
					return nil, errors.New("runtime recovery replay stopped")
				}
				if !b.Hub.CompleteRecovery(task, runtime, interest.Generation, target, transport.DriverEvent{Kind: "taskViewRecoveryComplete", Payload: complete}) {
					return nil, errors.New("recovery completion could not be delivered")
				}
				return ack, nil
			}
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
				if !sendSettlement() {
					return nil, errors.New("agent question settlement could not be delivered")
				}
			}
			return ack, nil
		}
	}
	if interest.Recovery {
		return nil, errors.New("recovery runtime is no longer active")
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
