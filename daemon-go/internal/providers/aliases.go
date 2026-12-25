package providers

//go:generate go run ./unicodegen

import (
	"sort"
	"strings"
	"unicode"
)

var effortStrength = []string{"none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra", "ultracode"}

func packedTraits(suffix string) (string, bool, bool) {
	var efforts []string
	fast := false
	for _, word := range strings.Split(suffix, "-") {
		switch word {
		case "fast":
			fast = true
		case "thinking":
		case "none", "minimal", "low", "medium", "high", "xhigh", "extra", "max", "ultra", "ultracode":
			efforts = append(efforts, word)
		default:
			return "", false, false
		}
	}
	effort := strings.Join(efforts, "-")
	if effort == "extra-high" {
		effort = "xhigh"
	}
	return effort, fast, true
}

func packedSelfStrip(id string) (string, string, bool) {
	if strings.HasPrefix(id, "fusion-") && strings.Contains(id, "-sidekick-") {
		return "", "", false
	}
	cut := len(id)
	for {
		before := strings.LastIndexByte(id[:cut], '-')
		if before < 0 {
			break
		}
		if _, _, ok := packedTraits(id[before+1 : cut]); !ok {
			break
		}
		cut = before
	}
	if cut == len(id) {
		return "", "", false
	}
	return id[:cut], id[cut+1:], true
}

func effortOption(effort string, tr Translate) ModelOption {
	key := effort
	if effort == "xhigh" {
		key = "extra_high"
	}
	for _, known := range effortStrength {
		if known == effort {
			key = "model_option." + key
			return ModelOption{ID: effort, Label: tr(key), LabelI18n: &Translation{Key: key}}
		}
	}
	return ModelOption{ID: effort, Label: displaySlug(effort)}
}

func asciiLower(value string) string {
	var result strings.Builder
	for _, r := range value {
		if r >= 'A' && r <= 'Z' {
			r += 'a' - 'A'
		}
		result.WriteRune(r)
	}
	return result.String()
}

func displaySlug(slug string) string {
	parts := strings.FieldsFunc(slug, func(r rune) bool { return r == '-' || r == '_' })
	for i, part := range parts {
		switch asciiLower(part) {
		case "gpt":
			parts[i] = "GPT"
		case "ai":
			parts[i] = "AI"
		case "xai":
			parts[i] = "xAI"
		default:
			runes := []rune(part)
			if len(runes) > 0 {
				upper, ok := rustCatalogUppercase[runes[0]]
				if !ok {
					upper = string(runes[0])
				}
				parts[i] = upper + string(runes[1:])
			}
		}
	}
	separator := " "
	if len(parts) > 0 && parts[0] == "GPT" {
		separator = "-"
	}
	return strings.Join(parts, separator)
}

func strippedAliasName(label, suffix string, tr Translate) string {
	traits := make(map[string]bool)
	for _, token := range strings.Split(suffix, "-") {
		traits[strings.ToLower(token)] = true
		effort := token
		if effort == "extra-high" {
			effort = "xhigh"
		}
		for _, word := range strings.Fields(effortOption(effort, tr).Label) {
			traits[strings.ToLower(word)] = true
		}
	}
	text := strings.TrimSpace(label)
	for strings.HasSuffix(text, ")") {
		open := strings.LastIndexByte(text, '(')
		if open < 0 {
			break
		}
		words := strings.Fields(text[open+1 : len(text)-1])
		all := len(words) > 0
		for _, word := range words {
			all = all && traits[strings.ToLower(word)]
		}
		if !all {
			break
		}
		text = strings.TrimRightFunc(text[:open], unicode.IsSpace)
	}
	words := strings.Fields(text)
	for len(words) > 0 && traits[strings.ToLower(words[len(words)-1])] {
		words = words[:len(words)-1]
	}
	if len(words) == 0 {
		return label
	}
	return strings.Join(words, " ")
}

func mergeOptions(target []ModelOption, source []ModelOption) []ModelOption {
	for _, option := range source {
		found := false
		for _, old := range target {
			if old.ID == option.ID {
				found = true
				break
			}
		}
		if !found {
			target = append(target, option)
		}
	}
	return target
}

// FoldDiscoveredModels deduplicates fresh listings before folding their aliases.
func FoldDiscoveredModels(listings []Model, tr Translate) []Model {
	unique := make([]Model, 0, len(listings))
	ids := make(map[string]bool)
	for _, model := range listings {
		if !ids[model.ID] {
			ids[model.ID] = true
			unique = append(unique, model)
		}
	}
	return FoldPackedAliases(unique, tr)
}

