package boss

import (
	"encoding/json"
	"errors"
	"os"
	"testing"
)

func TestPlanBindingMatchesRust(t *testing.T) {
	raw, err := os.ReadFile("../../testdata/boss_plan_binding.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Name     string          `json:"name"`
		State    json.RawMessage `json:"state"`
		Employee json.RawMessage `json:"employee"`
		Revival  bool            `json:"revival"`
		Expected *string         `json:"expected"`
	}
	if err := json.Unmarshal(raw, &cases); err != nil || len(cases) == 0 {
		t.Fatalf("bad fixture: %v", err)
	}
	for _, tc := range cases {
		t.Run(tc.Name, func(t *testing.T) {
			err := ValidateEmployeePlanBinding(tc.State, tc.Employee, tc.Revival)
			if tc.Expected == nil {
				if err != nil {
					t.Fatal(err)
				}
				return
			}
			var failure *PlanBindingError
			if !errors.As(err, &failure) || failure.Kind != *tc.Expected {
				t.Fatalf("got %v, want %s", err, *tc.Expected)
			}
		})
	}
}
