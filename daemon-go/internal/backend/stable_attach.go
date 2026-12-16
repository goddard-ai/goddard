package backend

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// handleAttachSession observes the current bound runtime. The supplied runtime
// ID does not constrain discovery; callers use it to find a replacement.
func (b *StableRuntimeBackend) handleAttachSession(request transport.Request, agent string) (json.RawMessage, error) {
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if b.Hub == nil {
		return nil, errors.New("stable runtime backend is unavailable")
	}
	task, err := wireuuid.Normalize(request.SessionID)
	if err != nil {
		return nil, err
	}
	for {
		b.mu.Lock()
		route := b.routes[task]
		b.mu.Unlock()
		if route == nil {
			return attachResult(nil), nil
		}
		route.mu.Lock()
		b.mu.Lock()
		current := b.routes[task] == route
		b.mu.Unlock()
		if !current {
			route.mu.Unlock()
			continue
		}
		runtime := route.runtime
		route.mu.Unlock()
		return attachResult(&runtime), nil
	}
}

func attachResult(runtime *string) json.RawMessage {
	// The qualified stable adapters do not support either capability.
	raw, _ := json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "sessionRuntime", "runtimeId": runtime, "supportsSteer": false, "supportsUserInputActions": false}})
	return raw
}
