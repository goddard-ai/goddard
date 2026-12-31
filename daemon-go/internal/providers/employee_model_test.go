package providers

import "testing"

func TestEmployeeModelPackedEffort(t *testing.T) {
	def := "medium"
	catalog := []Model{{ID: "example", ReasoningEfforts: []ModelOption{{ID: "low"}}}, {ID: "example-plus", ReasoningEfforts: []ModelOption{{ID: "high"}, {ID: "medium"}, {ID: "xhigh"}}, DefaultReasoningEffort: &def}}
	for _, tc := range []struct{ explicit, want string }{{"", "xhigh"}, {"default", "medium"}, {"high", "high"}, {"low", ""}} {
		var input *string
		if tc.explicit != "" {
			input = &tc.explicit
		}
		id, effort, err := EmployeeModel(catalog, "codex", "example-plus-extra-high", input)
		if tc.want == "" {
			if err == nil {
				t.Fatal("unsupported explicit effort accepted")
			}
		} else if err != nil || id != "example-plus" || effort == nil || *effort != tc.want {
			t.Fatal("wrong model or reasoning effort", tc, err)
		}
	}
	if _, _, err := EmployeeModel(catalog, "codex", "missing", nil); err == nil {
		t.Fatal("unknown model accepted")
	}
}
