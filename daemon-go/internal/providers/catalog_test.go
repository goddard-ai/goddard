package providers

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestFallbackCatalogRetainsTranslationSemantics(t *testing.T) {
	tr := func(key string) string { return "translated:" + key }
	models, presets, ok := FallbackCatalog("codex", tr)
	if !ok || len(models) != 5 || len(presets) != 0 || !models[0].IsDefault {
		t.Fatalf("unexpected Codex fallback: %+v %+v %v", models, presets, ok)
	}
	raw, err := json.Marshal(models[0])
	if err != nil {
		t.Fatal(err)
	}
	for _, part := range []string{`"label":"translated:model_option.low"`, `"label_i18n":{"key":"model_option.low"}`, `"description_i18n":{"key":"model_option.fast_description"}`} {
		if !strings.Contains(string(raw), part) {
			t.Fatalf("missing %s in %s", part, raw)
		}
	}
	models[0].ReasoningEfforts[0].Label = "changed"
	again, _, _ := FallbackCatalog("codex", tr)
	if again[0].ReasoningEfforts[0].Label != "translated:model_option.low" {
		t.Fatal("catalog retained caller mutation")
	}
}

func TestFallbackCatalogProviderAndAlias(t *testing.T) {
	models, presets, ok := FallbackCatalog("openCode2", nil)
	if !ok || models == nil || presets == nil || len(models) != 0 || len(presets) != 0 {
		t.Fatalf("alias: %+v %+v %v", models, presets, ok)
	}
	if _, _, ok := FallbackCatalog("not-a-provider", nil); ok {
		t.Fatal("unknown provider accepted")
	}
}
