package main

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"path/filepath"
	"slices"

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
// is read or written; provider launch delivery remains unported.
func syncFixtureProviderFiles(home string, snapshot []byte, address, token string, capabilities *integrations.Capabilities) error {
	providers := []string{"claude", "copilot", "cursor", "amp", "droid", "devin", "kimi", "fx", "antigravity", "ohMyPi", "muse", "grok"}
	var failures []error
	for _, provider := range providers {
		entries, err := integrations.ProviderFileEntries(snapshot, provider, address, token, capabilities.Supports(provider))
		if err != nil {
			failures = append(failures, err)
			continue
		}
		if provider == "grok" {
			err = integrations.SyncGrokProviderConfig(filepath.Join(home, ".grok", "config.toml"), entries)
		} else {
			path, keys, ok := integrations.ProviderJSONTarget(home, provider)
			if !ok {
				return errors.New("unknown fixture provider target")
			}
			err = integrations.SyncJSONProviderConfig(path, keys, entries)
		}
		if err != nil {
			failures = append(failures, err)
		}
	}
	return errors.Join(failures...)
}

// Only non-ACP JSON file providers are currently delivered by this fixture.
// Inspect both snapshots so removing an unsupported server is fenced as well.
func validateFixtureMCPUpdate(current, proposed []byte) error {
	supported := []string{"claude", "copilot", "amp", "antigravity", "ohMyPi", "muse"}
	for _, snapshot := range [][]byte{current, proposed} {
		var settings struct {
			Servers []storage.MCPServerSetting `json:"mcp_servers"`
		}
		if json.Unmarshal(snapshot, &settings) != nil {
			return errors.New("invalid settings document")
		}
		for _, server := range settings.Servers {
			for _, provider := range server.Providers {
				if !slices.Contains(supported, provider) {
					return errors.New("fixture does not support requested settings effects")
				}
			}
		}
	}
	return nil
}

func validateFixtureIntegrationProviders(id string, current, proposed []byte) error {
	supported := []string{"claude", "copilot", "amp", "antigravity", "ohMyPi", "muse"}
	for _, snapshot := range [][]byte{current, proposed} {
		var settings struct {
			Integrations []storage.IntegrationSetting `json:"integrations"`
		}
		if json.Unmarshal(snapshot, &settings) != nil {
			return errors.New("invalid settings document")
		}
		for _, item := range settings.Integrations {
			if item.ID == id {
				for _, provider := range item.Providers {
					if !slices.Contains(supported, provider) {
						return errors.New("fixture does not support requested settings effects")
					}
				}
				break
			}
		}
	}
	return nil
}

func validateFixtureIntegrationDisconnect(id string, current, proposed []byte) error {
	supported := []string{"claude", "copilot", "amp", "antigravity", "ohMyPi", "muse"}
	var settings struct {
		Integrations []storage.IntegrationSetting `json:"integrations"`
	}
	if json.Unmarshal(current, &settings) != nil {
		return errors.New("invalid settings document")
	}
	for _, item := range settings.Integrations {
		if item.ID == id {
			for _, provider := range item.Providers {
				if !slices.Contains(supported, provider) {
					return errors.New("fixture does not support requested settings effects")
				}
			}
		}
	}
	return nil
}
