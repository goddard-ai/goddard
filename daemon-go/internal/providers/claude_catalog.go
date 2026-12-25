package providers

import (
	"encoding/json"
	"strings"
)

func claudeReleaseLabel(label, description string) string {
	family, qualifier, _ := strings.Cut(label, " ")
	if qualifier != "" && !strings.HasPrefix(qualifier, "(") {
		return label
	}
	words := strings.Fields(description)
	if len(words) < 2 || asciiLower(words[0]) != asciiLower(family) {
		return label
	}
	for _, part := range strings.Split(words[1], ".") {
		if part == "" {
			return label
		}
		for _, c := range part {
			if c < '0' || c > '9' {
				return label
			}
		}
	}
	if qualifier == "" {
		return family + " " + words[1]
	}
	return family + " " + words[1] + " " + qualifier
}

// ParseClaudeModels projects the sessionless initialization catalog.
func ParseClaudeModels(raw []byte, tr Translate) []Model {
	if !ValidCatalogJSON(raw) {
		return nil
	}
	if tr == nil {
		tr = func(key string) string { return key }
	}
	var root map[string]json.RawMessage
	if json.Unmarshal(raw, &root) != nil {
		return nil
	}
	list := root["models"]
	var response, inner map[string]json.RawMessage
	if json.Unmarshal(root["response"], &response) == nil && json.Unmarshal(response["response"], &inner) == nil {
		if value, exists := inner["models"]; exists {
			list = value
		}
	}
	var entries []json.RawMessage
	if json.Unmarshal(list, &entries) != nil {
		return nil
	}
	var models []Model
	for _, rawEntry := range entries {
		var entry map[string]json.RawMessage
		if json.Unmarshal(rawEntry, &entry) != nil {
			continue
		}
		field := func(key string) string {
			var value string
			_ = json.Unmarshal(entry[key], &value)
			return strings.TrimSpace(value)
		}
		id := field("value")
		if id == "" {
			continue
		}
		resolved := field("resolvedModel")
		label := field("displayName")
		name := ""
		if label != "" {
			name = claudeReleaseLabel(label, field("description"))
		} else if resolved != "" {
			name = displaySlug(resolved)
		} else {
			name = displaySlug(id)
		}
		model := newModel(id, name)
		model.IsDefault = id == "default" || string(entry["isDefault"]) == "true"
		if string(entry["supportsEffort"]) != "false" {
			var efforts []json.RawMessage
			_ = json.Unmarshal(entry["supportedEffortLevels"], &efforts)
			for _, raw := range efforts {
				var effort string
				if json.Unmarshal(raw, &effort) != nil {
					continue
				}
				effort = strings.TrimSpace(effort)
				if effort != "" {
					model.ReasoningEfforts = append(model.ReasoningEfforts, effortOption(effort, tr))
				}
			}
			for _, option := range model.ReasoningEfforts {
				if option.ID == "xhigh" {
					model.ReasoningEfforts = append(model.ReasoningEfforts, effortOption("ultracode", tr))
					break
				}
			}
			for _, preferred := range []string{"high", "medium"} {
				for _, option := range model.ReasoningEfforts {
					if option.ID == preferred {
						model.DefaultReasoningEffort = stringPtr(preferred)
						break
					}
				}
				if model.DefaultReasoningEffort != nil {
					break
				}
			}
			if model.DefaultReasoningEffort == nil && len(model.ReasoningEfforts) != 0 {
				model.DefaultReasoningEffort = stringPtr(model.ReasoningEfforts[0].ID)
			}
		}
		models = append(models, model)
	}
	return models
}
