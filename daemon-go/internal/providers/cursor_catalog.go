package providers

import (
	"encoding/json"
	"strings"
	"unicode"
)

func cursorString(v any) string { s, _ := v.(string); return s }
func cursorCurrent(v any) string {
	if b, ok := v.(bool); ok {
		if b {
			return "true"
		}
		return "false"
	}
	return cursorString(v)
}
func cursorField(m map[string]any, k string) string { return strings.TrimSpace(cursorString(m[k])) }
func cursorChoices(o map[string]any) [][2]string {
	var out [][2]string
	entries, _ := o["options"].([]any)
	add := func(m map[string]any) bool {
		id := cursorField(m, "value")
		if id == "" {
			return false
		}
		name, ok := m["name"].(string)
		if !ok {
			name = id
		}
		out = append(out, [2]string{id, name})
		return true
	}
	for _, entry := range entries {
		m, _ := entry.(map[string]any)
		if add(m) {
			continue
		}
		nested, _ := m["options"].([]any)
		for _, item := range nested {
			n, _ := item.(map[string]any)
			add(n)
		}
	}
	return out
}
func cursorEffort(s string) string {
	s = strings.NewReplacer("_", "-", " ", "-").Replace(asciiLower(strings.TrimSpace(s)))
	if s == "extra-high" {
		return "xhigh"
	}
	return s
}

// ParseCursorModels projects Cursor's parameterized ACP model picker.
func ParseCursorModels(raw []byte, tr Translate) []Model {
	if !ValidCatalogJSON(raw) {
		return nil
	}
	if tr == nil {
		tr = func(s string) string { return s }
	}
	var root struct {
		Result struct {
			Models []any `json:"models"`
		} `json:"result"`
	}
	if json.Unmarshal(raw, &root) != nil {
		return nil
	}
	var models []Model
	for _, rawEntry := range root.Result.Models {
		entry, ok := rawEntry.(map[string]any)
		if !ok {
			continue
		}
		value := cursorField(entry, "value")
		if value == "" {
			continue
		}
		name := cursorField(entry, "name")
		if name == "" {
			name = displaySlug(value)
		}
		id := value
		if id == "default" {
			id = "auto"
		}
		model := newModel(id, name)
		model.IsDefault = id == "auto"
		rawOptions, _ := entry["configOptions"].([]any)
		var candidates []map[string]any
		var fast, context map[string]any
		for _, rawOption := range rawOptions {
			option, _ := rawOption.(map[string]any)
			category, oid, oname, typ := asciiLower(cursorField(option, "category")), asciiLower(cursorField(option, "id")), asciiLower(cursorField(option, "name")), asciiLower(cursorField(option, "type"))
			if typ == "select" && (oid == "effort" || oid == "reasoning" || strings.Contains(oname, "effort") || strings.Contains(oname, "reasoning")) {
				candidates = append(candidates, option)
			}
			if category == "model_config" && fast == nil && (oid == "fast" || oname == "fast" || strings.Contains(oname, "fast mode")) {
				fast = option
			}
			if category == "model_config" && context == nil && (oid == "context" || oid == "context_size" || strings.Contains(oname, "context")) {
				context = option
			}
		}
		var effort map[string]any
		for _, predicate := range []func(map[string]any) bool{func(m map[string]any) bool { return strings.EqualFold(cursorField(m, "category"), "model_option") }, func(m map[string]any) bool { return strings.EqualFold(cursorField(m, "id"), "effort") }, func(m map[string]any) bool { return strings.EqualFold(cursorField(m, "category"), "thought_level") }, func(map[string]any) bool { return true }} {
			for _, m := range candidates {
				if predicate(m) {
					effort = m
					break
				}
			}
			if effort != nil {
				break
			}
		}
		if effort != nil {
			seen := map[string]bool{}
			for _, choice := range cursorChoices(effort) {
				eid := cursorEffort(choice[0])
				if eid == "" || seen[eid] {
					continue
				}
				seen[eid] = true
				label := strings.TrimSpace(choice[1])
				option := ModelOption{ID: eid, Label: label}
				if label == "" || strings.Contains(label, ":icon-") {
					option = effortOption(eid, tr)
				}
				model.ReasoningEfforts = append(model.ReasoningEfforts, option)
			}
			if len(model.ReasoningEfforts) > 0 {
				current := cursorEffort(cursorCurrent(effort["currentValue"]))
				if !seen[current] {
					current = ""
					for _, p := range []string{"high", "medium"} {
						if seen[p] {
							current = p
							break
						}
					}
					if current == "" {
						current = model.ReasoningEfforts[0].ID
					}
				}
				model.DefaultReasoningEffort = stringPtr(current)
			}
		}
		if fast != nil {
			current := "default"
			if b, ok := fast["currentValue"].(bool); ok && b || strings.EqualFold(cursorString(fast["currentValue"]), "true") {
				current = "fast"
			}
			model.ServiceTiers = []ModelOption{{ID: "fast", Label: tr("model_option.fast"), LabelI18n: &Translation{Key: "model_option.fast"}, Description: stringPtr(tr("model_option.fast_description")), DescriptionI18n: &Translation{Key: "model_option.fast_description"}}}
			model.DefaultServiceTier = stringPtr(current)
		}
		if context != nil {
			for _, choice := range cursorChoices(context) {
				label := choice[1]
				if strings.TrimSpace(label) == "" || strings.Contains(label, ":icon-") {
					label = choice[0]
				}
				model.ContextWindows = append(model.ContextWindows, ModelOption{ID: choice[0], Label: label})
			}
			if len(model.ContextWindows) > 0 {
				current := cursorCurrent(context["currentValue"])
				found := false
				for _, option := range model.ContextWindows {
					if option.ID == current {
						found = true
						break
					}
				}
				if !found {
					current = model.ContextWindows[0].ID
				}
				model.DefaultContextWindow = stringPtr(current)
			}
		}
		models = append(models, model)
	}
	return models
}

