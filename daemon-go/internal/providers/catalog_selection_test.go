package providers

import "testing"

func TestCatalogSelection(t *testing.T) {
	models := []Model{{ID: "claude"}, {ID: "claude-sonnet-4-6"}, {ID: "default", IsDefault: true}, {ID: "cursor-default"}}
	for _, tc := range []struct {
		provider, requested string
		index               int
	}{
		{"cursor", "claude-4.6-sonnet-high", 1}, {"cursor", "cursor-claude-sonnet-4-6", 1}, {"codex", "claude-sonnet-4-6-fast", 1}, {"cursor", "auto", 2}, {"cursor", "cursor-default", 3}, {"codex", "", 2},
	} {
		if got := CatalogSelection(models, tc.provider, tc.requested); got != &models[tc.index] {
			t.Errorf("selection %s: %v", tc.requested, got)
		}
	}
	if CatalogSelection(models, "codex", "cursor-claude") != nil || CatalogSelection(nil, "codex", "") != nil {
		t.Fatal("unexpected alias match")
	}
}
