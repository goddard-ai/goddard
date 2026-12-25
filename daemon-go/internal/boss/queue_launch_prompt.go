package boss

import (
	"encoding/json"
	"errors"
	"strings"
)

// BuildQueuedLaunchPrompt assembles the single provider turn for a validated
// dispatch. adoptedOwner is the previous owner resolved during workspace
// adoption. Revival uses the existing workspace and skips blank prompts.
func BuildQueuedLaunchPrompt(employee json.RawMessage, revival bool, adoptedOwner *string) (prompt, supervisor string, err error) {
	fields, err := continuityObject(employee)
	if err != nil {
		return "", "", err
	}
	supervisor, err = continuityUUID(fields, "supervisorId")
	if err != nil {
		return "", "", err
	}
	ticket, err := continuityObject(fields["ticket"])
	if err != nil {
		return "", "", err
	}
	initial, err := continuityRequired[string](ticket, "prompt")
	if err != nil {
		return "", "", err
	}
	pending, err := continuityArray(ticket, "pendingPrompts")
	if err != nil {
		return "", "", err
	}
	parts := make([]string, 0, 1+len(pending))
	if !revival || strings.TrimSpace(initial) != "" {
		parts = append(parts, initial)
	}
	for _, raw := range pending {
		var value *string
		if json.Unmarshal(raw, &value) != nil || value == nil {
			return "", "", errors.New("invalid pending Boss prompt")
		}
		if !revival || strings.TrimSpace(*value) != "" {
			parts = append(parts, *value)
		}
	}
	prompt = strings.Join(parts, "\n\n")
	if !revival && adoptedOwner != nil {
		prompt = appendAdoptedWorktreeNotice(prompt, *adoptedOwner)
	}
	return prompt, supervisor, nil
}

func appendAdoptedWorktreeNotice(prompt, owner string) string {
	return prompt + "\n\nThis workspace was adopted from " + owner + ", a finished employee — its uncommitted work is still in the checkout. Continue it; do not reset or clean anything you did not make."
}
