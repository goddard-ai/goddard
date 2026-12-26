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
	s.mu.Lock()
	defer s.mu.Unlock()
	current := s.store.Get()
	proposed, err := updateIntegrationProviders(current, id, rawProviders)
	if err != nil {
		return err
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

func updateIntegrationProviders(current []byte, id string, rawProviders json.RawMessage) ([]byte, error) {
	providers, err := decodeIntegrationProviders(rawProviders)
	if err != nil {
		return nil, err
	}
	var doc map[string]json.RawMessage
	if json.Unmarshal(current, &doc) != nil || doc == nil {
		return nil, invalidSettings()
	}
	items, err := decodeIntegrationSettings(doc["integrations"])
	if err != nil {
		return nil, err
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
		return nil, invalidSettings()
	}
	return proposed, nil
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
	proposed, err := removeIntegration(current, id)
	if err != nil {
		return err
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

func removeIntegration(current []byte, id string) ([]byte, error) {
	var doc map[string]json.RawMessage
	if json.Unmarshal(current, &doc) != nil || doc == nil {
		return nil, invalidSettings()
	}
	items, err := decodeIntegrationSettings(doc["integrations"])
	if err != nil {
		return nil, err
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
		return nil, invalidSettings()
	}
	return proposed, nil
}

func decodeIntegrationProviders(raw json.RawMessage) ([]string, error) {
	if !wirejson.ValidSurrogates(raw) {
		return nil, invalidSettings()
	}
	var values []json.RawMessage
	if json.Unmarshal(raw, &values) != nil || values == nil {
		return nil, invalidSettings()
	}
	result := make([]string, 0, len(values))
	for _, value := range values {
		name, err := requiredAutoPromptString(value)
		if err != nil {
			return nil, invalidSettings()
		}
		provider, ok := canonicalProvider(name)
		if !ok {
			return nil, invalidSettings()
		}
		result = append(result, provider)
	}
	return result, nil
}

// ConnectIntegration replaces all matching selections after validation. It
// stores the credential before settings, matching Rust; a later file-write
// failure can leave the credential stored without publishing new settings.
func (s *PartialSettingsOwner) ConnectIntegration(id, variant string, rawProviders json.RawMessage, validate func(current, proposed []byte) error, storeCredential func() error, notify func([]byte)) error {
	if storeCredential == nil {
		return errors.New("integration credential store is unavailable")
	}
	return s.connectIntegration(id, variant, "connected", rawProviders, validate, storeCredential, notify)
}

// ConnectOAuthIntegration publishes the pending selection before background authorization.
func (s *PartialSettingsOwner) ConnectOAuthIntegration(id, variant string, rawProviders json.RawMessage, validate func(current, proposed []byte) error, notify func([]byte)) error {
	return s.connectIntegration(id, variant, "needsAuth", rawProviders, validate, nil, notify)
}

func (s *PartialSettingsOwner) connectIntegration(id, variant, auth string, rawProviders json.RawMessage, validate func(current, proposed []byte) error, storeCredential func() error, notify func([]byte)) error {
	if s == nil || s.store == nil {
		return errors.New("settings owner is not initialized")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	current := s.store.Get()
	proposed, err := connectIntegrationSettings(current, id, variant, auth, rawProviders)
	if err != nil {
		return err
	}
	if validate != nil {
		if err = validate(current, proposed); err != nil {
			return err
		}
	}
	if storeCredential != nil {
		if err = storeCredential(); err != nil {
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

func connectIntegrationSettings(current []byte, id, variant, auth string, rawProviders json.RawMessage) ([]byte, error) {
	providers, err := decodeIntegrationProviders(rawProviders)
	if err != nil {
		return nil, err
	}
	var doc map[string]json.RawMessage
	if json.Unmarshal(current, &doc) != nil || doc == nil {
		return nil, invalidSettings()
	}
	items, err := decodeIntegrationSettings(doc["integrations"])
	if err != nil {
		return nil, err
	}
	filtered := make([]IntegrationSetting, 0, len(items)+1)
	for _, item := range items {
		if item.ID != id {
			filtered = append(filtered, item)
		}
	}
	filtered = append(filtered, IntegrationSetting{ID: id, VariantID: variant, Providers: providers, Auth: auth})
	doc["integrations"] = settingsRaw(filtered)
	proposed, err := json.Marshal(doc)
	if err != nil {
		return nil, invalidSettings()
	}
	return proposed, nil
}

// CompleteIntegrationAuth persists the credential before marking the first
// matching setting connected, including when that setting no longer exists.
// A failed settings write can leave the credential stored, as in Rust.
func (s *PartialSettingsOwner) CompleteIntegrationAuth(id string, storeCredential func() error) error {
	if s == nil || s.store == nil || storeCredential == nil {
		return errors.New("settings owner is not initialized")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if err := storeCredential(); err != nil {
		return err
	}
	var doc map[string]json.RawMessage
	if json.Unmarshal(s.store.Get(), &doc) != nil || doc == nil {
		return invalidSettings()
	}
	items, err := decodeIntegrationSettings(doc["integrations"])
	if err != nil {
		return err
	}
	for i := range items {
		if items[i].ID == id {
			items[i].Auth = "connected"
			break
		}
	}
	if len(items) > 0 {
		doc["integrations"] = settingsRaw(items)
	} else {
		delete(doc, "integrations")
	}
	encoded, err := json.Marshal(doc)
	if err != nil {
		return invalidSettings()
	}
	return s.store.Replace(encoded)
}
