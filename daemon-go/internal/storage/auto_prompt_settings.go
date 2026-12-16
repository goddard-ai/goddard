package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"math"
	"reflect"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type AutoPromptQuestion struct {
	ID           string   `json:"id"`
	Instructions string   `json:"instructions"`
	Weight       *float64 `json:"weight,omitempty"`
}
type AutoPromptRule struct {
	ID        string               `json:"id"`
	Name      string               `json:"name"`
	Prompt    string               `json:"prompt"`
	Questions []AutoPromptQuestion `json:"questions"`
	Threshold *float64             `json:"threshold,omitempty"`
	Enabled   bool                 `json:"enabled"`
}

func autoPromptNumber(n float64) *float64 { return &n }

// DefaultAutoPromptRules matches the shipped Rust settings default. Each call
// returns independent values so later user edits cannot alter the template.
func DefaultAutoPromptRules() []AutoPromptRule {
	return []AutoPromptRule{{
		ID: "161bb5c7-f758-410c-9d39-a93483d1ad38", Name: "Sharpen complex answers",
		Prompt:    "Rewrite the answer to be more concise, direct, and focused on the user's request. Preserve the information needed to answer fully, and remove unnecessary detail or tangents.",
		Questions: []AutoPromptQuestion{{ID: "07cb3e33-a1f5-4c8c-a4d7-a2d3dac7ac6f", Instructions: "Does the response materially overwhelm the user because it is much longer, denser, or broader than needed for their request? An answer that is already concise, direct, and sufficient must score near zero. Do not count minor edits or merely imaginable shortening.", Weight: autoPromptNumber(1)}},
		Threshold: autoPromptNumber(0.85), Enabled: false,
	}}
}

func requiredAutoPromptString(raw json.RawMessage) (string, error) {
	var value *string
	if json.Unmarshal(raw, &value) != nil || value == nil {
		return "", errors.New("invalid auto-prompt string")
	}
	return *value, nil
}
func optionalAutoPromptFloat(raw json.RawMessage) (*float64, error) {
	if len(raw) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return nil, nil
	}
	var value float64
	if json.Unmarshal(raw, &value) != nil || math.IsNaN(value) || math.IsInf(value, 0) {
		return nil, errors.New("invalid auto-prompt number")
	}
	return &value, nil
}

// DecodeAutoPromptRules distinguishes an absent field from an explicit empty
// array. It applies Rust's field defaults and ignores unknown nested fields.
func DecodeAutoPromptRules(raw json.RawMessage) ([]AutoPromptRule, error) {
	if len(raw) == 0 {
		return DefaultAutoPromptRules(), nil
	}
	var items []json.RawMessage
	if json.Unmarshal(raw, &items) != nil || items == nil {
		return nil, errors.New("invalid auto-prompt rules")
	}
	rules := make([]AutoPromptRule, 0, len(items))
	for _, item := range items {
		fields, err := strictFields(item, "id", "name", "prompt", "questions", "threshold", "enabled")
		if err != nil {
			return nil, errors.New("invalid auto-prompt rule")
		}
		var rule AutoPromptRule
		id, err := requiredAutoPromptString(fields["id"])
		if err != nil {
			return nil, err
		}
		rule.ID, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, errors.New("invalid auto-prompt identity")
		}
		rule.Name, err = requiredAutoPromptString(fields["name"])
		if err != nil {
			return nil, err
		}
		rule.Prompt, err = requiredAutoPromptString(fields["prompt"])
		if err != nil {
			return nil, err
		}
		var questions []json.RawMessage
		if json.Unmarshal(fields["questions"], &questions) != nil || questions == nil {
			return nil, errors.New("invalid auto-prompt questions")
		}
		rule.Questions = make([]AutoPromptQuestion, 0, len(questions))
		for _, rawQuestion := range questions {
			q, err := strictFields(rawQuestion, "id", "instructions", "weight")
			if err != nil {
				return nil, errors.New("invalid auto-prompt question")
			}
			id, err := requiredAutoPromptString(q["id"])
			if err != nil {
				return nil, err
			}
			normalized, err := wireuuid.Normalize(id)
			if err != nil {
				return nil, errors.New("invalid auto-prompt question identity")
			}
			text, err := requiredAutoPromptString(q["instructions"])
			if err != nil {
				return nil, err
			}
			weight, err := optionalAutoPromptFloat(q["weight"])
			if err != nil {
				return nil, err
			}
			rule.Questions = append(rule.Questions, AutoPromptQuestion{ID: normalized, Instructions: text, Weight: weight})
		}
		rule.Threshold, err = optionalAutoPromptFloat(fields["threshold"])
		if err != nil {
			return nil, err
		}
		if len(fields["enabled"]) > 0 {
			var enabled *bool
			if json.Unmarshal(fields["enabled"], &enabled) != nil || enabled == nil {
				return nil, errors.New("invalid auto-prompt enabled flag")
			}
			rule.Enabled = *enabled
		}
		rules = append(rules, rule)
	}
	return rules, nil
}

