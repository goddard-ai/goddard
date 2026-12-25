package providers

import (
	"bytes"
	"encoding/json"
	"strings"
)

type devinConfig struct {
	id, name, category, kind, current string
	options                           []devinChoice
}
type devinChoice struct{ id, name string }

func rawString(raw json.RawMessage) string { var s string; _ = json.Unmarshal(raw, &s); return s }
func devinChoices(raw json.RawMessage) []devinChoice {
	var entries []json.RawMessage
	if json.Unmarshal(raw, &entries) != nil {
		return nil
	}
	var out []devinChoice
	for _, entry := range entries {
		var fields map[string]json.RawMessage
		if json.Unmarshal(entry, &fields) != nil {
			continue
		}
		if group, ok := fields["options"]; ok {
			out = append(out, devinChoices(group)...)
			continue
		}
		var id, name *string
		if json.Unmarshal(fields["value"], &id) == nil && json.Unmarshal(fields["name"], &name) == nil && id != nil && name != nil {
			out = append(out, devinChoice{*id, *name})
		}
	}
	return out
}

// ParseDevinConfigModels projects the advertised ACP session selectors.
func ParseDevinConfigModels(raw []byte, tr Translate) []Model {
	if !ValidCatalogJSON(raw) {
		return nil
	}
	if tr == nil {
		tr = func(s string) string { return s }
	}
	var root, result map[string]json.RawMessage
	if json.Unmarshal(raw, &root) != nil || json.Unmarshal(root["result"], &result) != nil {
		return nil
	}
	var entries []json.RawMessage
	_ = json.Unmarshal(result["configOptions"], &entries)
	var configs []devinConfig
	for _, raw := range entries {
		var f map[string]json.RawMessage
		if json.Unmarshal(raw, &f) != nil {
			continue
		}
		var id, name, kind *string
		if json.Unmarshal(f["id"], &id) != nil || json.Unmarshal(f["name"], &name) != nil || json.Unmarshal(f["type"], &kind) != nil || id == nil || name == nil || kind == nil {
			continue
		}
		configs = append(configs, devinConfig{id: *id, name: *name, category: rawString(f["category"]), kind: *kind, current: rawString(f["currentValue"]), options: devinChoices(f["options"])})
	}
	var selected *devinConfig
	for i := range configs {
		if strings.EqualFold(configs[i].id, "model") || strings.EqualFold(configs[i].id, "models") {
			selected = &configs[i]
			break
		}
	}
	if selected == nil {
		for i := range configs {
			if configs[i].category == "model" && !strings.EqualFold(configs[i].id, "provider") {
				selected = &configs[i]
				break
			}
		}
	}
	if selected == nil {
		for i := range configs {
			if strings.EqualFold(configs[i].name, "model") {
				selected = &configs[i]
				break
			}
		}
	}
	if selected == nil || selected.kind != "select" {
		return nil
	}
	seen := map[string]bool{}
	var models []Model
	found := false
	for _, choice := range selected.options {
		if seen[choice.id] {
			continue
		}
		seen[choice.id] = true
		m := newModel(choice.id, choice.name)
		m.IsDefault = choice.id == selected.current
		found = found || m.IsDefault
		models = append(models, m)
	}
	if !found && len(models) > 0 {
		models[0].IsDefault = true
	}
	var effort, speed *devinConfig
	for i := range configs {
		c := &configs[i]
		if c.kind != "select" {
			continue
		}
		if effort == nil && (c.category == "thought_level" || strings.EqualFold(c.id, "thought_level")) {
			effort = c
		}
		if speed == nil && c.id == "speed" {
			speed = c
		}
	}
	if effort != nil && len(effort.options) > 0 {
		for i := range models {
			for _, choice := range effort.options {
				n := strings.ReplaceAll(strings.ReplaceAll(asciiLower(strings.TrimSpace(choice.id)), "_", "-"), " ", "-")
				if n == "extra-high" {
					n = "xhigh"
				}
				o := effortOption(n, tr)
				o.ID = choice.id
				models[i].ReasoningEfforts = append(models[i].ReasoningEfforts, o)
			}
			models[i].DefaultReasoningEffort = stringPtr(effort.current)
		}
	}
	if speed != nil {
		fast, standard := false, false
		for _, o := range speed.options {
			fast = fast || o.id == "fast"
			standard = standard || o.id == "standard"
		}
		if fast && standard {
			for i := range models {
				models[i].ServiceTiers = []ModelOption{{ID: "fast", Label: tr("model_option.fast"), LabelI18n: &Translation{Key: "model_option.fast"}, Description: stringPtr(tr("model_option.fast_description")), DescriptionI18n: &Translation{Key: "model_option.fast_description"}}}
				models[i].DefaultServiceTier = stringPtr("default")
			}
		}
	}
	return models
}

