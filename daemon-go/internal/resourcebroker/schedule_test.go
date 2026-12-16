package resourcebroker

import (
	"encoding/json"
	"os"
	"testing"
)

// The same fixtures are executed against Rust's scheduler in waku-base.
func TestSchedulingCompatibility(t *testing.T) {
	var cases []struct {
		Name        string         `json:"name"`
		Policy      resourcePolicy `json:"policy"`
		Rows        []reservation  `json:"rows"`
		Observation observation    `json:"observation"`
		Expected    []bool         `json:"expected"`
	}
	data, err := os.ReadFile("testdata/scheduling.json")
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			schedule(c.Rows, c.Policy, c.Observation, 42)
			if len(c.Rows) != len(c.Expected) {
				t.Fatal("invalid fixture")
			}
			for i, row := range c.Rows {
				if got := row.GrantedAt != nil; got != c.Expected[i] {
					t.Errorf("row %d granted = %v, want %v", i, got, c.Expected[i])
				}
			}
		})
	}
}