// ParseCursorListing handles the legacy CLI fallback, including packed aliases.
func ParseCursorListing(output []byte, tr Translate) []Model {
	if tr == nil {
		tr = func(s string) string { return s }
	}
	text := []rune(strings.ToValidUTF8(string(output), "\uFFFD"))
	var clean strings.Builder
	for i := 0; i < len(text); i++ {
		if text[i] != '\x1b' {
			clean.WriteRune(text[i])
			continue
		}
		for i++; i < len(text); i++ {
			if text[i] >= 'A' && text[i] <= 'Z' || text[i] >= 'a' && text[i] <= 'z' {
				break
			}
		}
	}
	var models []Model
	for _, line := range strings.Split(clean.String(), "\n") {
		line = strings.TrimSpace(line)
		lower := asciiLower(line)
		if line == "" || strings.HasSuffix(line, ":") || lower == "model" || lower == "models" || lower == "available models" {
			continue
		}
		if strings.HasPrefix(line, "*") || strings.HasPrefix(line, "-") || strings.HasPrefix(line, "•") {
			line = strings.TrimSpace(string([]rune(line)[1:]))
		}
		isDefault := strings.Contains(asciiLower(line), "(default)")
		for _, marker := range []string{"(default)", "(Default)", "(current)", "(Current)"} {
			line = strings.ReplaceAll(line, marker, "")
		}
		line = strings.TrimSpace(line)
		if line == "" || strings.Contains(line, "Usage:") || strings.Contains(line, "error:") {
			continue
		}
		id, label := line, line
		for _, sep := range []string{"\t", "  ", " - "} {
			if a, b, ok := strings.Cut(line, sep); ok && strings.TrimSpace(a) != "" {
				id, label = strings.TrimSpace(a), strings.TrimSpace(b)
				break
			}
		}
		if strings.IndexFunc(id, unicode.IsSpace) >= 0 {
			continue
		}
		if label == id {
			label = displaySlug(id)
		}
		model := newModel(id, label)
		model.IsDefault = isDefault
		models = append(models, model)
	}
	return FoldPackedAliases(models, tr)
}
