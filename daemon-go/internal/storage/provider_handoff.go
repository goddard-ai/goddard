package storage

import (
	"encoding/json"
	"errors"
	"strings"
)

// providerSwitchContext identifies only the ordinary-task handoff owned by
// the most recent provider switch. Other pending context has different owners.
func providerSwitchContext(session map[string]json.RawMessage) (string, bool, error) {
	if metadataBool(session, "boss_managed") || !saveNonNull(session["pending_provider_context"]) {
		return "", false, nil
	}
	var context string
	if json.Unmarshal(session["pending_provider_context"], &context) != nil {
		return "", false, errors.New("invalid provider switch context")
	}
	switchNotice, err := latestSavedProviderSwitch(session)
	if err != nil {
		return "", false, err
	}
	if switchNotice == nil || switchNotice.Provider != metadataString(session, "provider") {
		return "", false, nil
	}
	return context, true, nil
}

func providerSwitchInput(session map[string]json.RawMessage, input string) (string, error) {
	context, pending, err := pendingPromptContext(session)
	if err != nil {
		return "", err
	}
	if pending && !strings.HasPrefix(input, context) {
		return context + "\n\n" + input, nil
	}
	return input, nil
}

// Do not forward arbitrary pending context from a saved task. Reconstruct
// a friend delivery from the assistant turn with the reference-only wrapper.
func pendingPromptContext(session sessionFields) (string, bool, error) {
	handoff, ok, err := providerSwitchContext(session)
	if err != nil || ok || metadataBool(session, "boss_managed") {
		return handoff, ok, err
	}
	if saveNonNull(session["pending_provider_context"]) && !strings.HasPrefix(metadataString(session, "pending_provider_context"), friendContextPrefix) {
		return "", false, nil
	}
	text, ok := initialFriendContext(session)
	return text, ok, nil
}
