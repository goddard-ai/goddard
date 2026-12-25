package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
)

// PartialDaemonSettingsCodec ports scalar, inference, eval, routing, custom command, computer-app grant, MCP server, integration and auto-prompt settings. It
// refuses nonempty sections whose schemas are not yet ported. It must not be
// wired as the production settings codec until those sections are supported.
type PartialDaemonSettingsCodec struct{ Development bool }

var daemonSettingsBooleans = map[string]bool{
	"computer_use_enabled": false, "agent_tools_enabled": false, "agent_settings_enabled": true,
	"counsel_experiment_enabled": false, "boss_rotation_disabled": false, "sandbox_default_enabled": false, "keep_awake": false,
}
var daemonSettingsExperiments = []string{"computer_use_experiment_enabled", "subagents_enabled", "boss_experiment_enabled", "composer_drafts_experiment_enabled", "integrations_enabled", "sandbox_experiment_enabled", "wireframes_experiment_enabled"}
var daemonLegacyAppKeys = []string{"analytics_enabled", "favorite_models", "theme", "language", "sidebar_transparency", "sidebar_transparency_amount", "project_map_enabled", "boss_rotation_enabled", "boss_rotation_cache_ttl_secs"}

func settingsRaw(v any) json.RawMessage { b, _ := json.Marshal(v); return b }
func isSettingsNull(v []byte) bool      { return bytes.Equal(bytes.TrimSpace(v), []byte("null")) }
func invalidSettings() error            { return errors.New("invalid settings document") }

// DefaultDocument represents DaemonSettings::default(); decoding an existing
// empty object differs for qa_branch because that field has its own default.
func (c PartialDaemonSettingsCodec) DefaultDocument() []byte {
	doc, _, _ := c.Decode([]byte(`{"qa_branch":"dev"}`))
	return doc
}

func (c PartialDaemonSettingsCodec) Decode(raw []byte) ([]byte, bool, error) {
	return c.decode(raw, false)
}

func daemonSettingsFieldNames() []string {
	names := []string{"integrations", "mcp_servers", "computer_use_allowed_apps", "custom_commands", "route_classes", "provider_route_classes", "inference", "disabled_providers", "provider_binary_overrides", "title_models", "eval", "auto_prompts", "boss_rotation_context_threshold", "employee_chat_search_days", "runtime_idle_timeout_secs", "agent_memory_limit_mb", "qa_branch", "integrations_proxy_token"}
	for name := range daemonSettingsBooleans {
		names = append(names, name)
	}
	return append(names, daemonSettingsExperiments...)
}

// PublicDocument projects the supported settings fields without exposing
// daemon-only credentials or forwarding unknown keys from disk.
func (c PartialDaemonSettingsCodec) PublicDocument(raw []byte) (json.RawMessage, error) {
	settings, _, err := c.Decode(raw)
	if err != nil {
		return nil, err
	}
	var decoded map[string]json.RawMessage
	if err := json.Unmarshal(settings, &decoded); err != nil {
		return nil, err
	}
	public := make(map[string]json.RawMessage)
	for _, name := range daemonSettingsFieldNames() {
		if value, exists := decoded[name]; exists && name != "integrations_proxy_token" {
			public[name] = value
		}
	}
	return json.Marshal(public)
}

