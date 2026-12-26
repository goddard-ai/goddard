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

// ValidateStableRuntimeLaunch is used by hosts without MCP launch support.
func ValidateStableRuntimeLaunch(snapshot []byte, provider string) error {
	_, err := StableRuntimeMCPServers(snapshot, provider, false)
	return err
}

// StableRuntimeMCPServers selects daemon-owned stdio configuration for the
// Codex launch. Providers and transports that still need delivery fail closed.
func StableRuntimeMCPServers(snapshot []byte, provider string, codexStdio bool) ([]storage.CodexStdioServer, error) {
	var settings *struct {
		Enabled      bool                         `json:"integrations_enabled"`
		Integrations []storage.IntegrationSetting `json:"integrations"`
		Servers      []storage.MCPServerSetting   `json:"mcp_servers"`
	}
	if json.Unmarshal(snapshot, &settings) != nil || settings == nil {
		return nil, errors.New("invalid integration settings")
	}
	if !settings.Enabled {
		return nil, nil
	}
	needsDelivery := func(providers []string) bool {
		return slices.Contains(providers, provider) || (provider == "openCode" && slices.Contains(providers, "openCode2"))
	}
	for _, item := range settings.Integrations {
		if needsDelivery(item.Providers) {
			return nil, errors.New("stable runtime integration delivery is not yet supported")
		}
	}
	var selected []storage.CodexStdioServer
	for _, server := range settings.Servers {
		if !needsDelivery(server.Providers) {
			continue
		}
		if provider != "codex" || !codexStdio || server.Transport != "stdio" {
			return nil, errors.New("stable runtime integration delivery is not yet supported")
		}
		if server.ID == "" || server.Command == nil || *server.Command == "" {
			return nil, errors.New("invalid stdio integration settings")
		}
		selected = append(selected, storage.CodexStdioServer{ID: server.ID, Command: *server.Command, Args: server.Args, Env: server.Env})
	}
	return selected, nil
}
