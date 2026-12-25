// Package renamecard owns the canonical wire representation of a daemon
// rename permission. Its validator is also used for persisted recovery data.
package renamecard

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func Encode(id, title, current string) (json.RawMessage, error) {
	parsed, err := wireuuid.Normalize(strings.TrimPrefix(id, "agent-rename-"))
	if err != nil || id != "agent-rename-"+parsed || parsed == "00000000-0000-0000-0000-000000000000" || strings.TrimSpace(title) == "" {
		return nil, errors.New("invalid agent rename card")
	}
	return json.Marshal(map[string]any{
		"requestId":  id,
		"title":      fmt.Sprintf("Rename this task to “%s”?", title),
		"titleI18n":  map[string]any{"key": "session.agent_rename_request", "args": map[string]string{"title": title}},
		"detail":     fmt.Sprintf("The agent wants to rename this task from “%s”.", current),
		"detailI18n": map[string]any{"key": "session.agent_rename_request_from", "args": map[string]string{"current": current}},
		"options": []any{
			map[string]any{"id": "once", "label": "Rename", "labelI18n": map[string]string{"key": "session.agent_rename_once"}, "allow": true},
			map[string]any{"id": "deny", "label": "Deny", "labelI18n": map[string]string{"key": "common.deny"}, "allow": false},
		},
	})
}

// Validate accepts only the exact canonical card for the admitted title. The
// old name is taken from the card and returned only after all fields agree.
func Validate(raw json.RawMessage, id, title string) (string, error) {
	var event struct {
		DetailI18n struct {
			Args map[string]string `json:"args"`
		} `json:"detailI18n"`
	}
	if json.Unmarshal(raw, &event) != nil {
		return "", errors.New("invalid agent rename card")
	}
	current, ok := event.DetailI18n.Args["current"]
	if !ok {
		return "", errors.New("invalid agent rename card")
	}
	want, err := Encode(id, title, current)
	if err != nil || !bytes.Equal(raw, want) {
		return "", errors.New("invalid agent rename card")
	}
	return current, nil
}
