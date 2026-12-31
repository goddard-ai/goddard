package storage

import (
	"context"
	"encoding/json"
	"errors"
	"reflect"
)

const ComposerDraftsSetting = "composer_drafts_experiment_enabled"

// CandidateMCPSettingsValidator checks the effects of MCP changes before saving.
type CandidateMCPSettingsValidator func(current, proposed []byte) error

// SaveCandidateSettings persists only preferences implemented by the
// candidate. Reapply the supported change to the raw document so fields
// omitted from the public view survive the write.
func SaveCandidateSettings(ctx context.Context, path string, current, proposed []byte, validateMCP CandidateMCPSettingsValidator, secrets InferenceCredentialStore) (json.RawMessage, error) {
	codec := PartialDaemonSettingsCodec{}
	before, err := codec.PublicDocument(current)
	if err != nil {
		return nil, err
	}
	// Validate the complete request before touching the secret store. Keep
	// staged keys out of the MCP validator and the public settings view.
	normalized, _, err := codec.decode(proposed, true)
	if err != nil {
		return nil, err
	}
	var staged map[string]json.RawMessage
	if err := json.Unmarshal(normalized, &staged); err != nil {
		return nil, err
	}
	var existing map[string]json.RawMessage
	if err := json.Unmarshal(before, &existing); err != nil {
		return nil, err
	}
	inferenceChanged := false
	for _, key := range []string{"inference", "eval"} {
		if !reflect.DeepEqual(existing[key], staged[key]) {
			inferenceChanged = true
			if existing[key] == nil {
				delete(staged, key)
			} else {
				staged[key] = existing[key]
			}
		}
	}
	sanitized, err := json.Marshal(staged)
	if err != nil {
		return nil, err
	}
	after, err := codec.PublicDocument(sanitized)
	if err != nil {
		return nil, err
	}
	var requested map[string]json.RawMessage
	if err := json.Unmarshal(after, &requested); err != nil {
		return nil, err
	}
	changes := map[string]json.RawMessage{
		ComposerDraftsSetting:    requested[ComposerDraftsSetting],
		"agent_settings_enabled": requested["agent_settings_enabled"],
		"custom_commands":        requested["custom_commands"],
		"route_classes":          requested["route_classes"],
		"provider_route_classes": requested["provider_route_classes"],
	}
	for _, key := range []string{"computer_use_enabled", "computer_use_experiment_enabled", "computer_use_allowed_apps", "subagents_enabled", "keep_awake", "disabled_providers", "provider_binary_overrides", "title_models", "qa_branch"} {
		if !reflect.DeepEqual(existing[key], requested[key]) {
			changes[key] = requested[key]
		}
	}
	if validateMCP != nil {
		changedMCP := false
		for _, key := range []string{"mcp_servers", "integrations_enabled"} {
			if !reflect.DeepEqual(existing[key], requested[key]) {
				changes[key] = requested[key]
				changedMCP = true
			}
		}
		if changedMCP {
			if err := validateMCP(before, after); err != nil {
				return nil, err
			}
		}
	}
	for key := range changes {
		delete(existing, key)
		delete(requested, key)
	}
	if !reflect.DeepEqual(existing, requested) {
		return nil, errors.New("requested settings effects are unavailable")
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if inferenceChanged {
		failed := false
		safe, _, err := codec.AbsorbInferenceSettingsDocument(ctx, normalized, secrets, func(string) { failed = true })
		if failed {
			return nil, errors.New("could not store inference credential")
		}
		if err != nil {
			return nil, err
		}
		after, err = codec.PublicDocument(safe)
		if err != nil {
			return nil, err
		}
		var resolved map[string]json.RawMessage
		if err := json.Unmarshal(after, &resolved); err != nil {
			return nil, err
		}
		changes["eval"] = resolved["eval"]
		changes["inference"] = resolved["inference"]
	}
	// Decode into a fresh map to preserve exactly the fields from disk.
	var document map[string]json.RawMessage
	if err := json.Unmarshal(current, &document); err != nil {
		return nil, err
	}
	for key, value := range changes {
		if value == nil {
			delete(document, key)
		} else {
			document[key] = value
		}
	}
	updated, err := json.Marshal(document)
	if err != nil {
		return nil, err
	}
	if err := writeSettingsAtomic(path, updated); err != nil {
		return nil, err
	}
	return after, nil
}

// SaveCandidateIntegrationProviders changes the assignment without replacing
// unrelated settings. The daemon serializes this operation with other writes.
func SaveCandidateIntegrationProviders(path string, current []byte, id string, providers json.RawMessage, validate CandidateMCPSettingsValidator) (json.RawMessage, error) {
	proposed, err := updateIntegrationProviders(current, id, providers)
	if err != nil {
		return nil, err
	}
	return saveCandidateIntegration(path, current, proposed, validate, nil)
}

// DisconnectCandidateIntegration commits removal before its caller removes
// the saved credential.
func DisconnectCandidateIntegration(path string, current []byte, id string, validate CandidateMCPSettingsValidator) (json.RawMessage, error) {
	proposed, err := removeIntegration(current, id)
	if err != nil {
		return nil, err
	}
	return saveCandidateIntegration(path, current, proposed, validate, nil)
}

// ConnectCandidateIntegration records a connected or pending selection after validating delivery.
func ConnectCandidateIntegration(path string, current []byte, id, variant, auth string, providers json.RawMessage, validate CandidateMCPSettingsValidator, storeCredential func() error) (json.RawMessage, error) {
	if auth == "connected" && storeCredential == nil {
		return nil, errors.New("integration credential store is unavailable")
	}
	proposed, err := connectIntegrationSettings(current, id, variant, auth, providers)
	if err != nil {
		return nil, err
	}
	return saveCandidateIntegration(path, current, proposed, validate, storeCredential)
}

func saveCandidateIntegration(path string, current, proposed []byte, validate CandidateMCPSettingsValidator, beforeCommit func() error) (json.RawMessage, error) {
	if validate == nil {
		return nil, errors.New("integration provider delivery is unavailable")
	}
	codec := PartialDaemonSettingsCodec{}
	before, err := codec.PublicDocument(current)
	if err != nil {
		return nil, err
	}
	after, err := codec.PublicDocument(proposed)
	if err != nil {
		return nil, err
	}
	if err := validate(before, after); err != nil {
		return nil, err
	}
	if beforeCommit != nil {
		if err := beforeCommit(); err != nil {
			return nil, err
		}
	}
	if err := writeSettingsAtomic(path, proposed); err != nil {
		return nil, err
	}
	return after, nil
}

// CompleteCandidateIntegrationAuth applies an OAuth result only while the
// original selection is still pending.
func CompleteCandidateIntegrationAuth(path string, current []byte, id, variant string, storeCredential func() error) (json.RawMessage, error) {
	var doc map[string]json.RawMessage
	if json.Unmarshal(current, &doc) != nil || doc == nil {
		return nil, invalidSettings()
	}
	items, err := decodeIntegrationSettings(doc["integrations"])
	if err != nil {
		return nil, err
	}
	for i, item := range items {
		if item.ID != id {
			continue
		}
		if item.VariantID != variant || item.Auth != "needsAuth" {
			break
		}
		items[i].Auth = "connected"
		doc["integrations"] = settingsRaw(items)
		proposed, err := json.Marshal(doc)
		if err != nil {
			return nil, err
		}
		return saveCandidateIntegration(path, current, proposed, func(_, _ []byte) error { return nil }, storeCredential)
	}
	return nil, errors.New("integration authorization selection changed")
}
