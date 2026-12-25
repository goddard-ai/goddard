package providers

import (
	"encoding/json"
	"strings"
)

func deepSeekObject(raw json.RawMessage) map[string]json.RawMessage {
	var value map[string]json.RawMessage
	_ = json.Unmarshal(raw, &value)
	return value
}
func deepSeekString(raw json.RawMessage) string {
	var value string
	_ = json.Unmarshal(raw, &value)
	return value
}
func deepSeekArray(raw json.RawMessage) []json.RawMessage {
	var value []json.RawMessage
	_ = json.Unmarshal(raw, &value)
	return value
}

// ParseDeepSeekModels projects the Harness Host's llm.models response.
func ParseDeepSeekModels(raw []byte) []Model {
	if !ValidCatalogJSON(raw) {
		return nil
	}
	root := deepSeekObject(raw)
	var models []Model
	for _, groupRaw := range deepSeekArray(root["groups"]) {
		group := deepSeekObject(groupRaw)
		provider, name := deepSeekString(group["id"]), deepSeekString(group["name"])
		if strings.TrimSpace(provider) == "" || strings.TrimSpace(name) == "" {
			continue
		}
		for _, rawModel := range deepSeekArray(group["models"]) {
			fields := deepSeekObject(rawModel)
			id := deepSeekString(fields["id"])
			if strings.TrimSpace(id) == "" {
				continue
			}
			label := deepSeekString(fields["name"])
			if strings.TrimSpace(label) == "" {
				label = displaySlug(id)
			}
			model := newModel(provider+"/"+id, label)
			model.SubProvider = stringPtr(name)
			reasoning := deepSeekObject(fields["reasoning"])
			for _, rawEffort := range deepSeekArray(reasoning["efforts"]) {
				effort := deepSeekObject(rawEffort)
				var eid *string
				if json.Unmarshal(effort["id"], &eid) != nil || eid == nil {
					continue
				}
				label := deepSeekString(effort["name"])
				if strings.TrimSpace(label) == "" {
					label = *eid
				}
				option := ModelOption{ID: *eid, Label: label}
				if description := deepSeekString(effort["description"]); strings.TrimSpace(description) != "" {
					option.Description = stringPtr(description)
				}
				model.ReasoningEfforts = append(model.ReasoningEfforts, option)
			}
			var defaultEffort *string
			if json.Unmarshal(reasoning["defaultEffort"], &defaultEffort) == nil {
				model.DefaultReasoningEffort = defaultEffort
			}
			models = append(models, model)
		}
	}
	return models
}

// ParseDeepSeekPresets excludes broken management entries from the picker.
func ParseDeepSeekPresets(raw []byte) []AgentPreset {
	if !ValidCatalogJSON(raw) {
		return nil
	}
	root := deepSeekObject(raw)
	presets := []AgentPreset{}
	for _, item := range deepSeekArray(root["presets"]) {
		fields := deepSeekObject(item)
		if _, broken := fields["broken"]; broken {
			continue
		}
		id := deepSeekString(fields["id"])
		if strings.TrimSpace(id) == "" {
			continue
		}
		name := deepSeekString(fields["name"])
		if strings.TrimSpace(name) == "" {
			name = id
		}
		var selected bool
		_ = json.Unmarshal(fields["isDefault"], &selected)
		preset := AgentPreset{ID: id, Name: name, IsDefault: selected, IsCustom: deepSeekString(fields["trust"]) == "user"}
		if description := deepSeekString(fields["description"]); strings.TrimSpace(description) != "" {
			preset.Description = stringPtr(description)
		}
		presets = append(presets, preset)
	}
	return presets
}
