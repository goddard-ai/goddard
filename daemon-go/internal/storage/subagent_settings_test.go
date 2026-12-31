package storage

import "testing"

func TestSubagentChoices(t *testing.T) {
	for _, raw := range []string{`{}`, `{"subagents_enabled":false}`} {
		choices, err := SubagentChoices([]byte(raw), "codex")
		if err != nil || choices != nil {
			t.Fatalf("disabled roster: %v %v", choices, err)
		}
	}
	choices, err := SubagentChoices([]byte(`{"subagents_enabled":true}`), "codex")
	if err != nil || choices == nil || len(choices) != 0 {
		t.Fatalf("default roster: %v %v", choices, err)
	}
	choices, err = SubagentChoices([]byte(`{"subagents_enabled":true,
 "provider_route_classes":{"codex":{"routine":{"model":"fast"}}},
 "route_classes":{"easy":{"provider":"codex","effort":"high"},"general":{"provider":"claude","model":"foreign"},"demanding":{"provider":"codex","effort":"high"}}}`), "codex")
	fast, heavy := choices["goddard-fast"], choices["goddard-heavy"]
	if err != nil || len(choices) != 2 || fast.Model == nil || *fast.Model != "fast" || fast.Effort != nil || heavy.Effort == nil || *heavy.Effort != "high" {
		t.Fatalf("route overrides: %v %v", choices, err)
	}
}
