package storage

import (
	"encoding/json"
	"testing"
)

func TestMergeSessionDetailKeepsNewerConfigurationAndActivation(t *testing.T) {
	var skeleton, detail map[string]json.RawMessage
	if json.Unmarshal([]byte(`{"provider":"codex","runtime_mode":"auto","metadata_revision":1,"config_activation":{"generation":1,"revision":100},"boss_managed":true,"planning":{"planFile":"p","idea":"i","label":{"key":"k"},"finalizedAt":9}}`), &skeleton) != nil || json.Unmarshal([]byte(`{"provider":"claude","runtime_mode":"ask","model":"new","metadata_revision":2,"config_activation":{"generation":2,"revision":1},"planning":{"planFile":"new","idea":"new","label":{"key":"new"}},"history_generation":3}`), &detail) != nil {
		t.Fatal("invalid fixture")
	}
	merged, err := mergeSessionDetail(skeleton, detail, nil)
	if err != nil {
		t.Fatal(err)
	}
	var result map[string]any
	encoded, _ := json.Marshal(merged)
	if err := json.Unmarshal(encoded, &result); err != nil {
		t.Fatal(err)
	}
	if result["provider"] != "claude" || result["runtime_mode"] != "ask" || result["model"] != "new" || result["boss_managed"] != true || result["history_generation"] != float64(3) {
		t.Fatalf("merge: %s", encoded)
	}
	activation := result["config_activation"].(map[string]any)
	planning := result["planning"].(map[string]any)
	if activation["generation"] != float64(2) || planning["planFile"] != "p" || planning["finalizedAt"] != float64(9) {
		t.Fatalf("merge: %s", encoded)
	}
	if string(merged["messages"]) != "[]" {
		t.Fatalf("empty messages: %s", merged["messages"])
	}
}

func TestMergeSessionDetailRestoresGoalWithoutOverwritingLiveGoal(t *testing.T) {
	for _, tc := range []struct{ name, current, stored, want string }{
		{"cold placeholder", `null`, `{"objective":"saved","status":"active"}`, `saved`},
		{"current goal", `{"objective":"live","status":"active"}`, `{"objective":"saved","status":"active"}`, `live`},
		{"cleared stored goal", `null`, `null`, ``},
	} {
		t.Run(tc.name, func(t *testing.T) {
			skeleton := map[string]json.RawMessage{"provider": json.RawMessage(`"codex"`), "runtime_mode": json.RawMessage(`"ask"`), "thread_goal": json.RawMessage(tc.current)}
			detail := map[string]json.RawMessage{"provider": json.RawMessage(`"codex"`), "runtime_mode": json.RawMessage(`"ask"`), "thread_goal": json.RawMessage(tc.stored)}
			got, err := mergeSessionDetail(skeleton, detail, nil)
			if err != nil {
				t.Fatal(err)
			}
			var value struct {
				Objective string `json:"objective"`
			}
			if raw := got["thread_goal"]; len(raw) > 0 && json.Unmarshal(raw, &value) != nil {
				t.Fatalf("invalid goal: %s", raw)
			}
			if value.Objective != tc.want {
				t.Fatalf("goal = %q, want %q", value.Objective, tc.want)
			}
		})
	}
}
