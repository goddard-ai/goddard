package providers

import "strings"

// ModelOption and Model mirror the protocol's fallback catalog. Optional
// fields are omitted exactly as they are in the Rust wire representation.
type ModelOption struct {
	ID              string       `json:"id"`
	Label           string       `json:"label"`
	LabelI18n       *Translation `json:"label_i18n,omitempty"`
	Description     *string      `json:"description,omitempty"`
	DescriptionI18n *Translation `json:"description_i18n,omitempty"`
}

type Translation struct {
	Key  string            `json:"key"`
	Args map[string]string `json:"args,omitempty"`
}

type Model struct {
	ID                     string        `json:"id"`
	Name                   string        `json:"name"`
	NameI18n               *Translation  `json:"name_i18n,omitempty"`
	SubProvider            *string       `json:"sub_provider,omitempty"`
	IsDefault              bool          `json:"is_default"`
	ReasoningEfforts       []ModelOption `json:"reasoning_efforts"`
	DefaultReasoningEffort *string       `json:"default_reasoning_effort,omitempty"`
	ServiceTiers           []ModelOption `json:"service_tiers"`
	DefaultServiceTier     *string       `json:"default_service_tier,omitempty"`
	ContextWindows         []ModelOption `json:"context_windows"`
	DefaultContextWindow   *string       `json:"default_context_window,omitempty"`
}

type AgentPreset struct {
	ID          string  `json:"id"`
	Name        string  `json:"name"`
	Description *string `json:"description,omitempty"`
	IsDefault   bool    `json:"is_default"`
	IsCustom    bool    `json:"is_custom"`
}

// Translate supplies the daemon's currently selected locale. Keeping it an
// input preserves the Rust behavior when the language changes at runtime.
type Translate func(key string) string

func stringPtr(value string) *string { return &value }

func nonEmptyDescription(value string) *string {
	if strings.TrimSpace(value) == "" {
		return nil
	}
	return &value
}

func newModel(id, name string) Model {
	return Model{ID: id, Name: name, ReasoningEfforts: []ModelOption{}, ServiceTiers: []ModelOption{}, ContextWindows: []ModelOption{}}
}

// FallbackCatalog returns the choices advertised before live discovery.
// The provider names use their serialized wire spelling, including openCode2's
// backwards-compatible alias. Unknown providers return ok=false.
func FallbackCatalog(provider string, tr Translate) (models []Model, presets []AgentPreset, ok bool) {
	if tr == nil {
		tr = func(key string) string { return key }
	}
	models, presets = []Model{}, []AgentPreset{}
	reasoning := func(ids ...string) []ModelOption {
		result := make([]ModelOption, 0, len(ids))
		for _, id := range ids {
			key := id
			if id == "xhigh" {
				key = "extra_high"
			}
			labelKey := "model_option." + key
			result = append(result, ModelOption{ID: id, Label: tr(labelKey), LabelI18n: &Translation{Key: labelKey}})
		}
		return result
	}
	fast := func(description string) []ModelOption {
		return []ModelOption{{ID: "fast", Label: tr("model_option.fast"), LabelI18n: &Translation{Key: "model_option.fast"}, Description: stringPtr(tr(description)), DescriptionI18n: &Translation{Key: description}}}
	}
	switch provider {
	case "amp":
		for _, id := range []string{"low", "medium", "high", "ultra"} {
			m := newModel(id, tr("model_option."+id))
			m.NameI18n = &Translation{Key: "model_option." + id}
			m.IsDefault = id == "medium"
			m.ServiceTiers, m.DefaultServiceTier = fast("model_option.amp_fast_description"), stringPtr("default")
			models = append(models, m)
		}
	case "codex":
		for _, item := range [][2]string{{"gpt-5.6-sol", "GPT-5.6-Sol"}, {"gpt-5.6-terra", "GPT-5.6-Terra"}, {"gpt-5.6-luna", "GPT-5.6-Luna"}, {"gpt-5.5", "GPT-5.5"}, {"gpt-5.4", "GPT-5.4"}} {
			m := newModel(item[0], item[1])
			m.IsDefault = item[0] == "gpt-5.6-sol"
			m.ReasoningEfforts, m.DefaultReasoningEffort = reasoning("low", "medium", "high", "xhigh"), stringPtr("medium")
			m.ServiceTiers, m.DefaultServiceTier = fast("model_option.fast_description"), stringPtr("default")
			models = append(models, m)
		}
	case "claude":
		for _, item := range []struct {
			id, name               string
			ultra, long, reasoning bool
		}{
			{"claude-fable-5", "Claude Fable 5", true, true, true},
			{"claude-opus-5", "Claude Opus 5", true, true, true},
			{"claude-opus-4-8", "Claude Opus 4.8", true, true, true},
			{"claude-opus-4-7", "Claude Opus 4.7", true, true, true},
			{"claude-opus-4-6", "Claude Opus 4.6", false, true, true},
			{"claude-opus-4-5", "Claude Opus 4.5", false, false, true},
			{"claude-sonnet-5", "Claude Sonnet 5", true, true, true},
			{"claude-sonnet-4-6", "Claude Sonnet 4.6", false, true, true},
			{"claude-haiku-4-5", "Claude Haiku 4.5", false, false, false},
		} {
			m := newModel(item.id, item.name)
			m.IsDefault = item.id == "claude-sonnet-5"
			if item.reasoning {
				ids := []string{"low", "medium", "high", "xhigh", "max"}
				if item.ultra {
					ids = append(ids, "ultracode")
				}
				m.ReasoningEfforts, m.DefaultReasoningEffort = reasoning(ids...), stringPtr("high")
			}
			if item.long {
				m.ContextWindows = []ModelOption{{ID: "200k", Label: tr("model_option.context_200k"), LabelI18n: &Translation{Key: "model_option.context_200k"}}, {ID: "1m", Label: tr("model_option.context_1m"), LabelI18n: &Translation{Key: "model_option.context_1m"}}}
				m.DefaultContextWindow = stringPtr("200k")
			}
			models = append(models, m)
		}
	case "copilot", "cursor", "droid":
		m := newModel("auto", tr("model_option.auto"))
		m.NameI18n = &Translation{Key: "model_option.auto"}
		m.IsDefault = true
		models = append(models, m)
	case "deepSeek":
		for _, item := range [][2]string{{"standard", "standard"}, {"code", "code"}, {"minimal", "minimal"}, {"cordis", "creator"}} {
			presets = append(presets, AgentPreset{ID: item[0], Name: tr("agent_preset." + item[1]), Description: nonEmptyDescription(tr("agent_preset." + item[1] + "_description")), IsDefault: item[0] == "standard"})
		}
	case "antigravity", "devin", "fx", "openCode", "openCode2", "goose", "grok", "kimi", "muse", "ohMyPi", "pi":
	default:
		return nil, nil, false
	}
	return models, presets, true
}
