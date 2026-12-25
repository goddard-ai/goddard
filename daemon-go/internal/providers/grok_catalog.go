package providers

import (
	"encoding/json"
	"strings"
	"unicode"
)

type grokEfforts struct {
	values []string
	def    *string
}

// ParseGrokModels combines the CLI's human-readable listing with its cache.
func ParseGrokModels(output, cache []byte, tr Translate) []Model {
	if tr == nil {
		tr = func(key string) string { return key }
	}
	cached := map[string]grokEfforts{}
	if ValidCatalogJSON(cache) {
		var root struct {
			Models map[string]json.RawMessage `json:"models"`
		}
		if json.Unmarshal(cache, &root) == nil {
			var outer map[string]json.RawMessage
			_ = json.Unmarshal(cache, &outer)
			for _, key := range catalogObjectKeys(outer["models"]) {
				var entry map[string]json.RawMessage
				if json.Unmarshal(root.Models[key], &entry) != nil {
					continue
				}
				info := entry
				if raw, ok := entry["info"]; ok {
					info = nil
					_ = json.Unmarshal(raw, &info)
				}
				field := func(key string) string { var v string; _ = json.Unmarshal(info[key], &v); return v }
				id := key
				rawID, ok := info["id"]
				if !ok {
					rawID = info["model"]
				}
				var nativeID *string
				if json.Unmarshal(rawID, &nativeID) == nil && nativeID != nil {
					id = *nativeID
				}
				id = asciiLower(id)
				if raw, ok := info["supports_reasoning_effort"]; ok && string(raw) == "false" {
					cached[id] = grokEfforts{}
					continue
				}
				var entries []json.RawMessage
				if json.Unmarshal(info["reasoning_efforts"], &entries) != nil {
					continue
				}
				var values []string
				var selected *string
				for _, rawEntry := range entries {
					var item map[string]json.RawMessage
					if json.Unmarshal(rawEntry, &item) != nil {
						continue
					}
					raw, ok := item["value"]
					if !ok {
						raw = item["id"]
					}
					var value string
					if json.Unmarshal(raw, &value) != nil || value == "" {
						continue
					}
					values = append(values, value)
					if selected == nil && string(item["default"]) == "true" {
						v := value
						selected = &v
					}
				}
				if len(values) == 0 {
					continue
				}
				if selected == nil {
					value := field("reasoning_effort")
					for _, v := range values {
						if v == value {
							selected = &value
							break
						}
					}
				}
				cached[id] = grokEfforts{values, selected}
			}
		}
	}
	text := []rune(strings.ToValidUTF8(string(output), "\uFFFD"))
	var clean strings.Builder
	for i := 0; i < len(text); i++ {
		if text[i] != '\x1b' {
			clean.WriteRune(text[i])
			continue
		}
		for i++; i < len(text); i++ {
			c := text[i]
			if c >= 'A' && c <= 'Z' || c >= 'a' && c <= 'z' {
				break
			}
		}
	}
	lines := strings.Split(clean.String(), "\n")
	selected := ""
	for _, line := range lines {
		if value, ok := strings.CutPrefix(strings.TrimSpace(line), "Default model:"); ok && strings.TrimSpace(value) != "" {
			selected = strings.TrimSpace(value)
			break
		}
	}
	var models []Model
	inModels := false
	for _, line := range lines {
		line = strings.TrimSpace(line)
		if line == "Available models:" {
			inModels = true
			continue
		}
		if !inModels || len(line) == 0 || (line[0] != '*' && line[0] != '-') {
			continue
		}
		id := strings.TrimSpace(strings.TrimSuffix(strings.TrimSpace(line[1:]), "(default)"))
		if id == "" || strings.IndexFunc(id, unicode.IsSpace) >= 0 {
			continue
		}
		model := newModel(id, displaySlug(id))
		model.IsDefault = id == selected && selected != ""
		options, found := cached[asciiLower(id)]
		if !found {
			switch asciiLower(id) {
			case "grok-4.5":
				options = grokEfforts{[]string{"low", "medium", "high"}, stringPtr("high")}
			case "grok-4.6", "grok-4.7":
				options = grokEfforts{[]string{"low", "medium", "high", "xhigh"}, stringPtr("high")}
			}
		}
		for _, effort := range options.values {
			model.ReasoningEfforts = append(model.ReasoningEfforts, effortOption(effort, tr))
		}
		model.DefaultReasoningEffort = options.def
		models = append(models, model)
	}
	return models
}
