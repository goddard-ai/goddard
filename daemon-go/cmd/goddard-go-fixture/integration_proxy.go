package main

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// Called before any settings RPC can run; the persisted install token stays
// private to the settings document and is never written to readiness output.
func fixtureProxyToken(ctx context.Context, owner *storage.PartialSettingsOwner) (string, error) {
	if owner == nil {
		return "", errors.New("settings owner is unavailable")
	}
	var doc map[string]json.RawMessage
	if json.Unmarshal(owner.Get(), &doc) != nil || doc == nil {
		return "", errors.New("invalid settings document")
	}
	var token string
	if raw := doc["integrations_proxy_token"]; len(raw) > 0 && json.Unmarshal(raw, &token) != nil {
		return "", errors.New("invalid proxy token")
	}
	if token != "" {
		return token, nil
	}
	var random [32]byte
	if _, err := rand.Read(random[:]); err != nil {
		return "", err
	}
	token = "gmi" + hex.EncodeToString(random[:])
	raw, err := json.Marshal(token)
	if err != nil {
		return "", err
	}
	doc["integrations_proxy_token"] = raw
	encoded, err := json.Marshal(doc)
	if err != nil {
		return "", err
	}
	if err = owner.Replace(ctx, encoded, nil); err != nil {
		return "", err
	}
	return token, nil
}

// The home is freshly created inside a marked fixture. No real provider home
// is read or written; Grok's TOML and provider launch delivery remain unported.
func syncFixtureProviderFiles(home string, snapshot []byte, address, token string, capabilities *integrations.Capabilities) error {
	providers := []string{"claude", "copilot", "cursor", "amp", "droid", "devin", "kimi", "fx", "antigravity", "ohMyPi", "muse"}
	for _, provider := range providers {
		path, keys, ok := integrations.ProviderJSONTarget(home, provider)
		if !ok {
			return errors.New("unknown fixture provider target")
		}
		entries, err := integrations.ProviderFileEntries(snapshot, provider, address, token, capabilities.Supports(provider))
		if err != nil {
			return err
		}
		if err = integrations.SyncJSONProviderConfig(path, keys, entries); err != nil {
			return err
		}
	}
	return nil
}
