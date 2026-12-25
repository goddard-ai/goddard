package providers

import (
	"reflect"
	"testing"
)

func TestGrokCatalogUsesCachedAndFallbackEfforts(t *testing.T) {
	listing := []byte("\x1b[32mDefault model: grok-4.6\x1b[0m\nAvailable models:\n* grok-4.6 (default)\n- custom\n- grok-4.5\n- invalid name\n")
	cache := []byte(`{"models":{"grok-4.6":{"info":{"id":"grok-4.6","reasoning_efforts":[{"value":"low"},3,{"id":"turbo","default":true}]}},"custom":{"supports_reasoning_effort":false},"grok-4.5":{"reasoning_efforts":[{"id":""}]}}}`)
	models := ParseGrokModels(listing, cache, nil)
	if len(models) != 3 || !models[0].IsDefault || models[0].DefaultReasoningEffort == nil || *models[0].DefaultReasoningEffort != "turbo" {
		t.Fatalf("catalog: %+v", models)
	}
	ids := func(model Model) []string {
		var result []string
		for _, item := range model.ReasoningEfforts {
			result = append(result, item.ID)
		}
		return result
	}
	if !reflect.DeepEqual(ids(models[0]), []string{"low", "turbo"}) || len(models[1].ReasoningEfforts) != 0 || !reflect.DeepEqual(ids(models[2]), []string{"low", "medium", "high"}) {
		t.Fatalf("efforts: %+v", models)
	}
}
