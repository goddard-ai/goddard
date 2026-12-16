package integrations

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"slices"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// SettingsResolver resolves against the latest settings. Catalog resolution is
// injected because OAuth credentials and catalog ownership are not ported yet.
// A configured catalog entry takes precedence over a user server with the same
// ID, even when the catalog entry cannot be resolved.
func SettingsResolver(snapshot func() []byte, catalog func(context.Context, storage.IntegrationSetting) (*Upstream, error)) func(context.Context, string) (*Upstream, error) {
	return func(ctx context.Context, id string) (*Upstream, error) {
		if snapshot == nil {
			return nil, errors.New("integration settings unavailable")
		}
		var settings struct {
			Integrations []storage.IntegrationSetting `json:"integrations"`
			Servers      []storage.MCPServerSetting   `json:"mcp_servers"`
		}
		if json.Unmarshal(snapshot(), &settings) != nil {
			return nil, errors.New("invalid integration settings")
		}
		for _, item := range settings.Integrations {
			if item.ID == id {
				if catalog == nil {
					return nil, errors.New("integration catalog unavailable")
				}
				return catalog(ctx, item)
			}
		}
		for _, server := range settings.Servers {
			if server.ID != id {
				continue
			}
			if server.Transport != "http" || server.URL == nil {
				return nil, nil
			}
			headers := make(http.Header, len(server.Headers))
			for name, value := range server.Headers {
				headers.Add(name, value)
			}
			return &Upstream{URL: *server.URL, Headers: headers}, nil
		}
		return nil, nil
	}
}

// ValidateStableRuntimeLaunch fences a provider whose enabled integration
// settings require MCP delivery. The current stable adapters reject MCP launch
// fields, so admission or reattachment cannot yet preserve those settings.
func ValidateStableRuntimeLaunch(snapshot []byte, provider string) error {
	var settings *struct {
		Enabled      bool                         `json:"integrations_enabled"`
		Integrations []storage.IntegrationSetting `json:"integrations"`
		Servers      []storage.MCPServerSetting   `json:"mcp_servers"`
	}
	if json.Unmarshal(snapshot, &settings) != nil || settings == nil {
		return errors.New("invalid integration settings")
	}
	if !settings.Enabled {
		return nil
	}
	for _, item := range settings.Integrations {
		if slices.Contains(item.Providers, provider) {
			return errors.New("stable runtime integration delivery is not yet supported")
		}
	}
	for _, server := range settings.Servers {
		if slices.Contains(server.Providers, provider) {
			return errors.New("stable runtime integration delivery is not yet supported")
		}
	}
	return nil
}
