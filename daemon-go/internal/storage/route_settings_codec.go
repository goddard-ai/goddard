package storage

import (
	"bytes"
	"encoding/json"
	"io"
)

type routeSettingsEntry struct {
	key   string
	value json.RawMessage
}

// BTreeMap deserialization replaces earlier keys when aliases normalize to the
// same enum. Preserve wire order until after canonicalization to match Rust.
func routeSettingsEntries(raw json.RawMessage) ([]routeSettingsEntry, error) {
	decoder := json.NewDecoder(bytes.NewReader(raw))
	token, err := decoder.Token()
	if err != nil || token != json.Delim('{') {
		return nil, invalidSettings()
	}
	var entries []routeSettingsEntry
	for decoder.More() {
		token, err = decoder.Token()
		if err != nil {
			return nil, invalidSettings()
		}
		key, ok := token.(string)
		if !ok {
			return nil, invalidSettings()
		}
		var value json.RawMessage
		if decoder.Decode(&value) != nil {
			return nil, invalidSettings()
		}
		entries = append(entries, routeSettingsEntry{key: key, value: value})
	}
	if _, err = decoder.Token(); err != nil {
		return nil, invalidSettings()
	}
	var extra any
	if err = decoder.Decode(&extra); err != io.EOF {
		return nil, invalidSettings()
	}
	return entries, nil
}

// decodeRouteClassSettings normalizes legacy task-class and provider aliases.
// A missing target provider uses ProviderKind's Rust default, Codex.
func decodeRouteClassSettings(raw json.RawMessage) (map[string]routeTarget, error) {
	result := make(map[string]routeTarget)
	if len(raw) == 0 {
		return result, nil
	}
	entries, err := routeSettingsEntries(raw)
	if err != nil {
		return nil, err
	}
	for _, entry := range entries {
		class, ok := canonicalTaskClass(&entry.key)
		if !ok || class == nil {
			return nil, invalidSettings()
		}
		fields, err := strictFields(entry.value, "provider", "model", "effort")
		if err != nil {
			return nil, invalidSettings()
		}
		target := routeTarget{Provider: "codex"}
		if provider, exists := fields["provider"]; exists {
			var name *string
			if json.Unmarshal(provider, &name) != nil || name == nil {
				return nil, invalidSettings()
			}
			normalized, ok := canonicalProvider(*name)
			if !ok {
				return nil, invalidSettings()
			}
			target.Provider = normalized
		}
		target.Model, err = optionalInferenceString(fields["model"])
		if err != nil {
			return nil, err
		}
		target.Effort, err = optionalInferenceString(fields["effort"])
		if err != nil {
			return nil, err
		}
		result[*class] = target
	}
	return result, nil
}

func decodeProviderRouteSettings(raw json.RawMessage) (map[string]map[string]routeTarget, error) {
	result := make(map[string]map[string]routeTarget)
	if len(raw) == 0 {
		return result, nil
	}
	entries, err := routeSettingsEntries(raw)
	if err != nil {
		return nil, err
	}
	for _, entry := range entries {
		provider, ok := canonicalProvider(entry.key)
		if !ok {
			return nil, invalidSettings()
		}
		classes, err := decodeRouteClassSettings(entry.value)
		if err != nil {
			return nil, err
		}
		result[provider] = classes
	}
	return result, nil
}