// FoldPackedAliases also applies to cached catalogs, without deduplicating first.
func FoldPackedAliases(listings []Model, tr Translate) []Model {
	if tr == nil {
		tr = func(key string) string { return key }
	}
	type entry struct {
		base            string
		model           Model
		effort          string
		fast, synthetic bool
	}
	unique := listings
	keyed := make([]entry, 0, len(unique))
	counts := make(map[string]int)
	for _, m := range unique {
		e := entry{base: m.ID, model: m}
		found := false
		for _, b := range unique {
			if b.ID == m.ID || !strings.HasPrefix(m.ID, b.ID+"-") {
				continue
			}
			effort, fast, ok := packedTraits(m.ID[len(b.ID)+1:])
			if ok && (!found || len(b.ID) < len(e.base)) {
				e.base, e.effort, e.fast, found = b.ID, effort, fast, true
			}
		}
		if !found {
			if base, suffix, ok := packedSelfStrip(m.ID); ok {
				effort, fast, valid := packedTraits(suffix)
				if valid && (effort != "" || fast) {
					e.base, e.effort, e.fast, e.synthetic = base, effort, fast, true
					counts[base]++
				}
			}
		}
		keyed = append(keyed, e)
	}
	models := make([]Model, 0, len(unique))
	groups := make(map[string]int)
	seen := make(map[string]bool)
	for _, e := range keyed {
		plausible := strings.Contains(e.base, "-") || strings.ContainsAny(e.base, "0123456789")
		if e.synthetic && counts[e.base] < 2 && !plausible {
			if !seen[e.model.ID] {
				models = append(models, e.model)
				seen[e.model.ID] = true
			}
			continue
		}
		index, exists := groups[e.base]
		if !exists {
			m := e.model
			m.ReasoningEfforts = append([]ModelOption{}, m.ReasoningEfforts...)
			m.ServiceTiers = append([]ModelOption{}, m.ServiceTiers...)
			if m.ID != e.base {
				m.ID = e.base
				m.Name = strippedAliasName(m.Name, e.model.ID[len(e.base)+1:], tr)
				m.NameI18n = nil
			}
			index = len(models)
			groups[e.base] = index
			models = append(models, m)
		}
		m := &models[index]
		if e.model.ID == e.base {
			m.Name, m.NameI18n, m.IsDefault, m.SubProvider = e.model.Name, e.model.NameI18n, e.model.IsDefault, e.model.SubProvider
			m.ContextWindows, m.DefaultContextWindow = e.model.ContextWindows, e.model.DefaultContextWindow
			if e.model.DefaultReasoningEffort != nil {
				m.DefaultReasoningEffort = e.model.DefaultReasoningEffort
			}
			if e.model.DefaultServiceTier != nil {
				m.DefaultServiceTier = e.model.DefaultServiceTier
			}
		} else {
			m.IsDefault = m.IsDefault || e.model.IsDefault
		}
		m.ReasoningEfforts = mergeOptions(m.ReasoningEfforts, e.model.ReasoningEfforts)
		m.ServiceTiers = mergeOptions(m.ServiceTiers, e.model.ServiceTiers)
		if e.effort != "" {
			m.ReasoningEfforts = mergeOptions(m.ReasoningEfforts, []ModelOption{effortOption(e.effort, tr)})
		}
		if e.fast && len(m.ServiceTiers) == 0 {
			desc := tr("model_option.fast_description")
			m.ServiceTiers = []ModelOption{{ID: "fast", Label: tr("model_option.fast"), LabelI18n: &Translation{Key: "model_option.fast"}, Description: &desc, DescriptionI18n: &Translation{Key: "model_option.fast_description"}}}
			m.DefaultServiceTier = stringPtr("default")
		}
	}
	for i := range models {
		m := &models[i]
		rank := func(id string) int {
			for i, v := range effortStrength {
				if v == id {
					return i
				}
			}
			return len(effortStrength)
		}
		sort.SliceStable(m.ReasoningEfforts, func(i, j int) bool { return rank(m.ReasoningEfforts[i].ID) < rank(m.ReasoningEfforts[j].ID) })
		if len(m.ReasoningEfforts) > 0 && m.DefaultReasoningEffort == nil {
			preferred := m.ReasoningEfforts[0].ID
			for _, p := range []string{"high", "medium"} {
				found := false
				for _, option := range m.ReasoningEfforts {
					if option.ID == p {
						preferred = p
						found = true
						break
					}
				}
				if found {
					break
				}
			}
			m.DefaultReasoningEffort = stringPtr(preferred)
		}
	}
	return models
}
