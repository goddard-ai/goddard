package storage

import (
	"encoding/json"
	"testing"
)

func TestRouteDecisionNormalizationAndValidation(t *testing.T) {
	valid := json.RawMessage(`{"target":{"provider":"openCode2","model":null},"class":"routine","appliedClass":"general","classConfidence":0.7,"phased":false,"reason":"class-map","backend":"typeSafe","evalLatencyMs":42}`)
	got, ok := decodeRouteDecision(valid)
	if !ok || got.Target.Provider != "openCode" || got.Class == nil || *got.Class != "easy" || got.AppliedClass == nil || *got.AppliedClass != "medium" || got.Phased {
		t.Fatalf("route %+v %v", got, ok)
	}
	encoded, err := json.Marshal(got)
	if err != nil {
		t.Fatal(err)
	}
	var value map[string]any
	_ = json.Unmarshal(encoded, &value)
	if _, ok := value["phased"]; ok {
		t.Fatal("default phased not omitted")
	}
	target := value["target"].(map[string]any)
	if _, ok := target["model"]; ok {
		t.Fatal("null model not omitted")
	}
	for _, bad := range []string{`{"target":{"provider":"bad"},"reason":"x"}`, `{"target":{"provider":"codex"},"reason":"x","class":"unknown"}`, `{"target":{"provider":"codex"},"reason":"x","backend":"unknown"}`, `{"target":{"provider":"codex"},"reason":"x","phased":null}`, `{"target":{"provider":"codex"}}`} {
		if _, ok := decodeRouteDecision(json.RawMessage(bad)); ok {
			t.Errorf("accepted %s", bad)
		}
	}
}
func TestInvalidRouteDoesNotApplyConfiguration(t *testing.T) {
	old := "old"
	config := `{"type":"configuration","configuration":{"provider":"claude","options":{"mode":"auto","model":"new"}},"auto_route":true,"route_decision":{"reason":"bad"}}`
	row := SessionColumns{ID: "id", ProjectID: "project", Provider: "codex", Status: "idle", Model: &old, TaskConfiguration: &config}
	got, err := ProjectSession(row)
	if err != nil || got["provider"] != "codex" || got["model"] != "old" || got["runtime_mode"] != "autoAcceptEdits" {
		t.Fatalf("invalid edit applied: %+v %v", got, err)
	}
}
