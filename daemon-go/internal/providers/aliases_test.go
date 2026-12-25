package providers

import (
	"reflect"
	"testing"
)

func TestFoldDiscoveredModelsPackedAliases(t *testing.T) {
	tr := func(key string) string {
		return map[string]string{"model_option.low": "Low", "model_option.high": "High", "model_option.fast": "Fast", "model_option.fast_description": "Faster responses at a higher usage rate"}[key]
	}
	models := []Model{
		newModel("gemini-3.1-pro-high", "Gemini 3.1 Pro (High)"),
		newModel("gemini-3.1-pro-low", "Gemini 3.1 Pro (Low)"),
		newModel("gemini-3.1-pro-low", "Duplicate"),
		newModel("claude-opus-4-6-thinking", "Claude Opus 4.6 (Thinking)"),
		newModel("qwen-max", "Qwen Max"),
		newModel("swe-2-high-fast", "SWE-2 High Fast"),
		newModel("swe-2-low", "SWE-2 Low"),
		newModel("fusion-a-sidekick-swe-2-high", "Fusion"),
	}
	got := FoldDiscoveredModels(models, tr)
	var ids []string
	for _, m := range got {
		ids = append(ids, m.ID)
	}
	want := []string{"gemini-3.1-pro", "claude-opus-4-6-thinking", "qwen-max", "swe-2", "fusion-a-sidekick-swe-2-high"}
	if !reflect.DeepEqual(ids, want) {
		t.Fatalf("ids: %v", ids)
	}
	if got[0].Name != "Gemini 3.1 Pro" || len(got[0].ReasoningEfforts) != 2 || got[0].ReasoningEfforts[0].ID != "low" || *got[0].DefaultReasoningEffort != "high" {
		t.Fatalf("gemini: %+v", got[0])
	}
	if got[3].Name != "SWE-2" || len(got[3].ServiceTiers) != 1 || got[3].ServiceTiers[0].ID != "fast" || *got[3].DefaultServiceTier != "default" {
		t.Fatalf("swe: %+v", got[3])
	}
}

func TestFoldPackedAliasesListedBaseOverridesSyntheticMetadata(t *testing.T) {
	alias := newModel("model-2-high", "Model 2 High")
	base := newModel("model-2", "Original")
	base.IsDefault = true
	base.ReasoningEfforts = []ModelOption{{ID: "medium", Label: "Medium"}}
	got := FoldPackedAliases([]Model{alias, base}, nil)
	if len(got) != 1 || got[0].Name != "Original" || !got[0].IsDefault || len(got[0].ReasoningEfforts) != 2 || got[0].ReasoningEfforts[0].ID != "medium" {
		t.Fatalf("merged: %+v", got)
	}
}
