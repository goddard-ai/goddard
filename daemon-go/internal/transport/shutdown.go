package transport

import (
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

type shutdownAck struct {
	Type string `json:"type"`
}

// A service-managed daemon always refuses replacement. Never grant a lease
// without a complete inventory of live work and an admission fence.
func (c *ExperimentalConnection) shutdownControl(payload []byte, admission Admission) (any, bool) {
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
		return shutdownAck{Type: "shuttingDown"}, true
	case "prepareIdleShutdown", "commitIdleShutdown", "releaseIdleShutdown":
		var fence *string
		if kind != "prepareIdleShutdown" {
			token, err := uuidField(fields, "fence")
			if err != nil {
				return nil, false
			}
			fence = &token
		}
		if kind == "releaseIdleShutdown" {
			return nil, true
		}
		id, err := uuidField(fields, "requestId")
		if err != nil {
			return nil, false
		}
		return map[string]any{"type": "idleShutdown", "requestId": id, "fence": fence, "committed": false}, true
	}
	return nil, false
}
