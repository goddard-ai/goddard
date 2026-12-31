package integrations

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"reflect"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// SettingsResolver resolves against the latest settings. A configured catalog
// entry takes precedence over a user server with the same ID, even when the
// catalog entry cannot be resolved.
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
	_, err := StableRuntimeMCPServers(snapshot, provider, false, "", "")
	return err
}

// StableRuntimeMCPServers selects daemon-owned MCP configuration for the
// provider launch. Providers and transports that still need delivery fail closed.
func StableRuntimeMCPServers(snapshot []byte, provider string, stdio bool, proxyAddress, proxyToken string) (storage.MCPLaunch, error) {
	return selectMCPServers(snapshot, provider, stdio, provider == "codex", proxyAddress, proxyToken)
}

func selectMCPServers(snapshot []byte, provider string, stdio, httpEnabled bool, proxyAddress, proxyToken string) (storage.MCPLaunch, error) {
	var selected storage.MCPLaunch
	var settings *enabledMCPSettings
	if json.Unmarshal(snapshot, &settings) != nil || settings == nil {
		return storage.MCPLaunch{}, errors.New("invalid integration settings")
	}
	if !settings.Enabled {
		return storage.MCPLaunch{}, nil
	}
	needsDelivery := func(providers []string) bool {
		return slices.Contains(providers, provider) || (provider == "openCode" && slices.Contains(providers, "openCode2"))
	}
	addHTTP := func(id string) error {
		if !httpEnabled || proxyAddress == "" || proxyToken == "" {
			return errors.New("stable runtime integration delivery is not yet supported")
		}
		if id == "" || strings.IndexFunc(id, func(r rune) bool {
			return !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '-' || r == '_')
		}) >= 0 {
			return errors.New("invalid HTTP integration identifier")
		}
		if selected.HTTP == nil {
			selected.HTTP = make(map[string]string)
			selected.ProxyToken = proxyToken
		}
		selected.HTTP[id] = "http://" + proxyAddress + "/mcp/" + id
		return nil
	}
	for _, item := range settings.Integrations {
		if needsDelivery(item.Providers) {
			if err := addHTTP(item.ID); err != nil {
				return storage.MCPLaunch{}, err
			}
		}
	}
	for _, server := range settings.Servers {
		if !needsDelivery(server.Providers) {
			continue
		}
		if server.Transport == "http" {
			if err := addHTTP(server.ID); err != nil {
				return storage.MCPLaunch{}, err
			}
			continue
		}
		if !stdio || (provider != "codex" && provider != "deepSeek" && provider != "goose" && !slices.Contains(acpProviders, provider)) || server.Transport != "stdio" {
			return storage.MCPLaunch{}, errors.New("stable runtime integration delivery is not yet supported")
		}
		if server.ID == "" || server.Command == nil || *server.Command == "" {
			return storage.MCPLaunch{}, errors.New("invalid stdio integration settings")
		}
		selected.Stdio = append(selected.Stdio, storage.MCPStdioServer{ID: server.ID, Command: *server.Command, Args: server.Args, Env: server.Env})
	}
	return selected, nil
}

// ValidateStableMCPUpdate permits changing launch-time Codex configuration
// while preserving the effective settings of providers with unported delivery.
func ValidateStableMCPUpdate(current, proposed []byte, codexStdio bool, proxyAddress, proxyToken string) error {
	return validateStableMCPUpdate(current, proposed, codexStdio, proxyAddress, proxyToken, nil)
}

func validateStableMCPUpdate(current, proposed []byte, codexStdio bool, proxyAddress, proxyToken string, files *FileDelivery) error {
	oldOther, err := otherProviderMCPSettings(current, files)
	if err != nil {
		return err
	}
	newOther, err := otherProviderMCPSettings(proposed, files)
	if err != nil {
		return err
	}
	if !reflect.DeepEqual(oldOther, newOther) {
		return errors.New("MCP settings change requires provider delivery that is unavailable")
	}
	_, err = StableRuntimeMCPServers(proposed, "codex", codexStdio, proxyAddress, proxyToken)
	return err
}

type enabledMCPSettings struct {
	Enabled      bool                         `json:"integrations_enabled"`
	Integrations []storage.IntegrationSetting `json:"integrations"`
	Servers      []storage.MCPServerSetting   `json:"mcp_servers"`
}

func otherProviderMCPSettings(snapshot []byte, files *FileDelivery) (enabledMCPSettings, error) {
	var settings enabledMCPSettings
	if err := json.Unmarshal(snapshot, &settings); err != nil {
		return enabledMCPSettings{}, err
	}
	var configured enabledMCPSettings
	if !settings.Enabled {
		return configured, nil
	}
	// Goose negotiates both transports in-session and has no file fallback.
	supported := func(id string) bool {
		return id == "codex" || files.Handles(id) || files.SupportsBridge(id) || (id == "goose" && files.SupportsStdio(id) && files.HTTP != nil)
	}
	for _, server := range settings.Servers {
		server.Providers = slices.DeleteFunc(server.Providers, func(id string) bool {
			return supported(id) || (server.Transport == "stdio" && files.SupportsStdio(id))
		})
		if len(server.Providers) != 0 {
			configured.Servers = append(configured.Servers, server)
		}
	}
	for _, integration := range settings.Integrations {
		integration.Providers = slices.DeleteFunc(integration.Providers, supported)
		if len(integration.Providers) != 0 {
			configured.Integrations = append(configured.Integrations, integration)
		}
	}
	return configured, nil
}
