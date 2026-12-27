package transport

import (
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

type shutdownAck struct {
	body      any
	committed bool
}

func (c *ExperimentalConnection) shutdownControl(payload []byte, admission Admission, owner *shutdownOwner) (any, bool) {
	if len(payload) > MaxWireMessageBytes || !utf8.Valid(payload) || !wirejson.ValidSurrogates(payload) {
		return nil, false
	}
	fields, err := objectFields(payload, map[string]bool{"type": true, "requestId": true, "fence": true})
	if err != nil {
		return nil, false
	}
	kind, err := stringField(fields, "type")
	if err != nil {
		return nil, false
	}
	switch kind {
	case "shutdown":
		if admission.AgentTask != "" || c.Shutdown == nil {
			return map[string]string{"type": "rejected", "message": "daemon shutdown is managed by its service owner"}, true
		}
		return shutdownAck{body: map[string]string{"type": "shuttingDown"}}, true
	case "prepareIdleShutdown", "commitIdleShutdown", "releaseIdleShutdown":
		enabled := admission.Primary && admission.AgentTask == "" && c.Shutdown != nil && c.IdleGate != nil
		var fence *string
		if kind != "prepareIdleShutdown" {
			token, err := uuidField(fields, "fence")
			if err != nil {
				return nil, false
			}
			fence = &token
		}
		if kind == "releaseIdleShutdown" {
			if enabled {
				c.IdleGate.release(owner, *fence)
			}
			return nil, true
		}
		id, err := uuidField(fields, "requestId")
		if err != nil {
			return nil, false
		}
		committed := false
		if enabled {
			if kind == "prepareIdleShutdown" {
				fence = c.IdleGate.prepare(owner, id)
			} else {
				committed = c.IdleGate.commit(owner, *fence)
			}
		}
		reply := map[string]any{"type": "idleShutdown", "requestId": id, "fence": fence, "committed": committed}
		if committed {
			return shutdownAck{body: reply, committed: true}, true
		}
		return reply, true
	}
	return nil, false
}
