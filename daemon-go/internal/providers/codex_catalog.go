package providers

import (
	"encoding/json"
	"strings"
)

func normalizeCodexName(name string) string {
	if len(name) >= 3 && asciiLower(name[:3]) == "gpt" {
		name = "GPT" + name[3:]
	}
	var result strings.Builder
	upper := false
	for _, r := range name {
		if upper {
			if v, ok := rustCatalogUppercase[r]; ok {
				result.WriteString(v)
			} else {
				result.WriteRune(r)
			}
			upper = false
		} else {
			result.WriteRune(r)
			upper = r == '-'
		}
	}
	return result.String()
}

// ParseCodexModels returns one app-server model/list page and its cursor.
func ParseCodexModels(raw []byte, tr Translate) ([]Model, *string) {
	if !ValidCatalogJSON(raw) {
		return nil, nil
	}
	if tr == nil {
		tr = func(key string) string { return key }
	}
	var root, result map[string]json.RawMessage
	if json.Unmarshal(raw, &root) != nil || json.Unmarshal(root["result"], &result) != nil {
		return nil, nil
	}
	var cursor *string
	_ = json.Unmarshal(result["nextCursor"], &cursor)
	var entries []json.RawMessage
	if json.Unmarshal(result["data"], &entries) != nil {
		return nil, cursor
	}
	var models []Model
	for _, rawEntry := range entries {
		var entry map[string]json.RawMessage
		if json.Unmarshal(rawEntry, &entry) != nil {
			continue
		}
		var id *string
		if json.Unmarshal(entry["model"], &id) != nil || id == nil {
			continue
		}
		var name string
		_ = json.Unmarshal(entry["displayName"], &name)
		if strings.TrimSpace(name) == "" {
			name = displaySlug(*id)
		}
		model := newModel(*id, normalizeCodexName(name))
		_ = json.Unmarshal(entry["isDefault"], &model.IsDefault)
		var efforts []map[string]json.RawMessage
		var rawEfforts []json.RawMessage
		_ = json.Unmarshal(entry["supportedReasoningEfforts"], &rawEfforts)
		for _, raw := range rawEfforts {
			var item map[string]json.RawMessage
			if json.Unmarshal(raw, &item) == nil {
				efforts = append(efforts, item)
			}
		}
		for _, item := range efforts {
			var effort *string
			if json.Unmarshal(item["reasoningEffort"], &effort) != nil || effort == nil {
				continue
			}
			option := effortOption(*effort, tr)
			var description string
			_ = json.Unmarshal(item["description"], &description)
			option.Description = nonEmptyDescription(description)
			model.ReasoningEfforts = append(model.ReasoningEfforts, option)
		}
		_ = json.Unmarshal(entry["defaultReasoningEffort"], &model.DefaultReasoningEffort)
		var tiers []json.RawMessage
		_ = json.Unmarshal(entry["serviceTiers"], &tiers)
		for _, raw := range tiers {
			var tier map[string]json.RawMessage
			if json.Unmarshal(raw, &tier) != nil {
				continue
			}
			var tierID *string
			if json.Unmarshal(tier["id"], &tierID) != nil || tierID == nil {
				continue
			}
			var label, description string
			_ = json.Unmarshal(tier["name"], &label)
			if strings.TrimSpace(label) == "" {
				label = *tierID
			}
			_ = json.Unmarshal(tier["description"], &description)
			model.ServiceTiers = append(model.ServiceTiers, ModelOption{ID: *tierID, Label: label, Description: nonEmptyDescription(description)})
		}
		if len(model.ServiceTiers) == 0 {
			var more []json.RawMessage
			_ = json.Unmarshal(entry["additionalSpeedTiers"], &more)
			for _, raw := range more {
				var tier *string
				if json.Unmarshal(raw, &tier) != nil || tier == nil {
					continue
				}
				label := displaySlug(*tier)
				if *tier == "fast" {
					label = "Fast"
				}
				model.ServiceTiers = append(model.ServiceTiers, ModelOption{ID: *tier, Label: label})
			}
		}
		_ = json.Unmarshal(entry["defaultServiceTier"], &model.DefaultServiceTier)
		if model.DefaultServiceTier == nil && len(model.ServiceTiers) > 0 {
			model.DefaultServiceTier = stringPtr("default")
		}
		models = append(models, model)
	}
	return models, cursor
}
