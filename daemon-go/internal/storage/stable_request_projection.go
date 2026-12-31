package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
)

// StableRequestEvent is the client driver-event payload for a retained
// provider request. InputSchema is retained for constructing an ACP answer;
// it must not be substituted with the displayed questions.
type StableRequestEvent struct {
	Kind        string
	Payload     json.RawMessage
	InputSchema json.RawMessage
}

type stablePermissionOption struct {
	ID        string             `json:"id"`
	Label     string             `json:"label"`
	LabelI18n *stableTranslation `json:"labelI18n,omitempty"`
	Allow     bool               `json:"allow"`
}
type stableTranslation struct {
	Key string `json:"key"`
}
type stableInputOption struct {
	Label       string  `json:"label"`
	Description *string `json:"description,omitempty"`
}
type stableInputQuestion struct {
	ID          string              `json:"id"`
	Header      string              `json:"header"`
	Question    string              `json:"question"`
	Options     []stableInputOption `json:"options"`
	MultiSelect bool                `json:"multiSelect"`
}

func stableToolBridgeError() StableRequestEvent {
	payload, _ := json.Marshal("provider tool is waiting for the unqualified product bridge")
	return StableRequestEvent{Kind: "error", Payload: payload}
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
// Codex approvals and user input carry the Rust daemon's wire copy and keys.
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
	if provider == "grok" && class == "input" && subject["grokQuestions"] != nil {
		return projectGrokQuestions(*requestID, subject["grokQuestions"])
	}
	if oneOf(provider, "cursor", "claude", "copilot", "deepSeek", "openCode", "muse") && class == "input" && subject["cursorQuestions"] != nil {
		return projectCursorQuestions(provider, *requestID, subject["cursorQuestions"])
	}
	if provider == "codex" {
		projected, err := projectStableCodexRequest(*requestID, subject)
		if err != nil && class == "tool" {
			return stableToolBridgeError(), nil
		}
		if err == nil {
			return projected, err
		}
	}
	if stableACPProvider(provider) {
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
				if class == "tool" {
					return stableToolBridgeError(), nil
				}
				if class == "input" {
					return stableGenericInput(*requestID, subject), nil
				}
				return stableGenericApproval(*requestID, subject), nil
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
			_ = json.Unmarshal(schema, &schemaObject)
			// The order of schema properties is the order of questions in the client.
			if properties, err := orderedProviderEntries(schemaObject["properties"]); err == nil && len(properties) > 0 {
				questions := make([]stableInputQuestion, 0, len(properties))
				for _, property := range properties {
					key := property.key
					var field map[string]json.RawMessage
					_ = json.Unmarshal(property.value, &field)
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
							label, err = OrderedProviderJSON(value)
							if err != nil {
								return result, err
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
	if class == "tool" {
		return stableToolBridgeError(), nil
	}
	if class == "input" {
		return stableGenericInput(*requestID, subject), nil
	}
	return stableGenericApproval(*requestID, subject), nil
}

func stableGenericInput(id string, subject map[string]json.RawMessage) StableRequestEvent {
	payload, _ := json.Marshal(map[string]any{"requestId": id, "questions": stableGenericInputQuestions(subject["questions"])})
	return StableRequestEvent{Kind: "userInputRequested", Payload: payload, InputSchema: append(json.RawMessage(nil), subject["requestedSchema"]...)}
}

func stableGenericApproval(id string, subject map[string]json.RawMessage) StableRequestEvent {
	title, detail := "the provider is asking for approval", ""
	var value *string
	if json.Unmarshal(subject["title"], &value) == nil && value != nil {
		title = *value
	}
	value = nil
	if json.Unmarshal(subject["detail"], &value) == nil && value != nil {
		detail = *value
	}
	var entries []json.RawMessage
	_ = json.Unmarshal(subject["options"], &entries)
	options := []stablePermissionOption{}
	for _, raw := range entries {
		var option map[string]json.RawMessage
		var optionID *string
		if json.Unmarshal(raw, &option) != nil || json.Unmarshal(option["id"], &optionID) != nil || optionID == nil {
			continue
		}
		label := ""
		var parsedLabel *string
		if json.Unmarshal(option["label"], &parsedLabel) == nil && parsedLabel != nil {
			label = *parsedLabel
		}
		options = append(options, stablePermissionOption{ID: *optionID, Label: label, Allow: true})
	}
	payload, _ := json.Marshal(map[string]any{"requestId": id, "title": title, "titleI18n": nil, "detail": detail, "detailI18n": nil, "options": options})
	return StableRequestEvent{Kind: "permission", Payload: payload}
}

// Rust deserializes the complete fallback list or presents no questions.
func stableGenericInputQuestions(raw json.RawMessage) []stableInputQuestion {
	empty := []stableInputQuestion{}
	var entries []json.RawMessage
	if json.Unmarshal(raw, &entries) != nil || entries == nil {
		return empty
	}
	questions := make([]stableInputQuestion, 0, len(entries))
	for _, rawEntry := range entries {
		var fields map[string]json.RawMessage
		if json.Unmarshal(rawEntry, &fields) != nil || fields == nil {
			return empty
		}
		var q stableInputQuestion
		for name, dst := range map[string]*string{"id": &q.ID, "header": &q.Header, "question": &q.Question} {
			var value *string
			if json.Unmarshal(fields[name], &value) != nil || value == nil {
				return empty
			}
			*dst = *value
		}
		q.Options = []stableInputOption{}
		if options, ok := fields["options"]; ok {
			var rawOptions []json.RawMessage
			if json.Unmarshal(options, &rawOptions) != nil || rawOptions == nil {
				return empty
			}
			for _, rawOption := range rawOptions {
				var option struct {
					Label       *string `json:"label"`
					Description *string `json:"description"`
				}
				if json.Unmarshal(rawOption, &option) != nil || option.Label == nil {
					return empty
				}
				q.Options = append(q.Options, stableInputOption{Label: *option.Label, Description: option.Description})
			}
		}
		if multi, ok := fields["multiSelect"]; ok {
			var value *bool
			if json.Unmarshal(multi, &value) != nil || value == nil {
				return empty
			}
			q.MultiSelect = *value
		}
		questions = append(questions, q)
	}
	return questions
}

// projectStableCodexRequest mirrors the stable adapter's native request
// projection. Translation keys let each client localize the fixed labels.
func projectStableCodexRequest(id string, subject map[string]json.RawMessage) (StableRequestEvent, error) {
	var result StableRequestEvent
	method := jsonString(subject["method"])
	var params map[string]json.RawMessage
	_ = json.Unmarshal(subject["params"], &params)
	if method == "item/tool/requestUserInput" {
		var rawQuestions []json.RawMessage
		_ = json.Unmarshal(params["questions"], &rawQuestions)
		questions := make([]stableInputQuestion, 0, len(rawQuestions))
		for index, raw := range rawQuestions {
			var question map[string]json.RawMessage
			if json.Unmarshal(raw, &question) != nil {
				continue
			}
			text := strings.TrimSpace(jsonString(question["question"]))
			if text == "" {
				continue
			}
			questionID := jsonString(question["id"])
			if questionID == "" {
				questionID = fmt.Sprintf("question-%d", index)
			}
			header := jsonString(question["header"])
			if strings.TrimSpace(header) == "" {
				header = "Question"
			}
			var rawOptions []json.RawMessage
			_ = json.Unmarshal(question["options"], &rawOptions)
			options := make([]stableInputOption, 0, len(rawOptions))
			for _, rawOption := range rawOptions {
				var option map[string]json.RawMessage
				if json.Unmarshal(rawOption, &option) != nil {
					continue
				}
				label := strings.TrimSpace(jsonString(option["label"]))
				if label == "" {
					continue
				}
				description := strings.TrimSpace(jsonString(option["description"]))
				var detail *string
				if description != "" {
					detail = &description
				}
				options = append(options, stableInputOption{Label: label, Description: detail})
			}
			questions = append(questions, stableInputQuestion{ID: questionID, Header: header, Question: text, Options: options})
		}
		result.Kind = "userInputRequested"
		result.Payload, _ = json.Marshal(map[string]any{"requestId": id, "questions": questions})
		return result, nil
	}
	if strings.Contains(method, "requestApproval") {
		title, detail := "File change approval", "Apply the proposed file changes"
		if strings.Contains(method, "commandExecution") {
			title, detail = "Command approval", "Run a command"
			if value, ok := params["command"]; ok {
				var text *string
				if json.Unmarshal(value, &text) == nil && text != nil {
					detail = *text
				}
			}
		} else if value, ok := params["reason"]; ok {
			var text *string
			if json.Unmarshal(value, &text) == nil && text != nil {
				detail = *text
			}
		}
		options := []stablePermissionOption{
			{ID: "accept", Label: "Allow once", LabelI18n: &stableTranslation{Key: "permission.allow_once"}, Allow: true},
			{ID: "acceptForSession", Label: "Allow for session", LabelI18n: &stableTranslation{Key: "permission.allow_for_session"}, Allow: true},
			{ID: "decline", Label: "Deny", LabelI18n: &stableTranslation{Key: "common.deny"}},
		}
		result.Kind = "permission"
		result.Payload, _ = json.Marshal(map[string]any{"requestId": id, "title": title, "titleI18n": nil, "detail": detail, "detailI18n": nil, "options": options})
		return result, nil
	}
	return result, errors.New("Codex request projection is not yet supported")
}
