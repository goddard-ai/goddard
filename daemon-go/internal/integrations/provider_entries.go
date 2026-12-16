package integrations

import (
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"slices"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// ProviderJSONTarget uses an explicit home; callers must own the target and
// serialize writes with other configuration owners. Grok uses TOML instead.
func ProviderJSONTarget(home, provider string) (string, []string, bool) {
	var path string
	keys := []string{"mcpServers"}
	switch provider {
	case "claude":
		path = ".claude.json"
	case "copilot":
		path = ".copilot/mcp-config.json"
	case "cursor":
		path = ".cursor/mcp.json"
	case "amp":
		path = ".config/amp/settings.json"
		keys = []string{"amp", "mcpServers"}
	case "droid":
		path = ".factory/mcp.json"
	case "devin":
		path = ".config/devin/mcp_config.json"
	case "kimi":
		path = ".kimi/mcp.json"
	case "fx":
		path = ".fx/mcp.json"
		keys = []string{"mcp"}
	case "antigravity":
		path = ".gemini/config/mcp_config.json"
	case "ohMyPi":
		path = ".omp/agent/mcp.json"
	case "muse":
		path = ".muse/settings.json"
		keys = []string{"mcp_servers"}
	default:
		return "", nil, false
	}
	return filepath.Join(home, filepath.FromSlash(path)), keys, true
}

// ProviderFileEntries produces the Rust file-provider representation from an
// already normalized settings snapshot. HTTP credentials remain in the proxy;
// stdio environment variables are intentionally delivered to the provider.
func ProviderFileEntries(snapshot []byte, provider, proxyAddress, token string, httpCapable bool) (map[string]json.RawMessage, error) {
	var settings struct {
		Enabled      bool                         `json:"integrations_enabled"`
		Integrations []storage.IntegrationSetting `json:"integrations"`
		Servers      []storage.MCPServerSetting   `json:"mcp_servers"`
	}
	if json.Unmarshal(snapshot, &settings) != nil {
		return nil, errors.New("invalid integration settings")
	}
	entries := map[string]json.RawMessage{}
	if !settings.Enabled || httpCapable {
		return entries, nil
	}
	if proxyAddress == "" || token == "" {
		return nil, errors.New("integration proxy unavailable")
	}
	httpEntry := func(id string) error {
		endpoint := fmt.Sprintf("http://%s/mcp/%s", proxyAddress, id)
		headers := map[string]string{"Authorization": "Bearer " + token}
		entry := map[string]any{"url": endpoint, "headers": headers}
		switch provider {
		case "antigravity":
			delete(entry, "url")
			entry["serverUrl"] = endpoint
		case "kimi":
			entry["transport"] = "http"
		case "muse":
			entry["enabled"] = true
			entry["mode"] = "optional"
		default:
			entry["type"] = "http"
		}
		raw, err := json.Marshal(entry)
		if err != nil {
			return err
		}
		entries["goddard_"+id] = raw
		return nil
	}
	for _, item := range settings.Integrations {
		if slices.Contains(item.Providers, provider) {
			if err := httpEntry(item.ID); err != nil {
				return nil, err
			}
		}
	}
	acp := slices.Contains([]string{"cursor", "devin", "droid", "fx", "grok", "kimi"}, provider)
	for _, server := range settings.Servers {
		if !slices.Contains(server.Providers, provider) {
			continue
		}
		switch server.Transport {
		case "http":
			if err := httpEntry(server.ID); err != nil {
				return nil, err
			}
		case "stdio":
			if acp {
				continue
			}
			if server.Command == nil {
				return nil, errors.New("invalid stdio server")
			}
			args := server.Args
			if args == nil {
				args = []string{}
			}
			env := server.Env
			if env == nil {
				env = map[string]string{}
			}
			raw, err := json.Marshal(map[string]any{"command": *server.Command, "args": args, "env": env})
			if err != nil {
				return nil, err
			}
			entries["goddard_"+server.ID] = raw
		default:
			return nil, errors.New("invalid integration transport")
		}
	}
	return entries, nil
}
