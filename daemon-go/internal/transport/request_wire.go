package transport

import (
	"bytes"
	"encoding/json"
	"errors"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

// DecodeRequestEnvelope validates the request envelope and normalizes UUIDs.
// Command variant and field validation is deliberately delegated to the backend;
// decoding this envelope alone does not authorize executing the command.
func DecodeRequestEnvelope(data []byte) (Request, error) {
	if len(data) > MaxWireMessageBytes || !utf8.Valid(data) || !wirejson.ValidSurrogates(data) {
		return Request{}, errors.New("invalid request message")
	}
	fields, err := objectFields(data, map[string]bool{"type": true, "requestId": true, "sessionId": true, "runtimeId": true, "command": true})
	if err != nil {
		return Request{}, err
	}
	kind, err := stringField(fields, "type")
	if err != nil || kind != "request" {
		return Request{}, errors.New("message is not a request")
	}
	requestID, err := uuidField(fields, "requestId")
	if err != nil {
		return Request{}, err
	}
	sessionID, err := uuidField(fields, "sessionId")
	if err != nil {
		return Request{}, err
	}
	runtimeID, err := uuidField(fields, "runtimeId")
	if err != nil {
		return Request{}, err
	}
	command, ok := fields["command"]
	if !ok {
		return Request{}, errors.New("missing command")
	}
	commandFields, err := objectFields(command, map[string]bool{"type": true})
	if err != nil {
		return Request{}, err
	}
	if _, err = stringField(commandFields, "type"); err != nil {
		return Request{}, err
	}
	return Request{RequestID: requestID, SessionID: sessionID, RuntimeID: runtimeID, Command: append(json.RawMessage(nil), command...)}, nil
}

// RecoverRequestID extracts the correlation ID from a malformed message so a
// caller can receive a decode error. As with serde_json::Value, duplicate keys
// use the final value; nil IDs are fire-and-forget and have no reply.
func RecoverRequestID(data []byte) (string, bool) {
	if len(data) > MaxWireMessageBytes || !utf8.Valid(data) || !wirejson.ValidSurrogates(data) {
		return "", false
	}
	var value map[string]json.RawMessage
	if json.Unmarshal(data, &value) != nil || value == nil {
		return "", false
	}
	raw, ok := value["requestId"]
	if !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return "", false
	}
	id, err := uuidField(value, "requestId")
	if err != nil || id == nilRequestID {
		return "", false
	}
	return id, true
}
