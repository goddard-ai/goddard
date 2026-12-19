package storage

import (
	"bytes"
	"encoding/json"
	"errors"
)

func decodePromptConfiguration(raw []byte) (map[string]any, bool) {
	fields, err := strictFields(raw, "provider", "options")
	if err != nil {
		return nil, false
	}
	var provider string
	if json.Unmarshal(fields["provider"], &provider) != nil {
		return nil, false
	}
	provider, ok := canonicalProvider(provider)
	if !ok {
		return nil, false
	}
	options, ok := decodeObject(fields["options"], fieldSpec{"mode", "string", false}, fieldSpec{"model", "string", true}, fieldSpec{"reasoningEffort", "string", true}, fieldSpec{"serviceTier", "string", true}, fieldSpec{"contextWindow", "string", true})
	if !ok {
		return nil, false
	}
	mode := options["mode"].(string)
	if mode == "plan" {
		mode = "ask"
	}
	if !oneOf(mode, "ask", "autoAcceptEdits", "auto", "fullAccess") {
		return nil, false
	}
	options["mode"] = mode
	for _, key := range []string{"model", "reasoningEffort", "serviceTier", "contextWindow"} {
		if _, exists := options[key]; !exists {
			options[key] = nil
		}
	}
	return map[string]any{"provider": provider, "options": options}, true
}

func decodeQueuedSource(raw []byte) (any, bool) {
	var name string
	if json.Unmarshal(raw, &name) == nil {
		if name == "user" {
			return nil, true
		}
		return nil, false
	}
	fields, err := strictFields(raw, "agent")
	if err != nil {
		return nil, false
	}
	var all map[string]json.RawMessage
	if json.Unmarshal(raw, &all) != nil || len(all) != 1 {
		return nil, false
	}
	agent, ok := decodeObject(fields["agent"], fieldSpec{"sentBy", "id", true})
	if !ok {
		return nil, false
	}
	if _, exists := agent["sentBy"]; !exists {
		agent["sentBy"] = nil
	}
	return map[string]any{"agent": agent}, true
}

// ValidQueuedMessage reports whether a queued message can be decoded by the fixture.
func ValidQueuedMessage(raw []byte) bool {
	_, ok := decodeQueuedMessage(raw)
	return ok
}

func decodeQueuedMessage(raw []byte) (map[string]any, bool) {
	fields, err := strictFields(raw, "id", "content", "configuration", "display_content", "attachments", "atoms", "hidden", "report_trigger", "outcome_reminder", "source", "durable", "created_at")
	if err != nil {
		return nil, false
	}
	result, ok := decodeObject(filteredJSON(fields), fieldSpec{"id", "id", false}, fieldSpec{"content", "string", false}, fieldSpec{"display_content", "string", true}, fieldSpec{"hidden", "bool", true}, fieldSpec{"durable", "bool", true}, fieldSpec{"created_at", "uint", false})
	if !ok {
		return nil, false
	}
	for _, key := range []string{"hidden", "durable"} {
		if raw, exists := fields[key]; exists && bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			return nil, false
		}
		if value, exists := result[key]; exists && !value.(bool) {
			delete(result, key)
		}
	}
	for _, key := range []string{"attachments", "atoms", "outcome_reminder"} {
		raw, exists := fields[key]
		if !exists {
			continue
		}
		var decoder func([]byte) (map[string]any, bool)
		switch key {
		case "attachments":
			decoder = decodeAttachment
		case "atoms":
			decoder = decodeAtom
		case "outcome_reminder":
			decoder = func(raw []byte) (map[string]any, bool) {
				return decodeObject(raw, fieldSpec{"task_id", "id", false}, fieldSpec{"unattended_since", "uint", false}, fieldSpec{"last_activity_at", "uint", false})
			}
		}
		value, ok := decodeArray(string(raw), decoder)
		if !ok {
			return nil, false
		}
		if len(value) > 0 {
			result[key] = value
		}
	}
	for _, key := range []string{"configuration", "report_trigger"} {
		raw, exists := fields[key]
		if !exists || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			continue
		}
		var value map[string]any
		var ok bool
		if key == "configuration" {
			value, ok = decodePromptConfiguration(raw)
		} else {
			value, ok = decodeReportTrigger(raw)
		}
		if !ok {
			return nil, false
		}
		result[key] = value
	}
	if raw, exists := fields["source"]; exists {
		source, ok := decodeQueuedSource(raw)
		if !ok {
			return nil, false
		}
		if source != nil {
			result["source"] = source
		}
	}
	return result, true
}

func normalizeQueuedMessages(detail map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	result := make(map[string]json.RawMessage, len(detail))
	for key, value := range detail {
		result[key] = value
	}
	if raw, exists := detail["queued_messages"]; exists {
		messages, ok := decodeArray(string(raw), decodeQueuedMessage)
		if !ok {
			return nil, errors.New("invalid queued messages")
		}
		if len(messages) == 0 {
			delete(result, "queued_messages")
		} else {
			result["queued_messages"], _ = json.Marshal(messages)
		}
	}
	return result, nil
}
