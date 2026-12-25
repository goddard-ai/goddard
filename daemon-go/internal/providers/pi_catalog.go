package providers

import (
	"bytes"
	"encoding/json"
	"strings"
)

// ParsePiModels projects model and state responses for Pi or Oh My Pi.
func ParsePiModels(dialect string, response, state []byte, tr Translate) []Model {
	if !ValidCatalogJSON(response) {
		return nil
	}
	if tr == nil {
		tr = func(key string) string { return key }
	}
	var root, data map[string]json.RawMessage
	if json.Unmarshal(response, &root) != nil || json.Unmarshal(root["data"], &data) != nil {
		return nil
	}
	var entries []json.RawMessage
	if json.Unmarshal(data["models"], &entries) != nil {
		return nil
	}
	var stateRoot, stateData, selected map[string]json.RawMessage
	if ValidCatalogJSON(state) {
		_ = json.Unmarshal(state, &stateRoot)
		_ = json.Unmarshal(stateRoot["data"], &stateData)
		_ = json.Unmarshal(stateData["model"], &selected)
	}
	str := func(object map[string]json.RawMessage, key string) *string {
		var value *string
		if json.Unmarshal(object[key], &value) != nil {
			return nil
		}
		return value
	}
	providerDefault, modelDefault, thinking := str(selected, "provider"), str(selected, "id"), str(stateData, "thinkingLevel")
	var models []Model
	for _, raw := range entries {
		var entry map[string]json.RawMessage
		if json.Unmarshal(raw, &entry) != nil {
			continue
		}
		provider, id := str(entry, "provider"), str(entry, "id")
		if provider == nil || id == nil || strings.TrimSpace(*provider) == "" || strings.TrimSpace(*id) == "" {
			continue
		}
		name := str(entry, "name")
		label := displaySlug(*id)
		if name != nil && strings.TrimSpace(*name) != "" {
			label = *name
		}
		model := newModel(*provider+"/"+*id, label)
		model.SubProvider = stringPtr(displaySlug(*provider))
		model.IsDefault = providerDefault != nil && modelDefault != nil && *providerDefault+"/"+*modelDefault == model.ID
		if string(bytes.TrimSpace(entry["reasoning"])) == "true" {
			var levels map[string]json.RawMessage
			var allowed []json.RawMessage
			valid := true
			if dialect == "ohMyPi" {
				var options map[string]json.RawMessage
				if json.Unmarshal(entry["thinking"], &options) != nil || json.Unmarshal(options["efforts"], &allowed) != nil || bytes.Equal(bytes.TrimSpace(options["efforts"]), []byte("null")) {
					valid = false
				}
			} else {
				_ = json.Unmarshal(entry["thinkingLevelMap"], &levels)
			}
			if valid {
				for _, level := range []string{"off", "minimal", "low", "medium", "high", "xhigh", "max"} {
					include := false
					if dialect == "ohMyPi" {
						include = level == "off"
						for _, raw := range allowed {
							var value string
							if json.Unmarshal(raw, &value) == nil && value == level {
								include = true
							}
						}
					} else {
						value, exists := levels[level]
						nonNull := exists && !bytes.Equal(bytes.TrimSpace(value), []byte("null"))
						if level == "xhigh" || level == "max" {
							include = nonNull
						} else {
							include = !exists || nonNull
						}
					}
					if include {
						model.ReasoningEfforts = append(model.ReasoningEfforts, effortOption(level, tr))
					}
				}
			}
		}
		if len(model.ReasoningEfforts) > 0 {
			var preferred string
			if model.IsDefault && thinking != nil {
				for _, option := range model.ReasoningEfforts {
					if option.ID == *thinking {
						preferred = *thinking
						break
					}
				}
			}
			if preferred == "" {
				for _, option := range model.ReasoningEfforts {
					if option.ID == "medium" {
						preferred = "medium"
						break
					}
				}
			}
			if preferred == "" {
				preferred = model.ReasoningEfforts[0].ID
			}
			model.DefaultReasoningEffort = stringPtr(preferred)
		}
		models = append(models, model)
	}
	return models
}
