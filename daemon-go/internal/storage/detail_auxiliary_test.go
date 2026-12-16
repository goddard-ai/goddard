package storage

import (
	"encoding/json"
	"testing"
)

func TestDetailAuxiliaryDefaultsAndMalformedValues(t *testing.T) {
	input := map[string]json.RawMessage{
		"thread_goal":        json.RawMessage(`{"objective":"Ship","status":"active","tokenBudget":-1}`),
		"available_commands": json.RawMessage(`["test",{"name":"fix","description":"repair"}]`),
		"workspace_move":     json.RawMessage(`{"from":"/a","to":"/b","projectSwitch":false}`),
	}
	fields, err := normalizeDetailAuxiliary(input)
	if err != nil {
		t.Fatal(err)
	}
	var goal, move map[string]any
	var commands []map[string]any
	_ = json.Unmarshal(fields["thread_goal"], &goal)
	_ = json.Unmarshal(fields["workspace_move"], &move)
	_ = json.Unmarshal(fields["available_commands"], &commands)
	if goal["tokensUsed"] != float64(0) || goal["timeUsedSeconds"] != float64(0) || goal["tokenBudget"] != float64(-1) || len(commands) != 2 || commands[0]["name"] != "test" || move["projectSwitch"] != nil {
		t.Fatalf("fields %+v", fields)
	}
	for key, raw := range map[string]string{
		"thread_goal":        `{"objective":"x","status":"active","tokensUsed":null}`,
		"available_commands": `[null]`,
		"workspace_move":     `{"from":"/a","to":"/b","crossRepo":null}`,
		"route_decision":     `{"target":{"provider":"future"},"reason":"x"}`,
		"work_activity":      `{"at":1,"landed":true,"land_conflict":"future"}`,
	} {
		if _, err := normalizeDetailAuxiliary(map[string]json.RawMessage{key: json.RawMessage(raw)}); err == nil {
			t.Errorf("accepted %s=%s", key, raw)
		}
	}
}
