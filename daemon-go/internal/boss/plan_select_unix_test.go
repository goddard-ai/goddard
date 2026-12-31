//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	"os"
	"testing"
)

func TestSelectPlanBinding(t *testing.T) {
	raw, err := os.ReadFile("../../testdata/boss_plan_binding.json")
	if err != nil {
		t.Fatal(err)
	}
	var fixtures []struct {
		Name     string
		State    json.RawMessage
		Employee struct {
			PlanBinding PlanBinding
			ItemID      string
		}
	}
	if err = json.Unmarshal(raw, &fixtures); err != nil {
		t.Fatal(err)
	}
	approved := fixtures[0]
	name, plan, item := "a.md", approved.Employee.PlanBinding.PlanID, approved.Employee.ItemID
	for _, ref := range []*string{&name, &plan, nil} {
		got, err := SelectPlanBinding(approved.State, ref, &plan, &item, nil)
		if err != nil || got == nil || *got != approved.Employee.PlanBinding {
			t.Fatalf("binding %v: %v", got, err)
		}
	}
	other := "10000000-0000-4000-8000-000000000099"
	for _, tc := range []struct {
		name                string
		ref, attached, item *string
		want                string
	}{
		{"approved", &name, &other, nil, "conflict"},
		{"approved", nil, nil, &item, "item"},
		{"approved", nil, &other, nil, "missingPlan"},
		{"done item", &name, nil, &item, "item"},
		{"closed plan", &name, nil, nil, "lifecycle"},
		{"unapproved", &name, nil, nil, "unapproved"},
		{"legacy approval", &name, nil, nil, "legacyApproval"},
	} {
		var state json.RawMessage
		for _, fixture := range fixtures {
			if fixture.Name == tc.name {
				state = fixture.State
				break
			}
		}
		_, err := SelectPlanBinding(state, tc.ref, tc.attached, tc.item, nil)
		var rejected *PlanBindingError
		if !errors.As(err, &rejected) || rejected.Kind != tc.want {
			t.Fatalf("%s expected %s got %v", tc.name, tc.want, err)
		}
	}
}