func (c PartialDaemonSettingsCodec) decode(raw []byte, allowStaged bool) ([]byte, bool, error) {
	if !wirejson.ValidSurrogates(raw) {
		return nil, false, invalidSettings()
	}
	fields, err := strictFields(raw, daemonSettingsFieldNames()...)
	if err != nil {
		return nil, false, invalidSettings()
	}
	var doc map[string]json.RawMessage
	if json.Unmarshal(raw, &doc) != nil || doc == nil {
		return nil, false, invalidSettings()
	}
	changed := false
	if _, ok := doc["project_map_enabled"]; ok {
		changed = true
	}
	for _, key := range daemonLegacyAppKeys {
		delete(doc, key)
	}
	for key, def := range daemonSettingsBooleans {
		value := def
		if v, ok := fields[key]; ok {
			var parsed *bool
			if json.Unmarshal(v, &parsed) != nil || parsed == nil {
				return nil, false, invalidSettings()
			}
			value = *parsed
		}
		doc[key] = settingsRaw(value)
	}
	for _, key := range daemonSettingsExperiments {
		value := c.Development
		if v, ok := fields[key]; ok {
			var parsed *bool
			if json.Unmarshal(v, &parsed) != nil || parsed == nil {
				return nil, false, invalidSettings()
			}
			value = *parsed
		}
		doc[key] = settingsRaw(value)
	}
	integrations, err := decodeIntegrationSettings(fields["integrations"])
	if err != nil {
		return nil, false, err
	}
	if len(integrations) > 0 {
		doc["integrations"] = settingsRaw(integrations)
	} else {
		delete(doc, "integrations")
	}
	servers, err := decodeMCPServerSettings(fields["mcp_servers"])
	if err != nil {
		return nil, false, err
	}
	if len(servers) > 0 {
		doc["mcp_servers"] = settingsRaw(servers)
	} else {
		delete(doc, "mcp_servers")
	}
	grants, err := decodeComputerAppGrants(fields["computer_use_allowed_apps"])
	if err != nil {
		return nil, false, err
	}
	doc["computer_use_allowed_apps"] = settingsRaw(grants)
	commands, err := decodeCustomCommandSettings(fields["custom_commands"])
	if err != nil {
		return nil, false, err
	}
	if len(commands) > 0 {
		doc["custom_commands"] = settingsRaw(commands)
	} else {
		delete(doc, "custom_commands")
	}
	classes, err := decodeRouteClassSettings(fields["route_classes"])
	if err != nil {
		return nil, false, err
	}
	if len(classes) > 0 {
		doc["route_classes"] = settingsRaw(classes)
	} else {
		delete(doc, "route_classes")
	}
	providerClasses, err := decodeProviderRouteSettings(fields["provider_route_classes"])
	if err != nil {
		return nil, false, err
	}
	if len(providerClasses) > 0 {
		doc["provider_route_classes"] = settingsRaw(providerClasses)
	} else {
		delete(doc, "provider_route_classes")
	}

	inference, eval, staged, err := decodeInferenceSettings(fields["inference"], fields["eval"])
	if err != nil {
		return nil, false, err
	}
	if staged && !allowStaged {
		return nil, false, ErrSettingsUnsupported
	}
	if len(inference) > 0 {
		doc["inference"] = settingsRaw(inference)
	} else {
		delete(doc, "inference")
	}
	if eval != nil {
		doc["eval"] = settingsRaw(eval)
	} else {
		delete(doc, "eval")
	}
	for _, key := range []string{"provider_binary_overrides", "title_models"} {
		if v, ok := fields[key]; ok {
			var entries map[string]json.RawMessage
			if json.Unmarshal(v, &entries) != nil || entries == nil {
				return nil, false, invalidSettings()
			}
			normalized := make(map[string]string, len(entries))
			for name, rawValue := range entries {
				provider, ok := canonicalProvider(name)
				if !ok {
					return nil, false, invalidSettings()
				}
				if _, duplicate := normalized[provider]; duplicate {
					return nil, false, ErrSettingsUnsupported
				}
				var value *string
				if json.Unmarshal(rawValue, &value) != nil || value == nil {
					return nil, false, invalidSettings()
				}
				normalized[provider] = *value
			}
			if len(normalized) > 0 {
				doc[key] = settingsRaw(normalized)
			} else {
				delete(doc, key)
			}
		} else {
			delete(doc, key)
		}
	}
	providers := []string{}
	if v, ok := fields["disabled_providers"]; ok {
		var values []json.RawMessage
		if json.Unmarshal(v, &values) != nil || values == nil {
			return nil, false, invalidSettings()
		}
		for _, item := range values {
			var name *string
			if json.Unmarshal(item, &name) != nil || name == nil {
				return nil, false, invalidSettings()
			}
			normalized, ok := canonicalProvider(*name)
			if !ok {
				return nil, false, invalidSettings()
			}
			providers = append(providers, normalized)
		}
	}
	doc["disabled_providers"] = settingsRaw(providers)
	rules, err := DecodeAutoPromptRules(fields["auto_prompts"])
	if err != nil {
		return nil, false, invalidSettings()
	}
	doc["auto_prompts"] = settingsRaw(rules)
	threshold := 0.75
	if v, ok := fields["boss_rotation_context_threshold"]; ok {
		if isSettingsNull(v) || json.Unmarshal(v, &threshold) != nil || math.IsNaN(threshold) || math.IsInf(threshold, 0) {
			return nil, false, invalidSettings()
		}
	}
	doc["boss_rotation_context_threshold"] = settingsRaw(threshold)
	days := uint32(3)
	if v, ok := fields["employee_chat_search_days"]; ok {
		if isSettingsNull(v) || json.Unmarshal(v, &days) != nil {
			return nil, false, invalidSettings()
		}
	}
	doc["employee_chat_search_days"] = settingsRaw(days)
	for _, key := range []string{"runtime_idle_timeout_secs", "agent_memory_limit_mb"} {
		if v, ok := fields[key]; ok && !isSettingsNull(v) {
			var value uint64
			if json.Unmarshal(v, &value) != nil {
				return nil, false, invalidSettings()
			}
			doc[key] = settingsRaw(value)
		} else {
			delete(doc, key)
		}
	}
	branch := ""
	if v, ok := fields["qa_branch"]; ok {
		var value *string
		if json.Unmarshal(v, &value) != nil || value == nil {
			return nil, false, invalidSettings()
		}
		branch = *value
	}
	doc["qa_branch"] = settingsRaw(branch)
	token := ""
	if v, ok := fields["integrations_proxy_token"]; ok {
		var value *string
		if json.Unmarshal(v, &value) != nil || value == nil {
			return nil, false, invalidSettings()
		}
		token = *value
	}
	if token == "" {
		delete(doc, "integrations_proxy_token")
	} else {
		doc["integrations_proxy_token"] = settingsRaw(token)
	}
	normalized, err := json.Marshal(doc)
	if err != nil {
		return nil, false, invalidSettings()
	}
	return normalized, changed, nil
}

func (PartialDaemonSettingsCodec) MigrateOnOpen(raw []byte) ([]byte, bool, error) {
	return RefreshAutoPromptSettingsOnOpen(raw)
}
