package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"sort"
)

// StableRequestEvent is the client driver-event payload for a retained
// provider request. InputSchema is retained for constructing a Devin answer;
// it must not be substituted with the displayed questions.
type StableRequestEvent struct {
	Kind        string
	Payload     json.RawMessage
	InputSchema json.RawMessage
}

type stablePermissionOption struct {
	ID    string `json:"id"`
	Label string `json:"label"`
	Allow bool   `json:"allow"`
}
type stableInputOption struct {
	Label string `json:"label"`
}
type stableInputQuestion struct {
	ID          string              `json:"id"`
	Header      string              `json:"header"`
	Question    string              `json:"question"`
	Options     []stableInputOption `json:"options"`
	MultiSelect bool                `json:"multiSelect"`
}

// ProjectStableRestoredRequests translates reconciled, already-applied
// openings in their original sequence order. A failure returns no partial
// presentation; the caller must apply policy before publishing any events.
func ProjectStableRestoredRequests(provider string, pending StablePendingRequests) ([]StableRequestEvent, error) {
	events := make([]StableRequestEvent, 0, len(pending.Restore))
	for _, opening := range pending.Restore {
		event, err := ProjectStableRequest(provider, opening)
		if err != nil {
			return nil, err
		}
		events = append(events, event)
	}
	return events, nil
}

// ProjectStableRequest maps a validated host opening to the existing client
// event shape. It does not resolve approvals, send responses, or perform the
// daemon's read-only agent auto-approval policy; those remain caller duties.
// Codex-specific requests remain unsupported until their native copy and
// localization are ported.
func ProjectStableRequest(provider string, opening json.RawMessage) (StableRequestEvent, error) {
	var result StableRequestEvent
	envelope, err := strictFields(opening, "event")
	if err != nil {
		return result, err
	}
	event, err := strictFields(envelope["event"], "kind", "requestId", "class", "subject")
	if err != nil || jsonString(event["kind"]) != "requestOpened" {
		return result, errors.New("invalid runtime request opening")
	}
	var requestID *string
	if json.Unmarshal(event["requestId"], &requestID) != nil || requestID == nil {
		return result, errors.New("invalid runtime request identity")
	}
	class := jsonString(event["class"])
	if !oneOf(class, "approval", "input", "tool") || len(event["subject"]) == 0 {
		return result, errors.New("invalid runtime request")
	}
	var subject map[string]json.RawMessage
	_ = json.Unmarshal(event["subject"], &subject)
	if provider == "codex" {
		return result, errors.New("Codex request projection is not yet supported")
	}
	if provider == "devin" {
		if _, exists := subject["toolCall"]; exists {
			var tool map[string]json.RawMessage
			_ = json.Unmarshal(subject["toolCall"], &tool)
			title := "Provider approval"
			if raw, ok := tool["title"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
				var value string
				if json.Unmarshal(raw, &value) == nil {
					title = value
				}
			}
			var rawOptions []json.RawMessage
			if json.Unmarshal(subject["options"], &rawOptions) != nil || rawOptions == nil {
				return result, errors.New("invalid Devin approval options")
			}
			options := []stablePermissionOption{}
			for _, raw := range rawOptions {
				var option map[string]json.RawMessage
				if json.Unmarshal(raw, &option) != nil {
					continue
				}
				var id, label string
				if json.Unmarshal(option["optionId"], &id) != nil || json.Unmarshal(option["name"], &label) != nil || bytes.Equal(bytes.TrimSpace(option["optionId"]), []byte("null")) || bytes.Equal(bytes.TrimSpace(option["name"]), []byte("null")) {
					continue
				}
				kind := jsonString(option["kind"])
				options = append(options, stablePermissionOption{ID: id, Label: label, Allow: kind == "allow_once" || kind == "allow_always"})
			}
			result.Kind = "permission"
			result.Payload, _ = json.Marshal(map[string]any{"requestId": *requestID, "title": title, "titleI18n": nil, "detail": "", "detailI18n": nil, "options": options})
			return result, nil
		}
		if schema, exists := subject["requestedSchema"]; exists {
			var schemaObject map[string]json.RawMessage
			var properties map[string]json.RawMessage
			if json.Unmarshal(schema, &schemaObject) == nil && json.Unmarshal(schemaObject["properties"], &properties) == nil && len(properties) > 0 {
				keys := make([]string, 0, len(properties))
				for key := range properties {
					keys = append(keys, key)
				}
				sort.Strings(keys)
				questions := make([]stableInputQuestion, 0, len(keys))
				for _, key := range keys {
					var field map[string]json.RawMessage
					_ = json.Unmarshal(properties[key], &field)
					header, question := key, key
					if value, ok := field["title"]; ok {
						var text string
						if json.Unmarshal(value, &text) == nil && !bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
							header = text
						}
					}
					if value, ok := field["description"]; ok {
						var text string
						if json.Unmarshal(value, &text) == nil && !bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
							question = text
						}
					}
					var values []json.RawMessage
					_ = json.Unmarshal(field["enum"], &values)
					options := []stableInputOption{}
					for _, value := range values {
						var label string
						if len(value) > 0 && value[0] == '"' {
							_ = json.Unmarshal(value, &label)
						} else {
							compact := new(bytes.Buffer)
							if json.Compact(compact, value) == nil {
								label = compact.String()
							}
						}
						if label != "" {
							options = append(options, stableInputOption{Label: label})
						}
					}
					questions = append(questions, stableInputQuestion{ID: key, Header: header, Question: question, Options: options})
				}
				result.Kind = "userInputRequested"
				result.Payload, _ = json.Marshal(map[string]any{"requestId": *requestID, "questions": questions})
				result.InputSchema = append(json.RawMessage(nil), schema...)
				return result, nil
			}
		}
	}
	// The generic fallback is ported separately; do not lose or invent options.
	return result, errors.New("runtime request projection is not yet supported")
}
