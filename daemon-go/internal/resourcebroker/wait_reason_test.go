package resourcebroker

import (
	"encoding/json"
	"os"
	"testing"
)

func TestWaitReasonCompatibility(t *testing.T) {
	var cases []struct {
		Name        string         `json:"name"`
		Rows        []reservation  `json:"rows"`
		Position    int            `json:"position"`
		Policy      resourcePolicy `json:"policy"`
		Observation observation    `json:"observation"`
		External    []string       `json:"external"`
		Expected    string         `json:"expected"`
	}
	data, err := os.ReadFile("testdata/wait_reasons.json")
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			got := waitReason(c.Rows[c.Position], c.Position, c.Rows, c.Policy, c.Observation, c.External, fixtureProcesses{})
			if got != c.Expected {
				t.Fatalf("got %q, want %q", got, c.Expected)
			}
		})
	}
}
