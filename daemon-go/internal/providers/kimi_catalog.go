package providers

import (
	"bytes"
	"encoding/json"
	"strings"
)

func kimiDefault(output []byte) string {
	text := []rune(strings.ToValidUTF8(string(output), "\uFFFD"))
	var stripped strings.Builder
	for i := 0; i < len(text); i++ {
		if text[i] != '\x1b' {
			stripped.WriteRune(text[i])
			continue
		}
		for i++; i < len(text); i++ {
			c := text[i]
			if c >= 'A' && c <= 'Z' || c >= 'a' && c <= 'z' {
				break
			}
		}
	}
	for _, line := range strings.Split(stripped.String(), "\n") {
		value, ok := strings.CutPrefix(strings.TrimSpace(line), "Default model:")
		if ok && strings.TrimSpace(value) != "" {
			return strings.TrimSpace(value)
		}
	}
	return ""
}

// ParseKimiModels reads Kimi's JSON registry and human-readable default.
func ParseKimiModels(catalog, status []byte, tr Translate) []Model {
	if !ValidCatalogJSON(catalog) {
		return nil
	}
	if tr == nil {
		tr = func(key string) string { return key }
	}
	var outer map[string]json.RawMessage
	if json.Unmarshal(catalog, &outer) != nil {
		return nil
	}
	decoder := json.NewDecoder(bytes.NewReader(outer["models"]))
	start, err := decoder.Token()
	if err != nil || start != json.Delim('{') {
		return nil
	}
	entries := make(map[string]json.RawMessage)
	var ids []string
	for decoder.More() {
		token, err := decoder.Token()
		if err != nil {
			return nil
		}
		id, ok := token.(string)
		if !ok {
			return nil
		}
		var value json.RawMessage
		if decoder.Decode(&value) != nil {
			return nil
		}
		if _, exists := entries[id]; !exists && strings.TrimSpace(id) != "" {
			ids = append(ids, id)
		}
		entries[id] = value
	}
	selected := kimiDefault(status)
	models := make([]Model, 0, len(ids))
	for _, id := range ids {
		var fields map[string]json.RawMessage
		_ = json.Unmarshal(entries[id], &fields)
		field := func(key string) string {
			var value string
			_ = json.Unmarshal(fields[key], &value)
			return strings.TrimSpace(value)
		}
		prefix, modelID, hasPrefix := strings.Cut(id, "/")
		if !hasPrefix {
			modelID = id
		}
		name := field("displayName")
		if name == "" {
			name = field("model")
			if name == "" {
				name = modelID
			}
			name = displaySlug(name)
		}
		model := newModel(id, name)
		if hasPrefix && strings.TrimSpace(prefix) != "" {
			model.SubProvider = stringPtr(displaySlug(prefix))
		}
		model.IsDefault = selected != "" && id == selected
		var efforts []any
		_ = json.Unmarshal(fields["supportEfforts"], &efforts)
		for _, raw := range efforts {
			effort, ok := raw.(string)
			if !ok {
				continue
			}
			effort = strings.TrimSpace(effort)
			if effort != "" {
				model.ReasoningEfforts = append(model.ReasoningEfforts, effortOption(effort, tr))
			}
		}
		def := field("defaultEffort")
		for _, effort := range model.ReasoningEfforts {
			if effort.ID == def {
				model.DefaultReasoningEffort = stringPtr(def)
				break
			}
		}
		models = append(models, model)
	}
	return models
}
