package boss

import (
	"encoding/json"
	"os"
	"testing"
)

func TestAssignmentReadinessMatchesRust(t *testing.T) {
	raw, err := os.ReadFile("../../testdata/boss_assignment_ready.json")
	if err != nil {
		t.Fatal(err)
	}
	var input struct {
		Template map[string]json.RawMessage `json:"template"`
		Cases    []struct {
			Name      string                       `json:"name"`
			Expected  bool                         `json:"expected"`
			Employee  map[string]json.RawMessage   `json:"employee"`
			Employees []map[string]json.RawMessage `json:"employees"`
			Retired   []map[string]json.RawMessage `json:"retiredEmployees"`
			Outcomes  json.RawMessage              `json:"outcomes"`
		} `json:"cases"`
	}
	if err := json.Unmarshal(raw, &input); err != nil || len(input.Cases) == 0 {
		t.Fatalf("invalid fixture: %v", err)
	}
	merge := func(overrides map[string]json.RawMessage) json.RawMessage {
		value := make(map[string]json.RawMessage, len(input.Template)+len(overrides))
		for k, v := range input.Template {
			value[k] = v
		}
		for k, v := range overrides {
			value[k] = v
		}
		result, err := json.Marshal(value)
		if err != nil {
			t.Fatal(err)
		}
		return result
	}
	for _, tc := range input.Cases {
		t.Run(tc.Name, func(t *testing.T) {
			employees, retired := []json.RawMessage{}, []json.RawMessage{}
			for _, item := range tc.Employees {
				employees = append(employees, merge(item))
			}
			for _, item := range tc.Retired {
				retired = append(retired, merge(item))
			}
			state, err := json.Marshal(map[string]any{"employees": employees, "retiredEmployees": retired, "outcomes": tc.Outcomes})
			if err != nil {
				t.Fatal(err)
			}
			ready, err := AssignmentReady(state, merge(tc.Employee))
			if err != nil || ready != tc.Expected {
				t.Fatalf("ready=%v, error=%v; want %v", ready, err, tc.Expected)
			}
		})
	}
}