// RefreshUntouchedAutoPromptRules updates only the first matching shipped rule
// when every field still matches one of the historical shipped versions.
func RefreshUntouchedAutoPromptRules(rules []AutoPromptRule) bool {
	current := DefaultAutoPromptRules()[0]
	latest := DefaultAutoPromptRules()[0]
	latest.Enabled = true
	previous := DefaultAutoPromptRules()[0]
	previous.Enabled = true
	previous.Prompt = "Rewrite your answer only if it is materially too long, dense, or broad for the user's request. If it is already concise and sufficient, do not add or send anything."
	original := AutoPromptRule{ID: current.ID, Name: current.Name, Prompt: "I need to understand this quickly. Please sharpen your explanation.", Questions: []AutoPromptQuestion{
		{ID: "07cb3e33-a1f5-4c8c-a4d7-a2d3dac7ac6f", Instructions: "Read the user's prompt and the agent's response. Is the response likely to overwhelm the user — longer, denser, or broader than what they asked for and can quickly act on?", Weight: autoPromptNumber(1)},
		{ID: "68fc32f8-9c2c-416f-a37f-f94cdd135148", Instructions: "Could the response's essential answer be delivered in a much shorter reply without losing what the user needs?", Weight: autoPromptNumber(0.5)},
	}, Threshold: autoPromptNumber(0.65), Enabled: true}
	for i := range rules {
		if rules[i].ID != current.ID {
			continue
		}
		if reflect.DeepEqual(rules[i], original) || reflect.DeepEqual(rules[i], previous) || reflect.DeepEqual(rules[i], latest) {
			rules[i] = current
			return true
		}
		return false
	}
	return false
}

func (r AutoPromptRule) ValidForDispatch() bool {
	return r.Enabled && r.ValidForDispatchWithoutEnabled()
}

func (r AutoPromptRule) ValidForDispatchWithoutEnabled() bool {
	if strings.TrimSpace(r.Name) == "" || strings.TrimSpace(r.Prompt) == "" || len(r.Questions) == 0 || r.Threshold == nil || math.IsNaN(*r.Threshold) || math.IsInf(*r.Threshold, 0) || *r.Threshold < 0 || *r.Threshold > 1 {
		return false
	}
	for _, q := range r.Questions {
		if strings.TrimSpace(q.Instructions) == "" || q.Weight == nil || math.IsNaN(*q.Weight) || math.IsInf(*q.Weight, 0) || *q.Weight <= 0 {
			return false
		}
	}
	return true
}

// RefreshAutoPromptSettingsOnOpen applies the startup-only rule migration to
// an already validated settings document. The full codec remains responsible
// for all other fields and defaults before invoking this function.
func RefreshAutoPromptSettingsOnOpen(raw []byte) ([]byte, bool, error) {
	fields, err := strictFields(raw, "auto_prompts")
	if err != nil {
		return nil, false, errors.New("invalid settings document")
	}
	if len(fields["auto_prompts"]) == 0 {
		return append([]byte(nil), raw...), false, nil
	}
	rules, err := DecodeAutoPromptRules(fields["auto_prompts"])
	if err != nil {
		return nil, false, err
	}
	if !RefreshUntouchedAutoPromptRules(rules) {
		return append([]byte(nil), raw...), false, nil
	}
	var document map[string]json.RawMessage
	if json.Unmarshal(raw, &document) != nil || document == nil {
		return nil, false, errors.New("invalid settings document")
	}
	document["auto_prompts"], err = json.Marshal(rules)
	if err != nil {
		return nil, false, errors.New("invalid auto-prompt rules")
	}
	result, err := json.Marshal(document)
	return result, err == nil, err
}
