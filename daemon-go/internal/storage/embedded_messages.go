package storage

import (
	"bytes"
	"encoding/json"
	"errors"
)

// decodeEmbeddedMessage handles legacy detail blobs. Unlike malformed
// optional columns in the messages table, malformed embedded fields make
// serde reject the entire session detail.
func decodeEmbeddedMessage(raw []byte) (map[string]any, bool) {
	fields, err := strictFields(raw, "id", "turn_id", "role", "content", "notice", "display_content", "atoms", "attachments", "sent_by_task", "hidden", "report_trigger", "reference_context", "created_at", "streaming")
	if err != nil {
		return nil, false
	}
	message, ok := decodeObject(filteredJSON(fields), fieldSpec{"id", "id", false}, fieldSpec{"turn_id", "id", true}, fieldSpec{"role", "string", false}, fieldSpec{"content", "string", false}, fieldSpec{"display_content", "string", true}, fieldSpec{"sent_by_task", "id", true}, fieldSpec{"hidden", "bool", true}, fieldSpec{"created_at", "uint", false}, fieldSpec{"streaming", "bool", false})
	if !ok || !oneOf(message["role"].(string), "user", "assistant", "system") {
		return nil, false
	}
	if _, exists := message["turn_id"]; !exists {
		message["turn_id"] = nil
	}
	if value, exists := fields["hidden"]; exists && bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
		return nil, false
	}
	if hidden, exists := message["hidden"]; exists && !hidden.(bool) {
		delete(message, "hidden")
	}
	for _, key := range []string{"attachments", "atoms"} {
		raw, exists := fields[key]
		if !exists {
			continue
		}
		decoder := decodeAttachment
		if key == "atoms" {
			decoder = decodeAtom
		}
		items, ok := decodeArray(string(raw), decoder)
		if !ok {
			return nil, false
		}
		if len(items) > 0 {
			message[key] = items
		}
	}
	for _, key := range []string{"notice", "report_trigger", "reference_context"} {
		raw, exists := fields[key]
		if !exists || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			continue
		}
		var value map[string]any
		var ok bool
		switch key {
		case "notice":
			value, ok = decodeNotice(raw)
		case "report_trigger":
			value, ok = decodeReportTrigger(raw)
		case "reference_context":
			value, ok = decodeReferenceContext(raw)
		}
		if !ok {
			return nil, false
		}
		message[key] = value
	}
	return message, true
}

func normalizeEmbeddedMessages(detail map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	result := make(map[string]json.RawMessage, len(detail))
	for key, value := range detail {
		result[key] = value
	}
	if raw, exists := detail["messages"]; exists {
		messages, ok := decodeArray(string(raw), decodeEmbeddedMessage)
		if !ok {
			return nil, errors.New("invalid embedded messages")
		}
		result["messages"], _ = json.Marshal(messages)
	} else {
		result["messages"] = json.RawMessage("[]")
	}
	return result, nil
}
