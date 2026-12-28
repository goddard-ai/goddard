package backend

import (
	"encoding/json"
	"errors"
)

// Rust StableLink inherits the Driver defaults for background work and
// computer tools. Their acknowledgement does not imply execution. In
// particular, cancelling computer use must never stop the provider turn.
func stableDriverControl(kind string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "controlId", "key", "request", "reason", "turns", "turnsToRemove")
	if err != nil {
		return nil, err
	}
	switch kind {
	case "refreshBackgroundWork", "cancelComputerUse":
	case "stopBackgroundWork":
		var key struct {
			Kind       string
			ProviderID *string `json:"providerId"`
		}
		var control *string
		if json.Unmarshal(fields["controlId"], &control) != nil || control == nil || json.Unmarshal(fields["key"], &key) != nil || key.ProviderID == nil || (key.Kind != "process" && key.Kind != "monitor" && key.Kind != "subagent") {
			return nil, errors.New("invalid background-work key")
		}
	case "runComputerTool", "rejectComputerTool":
		var request struct {
			CallID    *string `json:"callId"`
			Tool      *string
			Arguments json.RawMessage
		}
		if json.Unmarshal(fields["request"], &request) != nil || request.CallID == nil || request.Tool == nil || len(request.Arguments) == 0 {
			return nil, errors.New("invalid computer tool request")
		}
		var reason *string
		if kind == "rejectComputerTool" && (json.Unmarshal(fields["reason"], &reason) != nil || reason == nil) {
			return nil, errors.New("invalid computer tool rejection")
		}
	case "rollback", "fork":
		field := "turns"
		if kind == "fork" {
			field = "turnsToRemove"
		}
		var turns *uint64
		if json.Unmarshal(fields[field], &turns) != nil || turns == nil {
			return nil, errors.New("invalid turn count")
		}
		if kind == "fork" {
			return nil, errors.New("conversation forking is not supported by this provider transport")
		}
		return nil, errors.New("rollback is not supported by the stable provider runtime")
	default:
		return nil, errors.New("unknown stable driver control")
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
