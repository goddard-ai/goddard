package storage

import "encoding/json"

// IntegrationSetting is the persisted selection and reported authentication
// state. Credentials are managed separately by the integration service.
type IntegrationSetting struct {
	ID        string   `json:"id"`
	VariantID string   `json:"variantId"`
	Providers []string `json:"providers,omitempty"`
	Auth      string   `json:"auth"`
}

// ReadIntegrationSettings decodes selections from a settings snapshot without
// interpreting unrelated preferences or accessing credentials.
func ReadIntegrationSettings(snapshot []byte) ([]IntegrationSetting, error) {
	var document *struct {
		Integrations json.RawMessage `json:"integrations"`
	}
	if json.Unmarshal(snapshot, &document) != nil || document == nil {
		return nil, invalidSettings()
	}
	return decodeIntegrationSettings(document.Integrations)
}

func decodeIntegrationSettings(raw json.RawMessage) ([]IntegrationSetting, error) {
	if len(raw) == 0 {
		return nil, nil
	}
	var entries []json.RawMessage
	if json.Unmarshal(raw, &entries) != nil || entries == nil {
		return nil, invalidSettings()
	}
	result := make([]IntegrationSetting, 0, len(entries))
	for _, entry := range entries {
		fields, err := strictFields(entry, "id", "variantId", "providers", "auth")
		if err != nil {
			return nil, invalidSettings()
		}
		var item IntegrationSetting
		if item.ID, err = requiredAutoPromptString(fields["id"]); err != nil {
			return nil, invalidSettings()
		}
		if item.VariantID, err = requiredAutoPromptString(fields["variantId"]); err != nil {
			return nil, invalidSettings()
		}
		item.Auth = "needsAuth"
		if auth, exists := fields["auth"]; exists {
			if item.Auth, err = requiredAutoPromptString(auth); err != nil {
				return nil, invalidSettings()
			}
			if item.Auth != "needsAuth" && item.Auth != "ready" && item.Auth != "connected" {
				return nil, invalidSettings()
			}
		}
		if rawProviders, exists := fields["providers"]; exists {
			var providers []json.RawMessage
			if json.Unmarshal(rawProviders, &providers) != nil || providers == nil {
				return nil, invalidSettings()
			}
			for _, value := range providers {
				name, err := requiredAutoPromptString(value)
				if err != nil {
					return nil, invalidSettings()
				}
				provider, ok := canonicalProvider(name)
				if !ok {
					return nil, invalidSettings()
				}
				item.Providers = append(item.Providers, provider)
			}
		}
		result = append(result, item)
	}
	return result, nil
}

// SaveIntegrationProxyEndpoint commits the private loopback endpoint rendezvous.
func SaveIntegrationProxyEndpoint(path string, raw []byte) error {
	return writeSettingsAtomic(path, raw)
}