// ParseDevinListing projects the fallback models-list JSON.
func ParseDevinListing(raw []byte, tr Translate) []Model {
	if !ValidCatalogJSON(raw) {
		return nil
	}
	if tr == nil {
		tr = func(s string) string { return s }
	}
	var root any
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	if decoder.Decode(&root) != nil {
		return nil
	}
	asString := func(value any) string { s, _ := value.(string); return strings.TrimSpace(s) }
	var parse func(any) *Model
	parse = func(value any) *Model {
		if id, ok := value.(string); ok {
			id = strings.TrimSpace(id)
			if id == "" {
				return nil
			}
			m := newModel(id, displaySlug(id))
			return &m
		}
		obj, ok := value.(map[string]any)
		if !ok {
			return nil
		}
		field := func(keys ...string) string {
			for _, key := range keys {
				if v := asString(obj[key]); v != "" {
					return v
				}
			}
			return ""
		}
		id := field("model_uid", "id", "slug", "model", "value")
		if id == "" {
			return nil
		}
		name := field("displayName", "name", "title", "label")
		if name == "" {
			name = displaySlug(id)
		}
		m := newModel(id, name)
		if family := field("family", "provider", "group"); family != "" {
			m.SubProvider = stringPtr(displaySlug(family))
		}
		for _, key := range []string{"isDefault", "default", "is_default"} {
			v, _ := obj[key].(bool)
			m.IsDefault = m.IsDefault || v
		}
		for _, key := range []string{"thinkingLevels", "reasoningEfforts", "supportEfforts", "thinking_levels"} {
			if values, ok := obj[key].([]any); ok {
				for _, v := range values {
					if s := asString(v); s != "" {
						m.ReasoningEfforts = append(m.ReasoningEfforts, effortOption(s, tr))
					}
				}
				break
			}
		}
		if len(m.ReasoningEfforts) > 0 {
			for _, key := range []string{"defaultEffort", "defaultThinkingLevel", "default_effort"} {
				v := asString(obj[key])
				for _, opt := range m.ReasoningEfforts {
					if opt.ID == v {
						m.DefaultReasoningEffort = stringPtr(v)
						break
					}
				}
				if m.DefaultReasoningEffort != nil {
					break
				}
			}
		}
		return &m
	}
	obj, _ := root.(map[string]any)
	defaultID := ""
	for _, key := range []string{"default", "defaultModel", "default_model"} {
		if s := asString(obj[key]); s != "" {
			defaultID = s
			break
		}
		if m := parse(obj[key]); m != nil {
			defaultID = m.ID
			break
		}
	}
	seen := map[string]bool{}
	var models []Model
	push := func(m *Model) {
		if m == nil || m.ID == "" || seen[m.ID] {
			return
		}
		seen[m.ID] = true
		if m.ID == defaultID {
			m.IsDefault = true
		}
		models = append(models, *m)
	}
	families, _ := obj["families"].([]any)
	for _, rawFamily := range families {
		family, _ := rawFamily.(map[string]any)
		label := asString(family["family_label"])
		if label == "" {
			label = asString(family["name"])
		}
		variants, exists := family["variants"]
		if !exists {
			variants = family["models"]
		}
		if list, ok := variants.([]any); ok {
			for _, v := range list {
				m := parse(v)
				if m != nil && m.SubProvider == nil && label != "" {
					m.SubProvider = stringPtr(label)
				}
				push(m)
			}
		}
	}
	var values []any
	if list, ok := root.([]any); ok {
		values = append(values, list...)
	} else if obj != nil {
		if v, exists := obj["models"]; exists {
			switch items := v.(type) {
			case []any:
				values = append(values, items...)
			case map[string]any:
				var outer map[string]json.RawMessage
				_ = json.Unmarshal(raw, &outer)
				for _, key := range catalogObjectKeys(outer["models"]) {
					values = append(values, items[key])
				}

			default:
				values = append(values, items)
			}
		}
		for _, rawFamily := range families {
			family, _ := rawFamily.(map[string]any)
			if items, ok := family["models"].([]any); ok {
				values = append(values, items...)
			}
		}
		if len(values) == 0 {
			for _, key := range []string{"available", "items", "data"} {
				if list, ok := obj[key].([]any); ok {
					values = append(values, list...)
					break
				}
			}
		}
	}
	for _, value := range values {
		push(parse(value))
	}
	found := false
	for _, m := range models {
		found = found || m.IsDefault
	}
	if !found && len(models) > 0 {
		selected := 0
		for i, m := range models {
			if strings.EqualFold(m.ID, "adaptive") || strings.EqualFold(m.Name, "adaptive") {
				selected = i
				break
			}
		}
		models[selected].IsDefault = true
	}
	return models
}
