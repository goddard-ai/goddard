package storage

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

// SetIntegrationProviders updates the first matching selection under the same
// gate as settings and custom commands. A missing id still persists and invokes
// notify, matching Rust. Callbacks must not reenter a settings writer.
func (s *PartialSettingsOwner) SetIntegrationProviders(id string, rawProviders json.RawMessage, validate func(current, proposed []byte) error, notify func([]byte)) error {
	if s == nil || s.store == nil {
		return errors.New("settings owner is not initialized")
	}
	if !wirejson.ValidSurrogates(rawProviders) {
		return invalidSettings()
	}
	var values []json.RawMessage
	if json.Unmarshal(rawProviders, &values) != nil || values == nil {
		return invalidSettings()
	}
	providers := make([]string, 0, len(values))
	for _, value := range values {
		name, err := requiredAutoPromptString(value)
		if err != nil {
			return invalidSettings()
		}
		provider, ok := canonicalProvider(name)
		if !ok {
			return invalidSettings()
		}
		providers = append(providers, provider)
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	current := s.store.Get()
	var doc map[string]json.RawMessage
	if json.Unmarshal(current, &doc) != nil || doc == nil {
		return invalidSettings()
	}
	items, err := decodeIntegrationSettings(doc["integrations"])
	if err != nil {
		return err
	}
	for i := range items {
		if items[i].ID == id {
			items[i].Providers = providers
			break
		}
	}
	if len(items) > 0 {
		doc["integrations"] = settingsRaw(items)
	} else {
		delete(doc, "integrations")
	}
	proposed, err := json.Marshal(doc)
	if err != nil {
		return invalidSettings()
	}
	if validate != nil {
		if err = validate(current, proposed); err != nil {
			return err
		}
	}
	if err = s.store.Replace(proposed); err != nil {
		return err
	}
	if notify != nil {
		notify(s.store.Get())
	}
	return nil
}

// DisconnectIntegration removes every matching selection, persists, then
// removes its credential and publishes. Credential cleanup is best effort in
// Rust; afterCommit must not reenter this settings owner.
func (s *PartialSettingsOwner) DisconnectIntegration(id string, validate func(current, proposed []byte) error, afterCommit func(), notify func([]byte)) error {
	if s == nil || s.store == nil {
		return errors.New("settings owner is not initialized")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	current := s.store.Get()
	var doc map[string]json.RawMessage
	if json.Unmarshal(current, &doc) != nil || doc == nil {
		return invalidSettings()
	}
	items, err := decodeIntegrationSettings(doc["integrations"])
	if err != nil {
		return err
	}
	filtered := make([]IntegrationSetting, 0, len(items))
	for _, item := range items {
		if item.ID != id {
			filtered = append(filtered, item)
		}
	}
	if len(filtered) > 0 {
		doc["integrations"] = settingsRaw(filtered)
	} else {
		delete(doc, "integrations")
	}
	proposed, err := json.Marshal(doc)
	if err != nil {
		return invalidSettings()
	}
	if validate != nil {
		if err = validate(current, proposed); err != nil {
			return err
		}
	}
	if err = s.store.Replace(proposed); err != nil {
		return err
	}
	if afterCommit != nil {
		afterCommit()
	}
	if notify != nil {
		notify(s.store.Get())
	}
	return nil
}
