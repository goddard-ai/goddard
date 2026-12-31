package storage

import (
	"encoding/json"

	"github.com/goddard-ai/goddard/daemon-go/internal/subagents"
)

// A non-nil empty map enables the built-in roster with provider defaults.
func SubagentChoices(raw []byte, provider string) (subagents.Choices, error) {
	fields, err := strictFields(raw, "subagents_enabled", "provider_route_classes", "route_classes")
	if err != nil {
		return nil, err
	}
	var enabled bool
	if v := fields["subagents_enabled"]; v != nil && json.Unmarshal(v, &enabled) != nil {
		return nil, invalidSettings()
	}
	if !enabled {
		return nil, nil
	}
	byProvider, err := decodeProviderRouteSettings(fields["provider_route_classes"])
	if err != nil {
		return nil, err
	}
	global, err := DecodeRouteClassSettings(fields["route_classes"])
	if err != nil {
		return nil, err
	}
	result := subagents.Choices{}
	for class, name := range map[string]string{"easy": "goddard-fast", "medium": "goddard-default", "hard": "goddard-heavy"} {
		target, ok := byProvider[provider][class]
		if !ok {
			target, ok = global[class]
			if !ok || target.Provider != provider {
				continue
			}
		}
		result[name] = subagents.Target{Model: target.Model, Effort: target.Effort}
	}
	return result, nil
}
