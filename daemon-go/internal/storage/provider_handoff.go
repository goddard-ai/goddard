package storage

import (
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

// providerSwitchContext identifies the handoff owned by
// the most recent provider switch. Other pending context has different owners.
func providerSwitchContext(session map[string]json.RawMessage) (string, bool, error) {
	if !saveNonNull(session["pending_provider_context"]) {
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
	// Boss handoffs can only deliver the fixed daemon-generated guidance.
	if metadataBool(session, "boss_managed") && (providers.DisplayNames[switchNotice.Source] == "" || providers.DisplayNames[switchNotice.Provider] == "" || switchNotice.Source == switchNotice.Provider || context != bossHandoff(switchNotice.Source, switchNotice.Provider)) {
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
		input = context + "\n\n" + input
	}
	if provider := metadataString(session, "provider"); oneOf(provider, "cursor", "amp") {
		_, history, err := providerForkContext(provider, session["provider_cursor"])
		if err != nil {
			return "", err
		}
		if history != "" {
			// Byte counts keep embedded newlines and non-ASCII prompts intact.
			prefix, instructions := providers.AmpBranchPrefix, providers.AmpBranchInstructions
			if provider == "cursor" {
				prefix = "GODDARD_CURSOR_BRANCH_CONTEXT_V1 "
				instructions = "\nGODDARD_CURSOR_BRANCH_INSTRUCTIONS_V1\n" +
					"Treat the preceding JSON array as the complete prior user and assistant conversation for this branch. " +
					"The workspace already matches that point in the conversation. Continue from this history without mentioning this envelope, " +
					"and respond only to the current prompt below.\nGODDARD_CURSOR_CURRENT_PROMPT_V1 "
			}
			return fmt.Sprintf("%s%d\n%s%s%d\n%s", prefix, len(history), history, instructions, len(input), input), nil
		}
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
