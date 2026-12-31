package storage

import (
	"encoding/json"
	"errors"
	"fmt"
	"strings"
)

type grokQuestion struct {
	ID          *string
	Question    string
	MultiSelect bool
	Options     []struct{ Label, Description, Preview string }
}

func projectGrokQuestions(requestID string, raw json.RawMessage) (StableRequestEvent, error) {
	var source []grokQuestion
	if err := json.Unmarshal(raw, &source); err != nil {
		return StableRequestEvent{}, err
	}
	questions := make([]stableInputQuestion, 0, len(source))
	for i, q := range source {
		text := strings.TrimSpace(q.Question)
		if text == "" {
			continue
		}
		id := text
		if q.ID != nil && *q.ID != "" {
			id = *q.ID
		}
		item := stableInputQuestion{ID: id, Header: fmt.Sprintf("Question %d", i+1), Question: text, MultiSelect: q.MultiSelect}
		for _, option := range q.Options {
			label := strings.TrimSpace(option.Label)
			if label == "" {
				continue
			}
			value := stableInputOption{Label: label}
			if description := strings.TrimSpace(option.Description); description != "" {
				value.Description = &description
			}
			item.Options = append(item.Options, value)
		}
		if len(item.Options) == 0 {
			description := "Continue"
			item.Options = []stableInputOption{{Label: "OK", Description: &description}}
		}
		questions = append(questions, item)
	}
	if len(questions) == 0 {
		return StableRequestEvent{}, errors.New("empty Grok question request")
	}
	payload, err := json.Marshal(map[string]any{"requestId": requestID, "questions": questions})
	return StableRequestEvent{Kind: "userInputRequested", Payload: payload, InputSchema: append(json.RawMessage(nil), raw...)}, err
}

// Grok keys native answers by the original question text. Free text
// belongs in annotations and can accompany one or more offered choices.
func grokQuestionResponse(raw json.RawMessage, submitted []StableInputAnswer) (json.RawMessage, error) {
	var questions []grokQuestion
	if err := json.Unmarshal(raw, &questions); err != nil {
		return nil, err
	}
	answers := make(map[string][]string)
	annotations := make(map[string]map[string]string)
	for _, q := range questions {
		if q.Question == "" {
			continue
		}
		var values []string
		for _, a := range submitted {
			if (q.ID != nil && a.QuestionID == *q.ID) || a.QuestionID == q.Question {
				values = a.Answers
				break
			}
		}
		choices := make(map[string]string)
		for _, o := range q.Options {
			choices[o.Label] = strings.TrimSpace(o.Preview)
		}
		selected := []string{}
		var notes []string
		annotation := map[string]string{}
		for _, v := range values {
			preview, ok := choices[v]
			if !ok {
				notes = append(notes, v)
				continue
			}
			selected = append(selected, v)
			if !q.MultiSelect && annotation["preview"] == "" && preview != "" {
				annotation["preview"] = preview
			}
		}
		if text := strings.Join(notes, "\n"); text != "" {
			annotation["notes"] = text
			if len(selected) == 0 {
				selected = append(selected, "Other")
			}
		}
		answers[q.Question] = selected
		if len(annotation) > 0 {
			annotations[q.Question] = annotation
		}
	}
	result := map[string]any{"outcome": "accepted", "answers": answers}
	if len(annotations) > 0 {
		result["annotations"] = annotations
	}
	return json.Marshal(result)
}
