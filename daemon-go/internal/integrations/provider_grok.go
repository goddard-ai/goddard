package integrations

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"strings"

	"github.com/pelletier/go-toml/v2"
)

// SyncGrokProviderConfig updates managed MCP servers in an explicitly owned
// Grok configuration. Callers must serialize writes with other owners.
func SyncGrokProviderConfig(path string, entries map[string]json.RawMessage) error {
	raw, err := os.ReadFile(path)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return fmt.Errorf("read provider config: %w", err)
	}
	missing := errors.Is(err, os.ErrNotExist)
	root := map[string]any{}
	if len(bytes.TrimSpace(raw)) > 0 {
		if err := toml.Unmarshal(raw, &root); err != nil {
			return errors.New("provider config is not valid TOML")
		}
	}
	servers := map[string]any{}
	if existing, ok := root["mcp_servers"]; ok {
		var valid bool
		servers, valid = existing.(map[string]any)
		if !valid {
			return errors.New("provider config section is not a table")
		}
	}
	managed := false
	for name := range servers {
		if strings.HasPrefix(name, "goddard_") {
			delete(servers, name)
			managed = true
		}
	}
	if len(entries) == 0 && !managed {
		return nil
	}
	for name, raw := range entries {
		if !strings.HasPrefix(name, "goddard_") {
			return errors.New("invalid managed provider entry")
		}
		var entry struct {
			Command *string           `json:"command"`
			Args    []string          `json:"args"`
			Env     map[string]string `json:"env"`
			URL     *string           `json:"url"`
			Headers map[string]string `json:"headers"`
		}
		if json.Unmarshal(raw, &entry) != nil {
			return errors.New("invalid managed provider entry")
		}
		table := map[string]any{"enabled": true}
		if entry.Command != nil {
			table["command"] = *entry.Command
			if entry.Args != nil {
				table["args"] = entry.Args
			}
			if entry.Env != nil {
				table["env"] = entry.Env
			}
		} else {
			if entry.URL == nil {
				return errors.New("invalid managed provider entry")
			}
			token := strings.TrimPrefix(entry.Headers["Authorization"], "Bearer ")
			if !strings.HasPrefix(entry.Headers["Authorization"], "Bearer ") {
				token = ""
			}
			table["url"] = *entry.URL
			table["http_headers"] = map[string]any{"Authorization": "Bearer " + token}
		}
		servers[name] = table
	}
	root["mcp_servers"] = servers
	encoded, err := toml.Marshal(root)
	if err != nil {
		return errors.New("invalid provider configuration")
	}
	return replaceProviderConfig(path, raw, missing, encoded)
}
