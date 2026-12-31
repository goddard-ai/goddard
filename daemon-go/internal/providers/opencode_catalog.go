package providers

import (
	"bytes"
	"encoding/json"
	"strings"
)

type openCodeModel struct {
	ID           *string         `json:"id"`
	ModelID      *string         `json:"modelID"`
	ProviderID   *string         `json:"providerID"`
	Name         *string         `json:"name"`
	Family       *string         `json:"family"`
	Capabilities json.RawMessage `json:"capabilities"`
	Variants     json.RawMessage `json:"variants"`
	Status       *string         `json:"status"`
	Enabled      *bool           `json:"enabled"`
	Limit        *struct {
		Context *int64 `json:"context"`
		Output  *int64 `json:"output"`
		Input   *int64 `json:"input"`
	} `json:"limit"`
}

// ParseOpenCodeModels uses the service's typed catalogue contract: an invalid
// entry rejects the entire response, so a partial list cannot replace cache.
func ParseOpenCodeModels(raw []byte, tr Translate) ([]Model, bool) {
	if !ValidCatalogJSON(raw) {
		return nil, false
	}
	if tr == nil {
		tr = func(s string) string { return s }
	}
	var root map[string]json.RawMessage
	if json.Unmarshal(raw, &root) != nil {
		return nil, false
	}
	var entries []json.RawMessage
	if json.Unmarshal(root["data"], &entries) != nil || bytes.Equal(bytes.TrimSpace(root["data"]), []byte("null")) {
		return nil, false
	}
	var result []Model
	for _, rawEntry := range entries {
		var entry openCodeModel
		if json.Unmarshal(rawEntry, &entry) != nil || entry.ID == nil || entry.ModelID == nil || entry.ProviderID == nil || entry.Name == nil || entry.Status == nil || entry.Enabled == nil || entry.Limit == nil || entry.Limit.Context == nil || entry.Limit.Output == nil {
			return nil, false
		}
		if len(entry.Capabilities) > 0 {
			var capabilities struct {
				Tools  *bool    `json:"tools"`
				Input  []string `json:"input"`
				Output []string `json:"output"`
			}
			if bytes.Equal(bytes.TrimSpace(entry.Capabilities), []byte("null")) || json.Unmarshal(entry.Capabilities, &capabilities) != nil {
				return nil, false
			}
			var fields map[string]json.RawMessage
			_ = json.Unmarshal(entry.Capabilities, &fields)
			for _, key := range []string{"tools", "input", "output"} {
				if bytes.Equal(bytes.TrimSpace(fields[key]), []byte("null")) {
					return nil, false
				}
			}
		}
		var variants []struct {
			ID *string `json:"id"`
		}
		if len(entry.Variants) > 0 && (bytes.Equal(bytes.TrimSpace(entry.Variants), []byte("null")) || json.Unmarshal(entry.Variants, &variants) != nil) {
			return nil, false
		}
		for _, v := range variants {
			if v.ID == nil {
				return nil, false
			}
		}
		if !*entry.Enabled {
			continue
		}
		provider, id := strings.TrimSpace(*entry.ProviderID), strings.TrimSpace(*entry.ID)
		if provider == "" || id == "" {
			continue
		}
		name := strings.TrimSpace(*entry.Name)
		if name == "" {
			name = id
		}
		model := newModel(provider+"/"+id, name)
		model.SubProvider = stringPtr(displaySlug(provider))
		bestRank := -1
		def := ""
		for _, variant := range variants {
			v := strings.TrimSpace(*variant.ID)
			if v == "" {
				continue
			}
			model.ReasoningEfforts = append(model.ReasoningEfforts, effortOption(v, tr))
			rank := -1
			for i, known := range []string{"none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"} {
				if v == known {
					rank = i
					break
				}
			}
			if rank >= bestRank && rank >= 0 {
				bestRank = rank
				def = v
			} else if bestRank < 0 {
				def = v
			}
		}
		if def != "" {
			model.DefaultReasoningEffort = stringPtr(def)
		}
		result = append(result, model)
	}
	return result, true
}

// ParseOpenCodePresets rejects a malformed roster instead of caching a subset.
func ParseOpenCodePresets(raw []byte) ([]AgentPreset, bool) {
	presets, _, ok := ParseOpenCodeAgents(raw)
	return presets, ok
}

// ParseOpenCodeAgents splits the same validated catalog into primary presets and
// visible delegation targets. An agent with mode "all" participates in both.
func ParseOpenCodeAgents(raw []byte) ([]AgentPreset, []string, bool) {
	var delegates []string
	if !ValidCatalogJSON(raw) {
		return nil, nil, false
	}
	var root map[string]json.RawMessage
	if json.Unmarshal(raw, &root) != nil {
		return nil, nil, false
	}
	var entries []json.RawMessage
	if json.Unmarshal(root["data"], &entries) != nil || bytes.Equal(bytes.TrimSpace(root["data"]), []byte("null")) {
		return nil, nil, false
	}
	result := []AgentPreset{}
	for _, rawEntry := range entries {
		var entry struct {
			ID          *string         `json:"id"`
			Name        *string         `json:"name"`
			Description *string         `json:"description"`
			Mode        *string         `json:"mode"`
			Hidden      *bool           `json:"hidden"`
			Model       json.RawMessage `json:"model"`
		}
		if json.Unmarshal(rawEntry, &entry) != nil || entry.ID == nil || entry.Name == nil || entry.Mode == nil || entry.Hidden == nil || (*entry.Mode != "primary" && *entry.Mode != "subagent" && *entry.Mode != "all") {
			return nil, nil, false
		}
		if len(entry.Model) > 0 && !bytes.Equal(bytes.TrimSpace(entry.Model), []byte("null")) {
			var model struct {
				ID         *string `json:"id"`
				ProviderID *string `json:"providerID"`
				Variant    *string `json:"variant"`
			}
			if json.Unmarshal(entry.Model, &model) != nil || model.ID == nil || model.ProviderID == nil {
				return nil, nil, false
			}
		}
		if *entry.Hidden {
			continue
		}
		id := strings.TrimSpace(*entry.ID)
		if id == "" {
			continue
		}
		if *entry.Mode != "primary" {
			delegates = append(delegates, id)
		}
		if *entry.Mode == "subagent" {
			continue
		}
		name := strings.TrimSpace(*entry.Name)
		if name == "" {
			name = id
		}
		preset := AgentPreset{ID: id, Name: name, IsDefault: id == "build"}
		if entry.Description != nil {
			description := strings.TrimSpace(*entry.Description)
			if description != "" {
				preset.Description = stringPtr(description)
			}
		}
		result = append(result, preset)
	}
	return result, delegates, true
}
