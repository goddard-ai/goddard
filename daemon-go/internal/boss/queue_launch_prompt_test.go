package boss

import (
	"encoding/json"
	"testing"
)

func TestBuildQueuedLaunchPrompt(t *testing.T) {
	const supervisor = "20000000-0000-4000-8000-000000000002"
	owner := "previous owner"
	for _, tc := range []struct {
		name, ticket, want string
		revival            bool
		adopted            *string
	}{
		{"fresh", `{"prompt":"first","pendingPrompts":[" ","second"]}`, "first\n\n \n\nsecond", false, nil},
		{"revival", `{"prompt":"first","pendingPrompts":[" ","second"]}`, "first\n\nsecond", true, nil},
		{"adopted", `{"prompt":"first"}`, "first\n\nThis workspace was adopted from previous owner, a finished employee — its uncommitted work is still in the checkout. Continue it; do not reset or clean anything you did not make.", false, &owner},
	} {
		t.Run(tc.name, func(t *testing.T) {
			employee := json.RawMessage(`{"supervisorId":"` + supervisor + `","ticket":` + tc.ticket + `}`)
			got, sender, err := BuildQueuedLaunchPrompt(employee, tc.revival, tc.adopted)
			if err != nil || got != tc.want || sender != supervisor {
				t.Fatalf("prompt=%q supervisor=%q err=%v", got, sender, err)
			}
		})
	}
}
