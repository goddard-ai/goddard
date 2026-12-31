package storage

import (
	"encoding/json"
	"errors"
	"fmt"
	"strings"
)

type cursorQuestion struct {
	id       *string
	header   string
	prompt   string
	options  []stableInputOption
	multiple bool
}

// Cursor extensions may include unrecognized entries. Ignore malformed
// fields independently, so one empty option cannot hide the other questions.
func parseCursorQuestions(raw json.RawMessage) ([]cursorQuestion, error) {
	var items []json.RawMessage
	if err := json.Unmarshal(raw, &items); err != nil {
		return nil, err
	}
	questions := make([]cursorQuestion, 0, len(items))
	for _, item := range items {
		var fields map[string]json.RawMessage
		if json.Unmarshal(item, &fields) != nil {
			continue
		}
		var q cursorQuestion
		_ = json.Unmarshal(fields["header"], &q.header)
		_ = json.Unmarshal(fields["prompt"], &q.prompt)
		_ = json.Unmarshal(fields["allowMultiple"], &q.multiple)
		var id string
		if json.Unmarshal(fields["id"], &id) == nil && string(fields["id"]) != "null" {
			q.id = &id
		}
		var options []json.RawMessage
		_ = json.Unmarshal(fields["options"], &options)
		for _, option := range options {
			var choice struct{ Label, Description string }
			if json.Unmarshal(option, &choice) != nil {
				continue
			}
			if label := strings.TrimSpace(choice.Label); label != "" {
				opt := stableInputOption{Label: label}
				if desc := strings.TrimSpace(choice.Description); desc != "" {
					opt.Description = &desc
				}
				q.options = append(q.options, opt)
			}
		}
		questions = append(questions, q)
	}
	return questions, nil
}

// Keep Cursor's original questions for the response. A prompt can serve as
// a display identity, but only a supplied ID is valid on the provider wire.
func projectCursorQuestions(provider, requestID string, raw json.RawMessage) (StableRequestEvent, error) {
	source, err := parseCursorQuestions(raw)
	if err != nil {
		return StableRequestEvent{}, err
	}
	questions := make([]stableInputQuestion, 0, len(source))
	for i, q := range source {
		text := strings.TrimSpace(q.prompt)
		if text == "" {
			continue
		}
		id := text
		if q.id != nil && *q.id != "" {
			id = *q.id
		}
		item := stableInputQuestion{ID: id, Header: "Question", Question: text, MultiSelect: q.multiple}
		item.Options = q.options
		if provider == "claude" || provider == "copilot" || provider == "deepSeek" || provider == "openCode" || provider == "muse" {
			item.Header = strings.TrimSpace(q.header)
			if item.Header == "" {
				item.Header = fmt.Sprintf("Question %d", i+1)
			}
			if item.Options == nil {
				item.Options = []stableInputOption{}
			}
		} else {
			for i := range item.Options {
				item.Options[i].Description = &item.Options[i].Label
			}
		}
		if provider == "cursor" && len(item.Options) == 0 {
			description := "Continue"
			item.Options = []stableInputOption{{Label: "OK", Description: &description}}
		}
		questions = append(questions, item)
	}
	if len(questions) == 0 {
		return StableRequestEvent{}, errors.New("empty Cursor question request")
	}
	payload, err := json.Marshal(map[string]any{"requestId": requestID, "questions": questions})
	return StableRequestEvent{Kind: "userInputRequested", Payload: payload, InputSchema: append(json.RawMessage(nil), raw...)}, err
}

func cursorQuestionResponse(raw json.RawMessage, submitted []StableInputAnswer) (json.RawMessage, error) {
	questions, err := parseCursorQuestions(raw)
	if err != nil {
		return nil, err
	}
	byID := make(map[string][]string, len(submitted))
	for _, answer := range submitted {
		if _, seen := byID[answer.QuestionID]; !seen {
			byID[answer.QuestionID] = answer.Answers
		}
	}
	answers := make(map[string]any, len(questions))
	for _, q := range questions {
		if q.id == nil {
			continue
		}
		values := byID[*q.id]
		if q.multiple {
			answers[*q.id] = append([]string{}, values...)
		} else if len(values) > 0 {
			answers[*q.id] = values[0]
		} else {
			answers[*q.id] = ""
		}
	}
	return json.Marshal(map[string]any{"answers": answers})
}
