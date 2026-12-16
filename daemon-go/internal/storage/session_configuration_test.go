package storage

import "testing"

func TestTaskConfigurationProjection(t *testing.T) {
	oldModel := "old"
	oldEffort := "old-effort"
	row := SessionColumns{ID: "id", ProjectID: "project", Provider: "codex", Status: "idle", Model: &oldModel, ReasoningEffort: &oldEffort}
	config := `{"type":"configuration","configuration":{"provider":"openCode2","options":{"mode":"plan","model":null,"reasoningEffort":null,"serviceTier":"fast","contextWindow":"1m"}},"auto_route":false,"route_decision":null}`
	row.TaskConfiguration = &config
	got, err := ProjectSession(row)
	if err != nil {
		t.Fatal(err)
	}
	if got["provider"] != "openCode" || got["runtime_mode"] != "ask" || got["service_tier"] != "fast" || got["context_window"] != "1m" {
		t.Fatalf("projection %+v", got)
	}
	for _, key := range []string{"model", "reasoning_effort", "auto_route", "route_decision"} {
		if _, ok := got[key]; ok {
			t.Fatalf("unexpected %s: %+v", key, got)
		}
	}
	malformed := `{"type":"configuration","configuration":{"provider":"codex","options":{"mode":"wrong"}},"auto_route":true}`
	row.TaskConfiguration = &malformed
	got, err = ProjectSession(row)
	if err != nil || got["provider"] != "codex" || got["runtime_mode"] != "autoAcceptEdits" || got["model"] != "old" {
		t.Fatalf("invalid configuration not ignored: %+v %v", got, err)
	}
}
