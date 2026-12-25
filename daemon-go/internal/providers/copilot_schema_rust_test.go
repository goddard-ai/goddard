//go:build darwin || linux

package providers

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"testing"
)

func TestCopilotModelSchemaMatchesRust(t *testing.T) {
	oracle := os.Getenv("GODDARD_CATALOG_ORACLE")
	if oracle == "" {
		t.Skip("set GODDARD_CATALOG_ORACLE to Rust oracle")
	}
	cases := []any{map[string]any{"models": []any{}}, map[string]any{}, map[string]any{"models": nil}, map[string]any{"models": []any{nil}}, map[string]any{"models": []any{map[string]any{"id": "model", "name": "Model", "capabilities": map[string]any{}}}}}
	base := map[string]any{"id": "model", "name": "Model", "capabilities": map[string]any{}}
	add := func(field string, value any) {
		model := map[string]any{}
		for k, v := range base {
			model[k] = v
		}
		model[field] = value
		cases = append(cases, map[string]any{"models": []any{model}})
	}
	for _, field := range []string{"id", "name", "capabilities"} {
		add(field, nil)
		add(field, 7)
		add(field, "text")
	}
	for _, field := range []string{"defaultReasoningEffort", "modelPickerCategory", "modelPickerPriceCategory"} {
		add(field, nil)
		add(field, 7)
		add(field, "future")
	}
	for _, field := range []string{"supportedReasoningEfforts", "supportedContextTiers"} {
		add(field, nil)
		add(field, []any{"high", nil})
		add(field, []any{"high", 7})
		add(field, []any{"high", "future"})
	}
	for _, field := range []string{"billing", "metadata", "policy", "warningText"} {
		add(field, nil)
		add(field, 7)
		add(field, map[string]any{})
	}
	for _, field := range []string{"infoMessages", "warningMessages"} {
		add(field, nil)
		add(field, []any{map[string]any{"code": "x", "message": "text"}})
		add(field, []any{map[string]any{"code": "x"}})
		add(field, []any{nil})
	}
	for _, capability := range []any{
		map[string]any{"limits": map[string]any{"max_output_tokens": 123, "vision": map[string]any{"max_prompt_image_size": 1, "max_prompt_images": 2, "supported_media_types": []any{"image/png"}}}},
		map[string]any{"limits": map[string]any{"max_output_tokens": "bad"}},
		map[string]any{"limits": map[string]any{"vision": map[string]any{"max_prompt_image_size": 1, "max_prompt_images": 2, "supported_media_types": []any{nil}}}},
		map[string]any{"supports": map[string]any{"adaptive_thinking": "future", "reasoningEffort": true}},
		map[string]any{"supports": map[string]any{"adaptive_thinking": 7}},
		map[string]any{"supports": map[string]any{"reasoningEffort": "true"}},
		[]any{nil, nil},
	} {
		add("capabilities", capability)
	}
	for _, billing := range []any{map[string]any{"discountPercent": 5, "multiplier": 1.25, "promo": map[string]any{"showBanner": true}, "tokenPrices": map[string]any{"cacheWrite1hPrice": 0.1, "longContext": map[string]any{"maxPromptTokens": 100}}}, map[string]any{"discountPercent": 3.5}, map[string]any{"promo": map[string]any{"showBanner": "yes"}}, map[string]any{"tokenPrices": map[string]any{"longContext": map[string]any{"outputPrice": false}}}} {
		add("billing", billing)
	}
	for _, field := range []string{"batchSize", "cachePrice", "cacheReadPrice", "cacheWrite1hPrice", "cacheWritePrice", "contextMax", "inputPrice", "maxPromptTokens", "outputPrice"} {
		add("billing", map[string]any{"tokenPrices": map[string]any{field: "invalid"}})
		if field != "batchSize" {
			add("billing", map[string]any{"tokenPrices": map[string]any{"longContext": map[string]any{field: "invalid"}}})
		}
	}
	for _, field := range []string{"max_context_window_tokens", "max_output_tokens", "max_prompt_tokens"} {
		add("capabilities", map[string]any{"limits": map[string]any{field: "invalid"}})
	}
	for _, field := range []string{"id", "endsAt", "message", "discountPercent", "showBanner"} {
		add("billing", map[string]any{"promo": map[string]any{field: []any{}}})
	}
	add("policy", map[string]any{"state": "future"})
	add("policy", map[string]any{"state": true})
	add("warningText", map[string]any{"dataRetention": false})
	add("metadata", map[string]any{"arbitrary": []any{1, "x", nil}})
	cases = append(cases, []any{}, []any{[]any{}}, []any{[]any{[]any{nil, map[string]any{}, nil, "model", nil, nil, nil, nil, "Model"}}}, []any{[]any{[]any{nil, map[string]any{}, nil, "model", nil, nil, nil, nil, "Model", nil, nil, nil, nil, nil}}})
	dir := t.TempDir()
	output, request := filepath.Join(dir, "result.json"), filepath.Join(dir, "request.json")
	raw, err := json.Marshal(map[string]any{"provider": "copilotDecode", "cases": cases, "output": output})
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(request, raw, 0600); err != nil {
		t.Fatal(err)
	}
	cmd := exec.CommandContext(t.Context(), oracle, "--exact", "model_catalog::tests::go_catalog_discovery_oracle")
	cmd.Env = append(os.Environ(), "GODDARD_GO_CATALOG_ORACLE_REQUEST="+request)
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("Rust oracle: %v %s", err, out)
	}
	data, err := os.ReadFile(output)
	if err != nil {
		t.Fatal(err)
	}
	var expected []bool
	if err = json.Unmarshal(data, &expected); err != nil {
		t.Fatal(err)
	}
	var actual []bool
	for _, item := range cases {
		raw, _ := json.Marshal(item)
		_, ok := ParseCopilotModels(raw, nil)
		actual = append(actual, ok)
	}
	if !reflect.DeepEqual(actual, expected) {
		for i := range cases {
			if actual[i] != expected[i] {
				raw, _ := json.Marshal(cases[i])
				t.Errorf("case %d: Go %v Rust %v: %s", i, actual[i], expected[i], raw)
			}
		}
	}
}
