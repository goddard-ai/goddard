//go:build darwin || linux

package boss

import (
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestIdleModelChangePreservesParkedWork(t *testing.T) {
	const task = "10000000-0000-4000-8000-000000000001"
	const held = "10000000-0000-4000-8000-000000000002"
	change := ModelChange{Source: "codex", IdleSourceModel: "old", Provider: "codex", Model: "new", Generation: 1, Held: held}
	row := planFields{"state": json.RawMessage(`"working"`), "supervisorId": json.RawMessage(`"` + held + `"`)}
	row["modelTransition"], _ = json.Marshal(change)
	for _, model := range []string{"other", "old"} {
		row["ticket"] = json.RawMessage(`{"generation":1,"provider":"codex","model":"` + model + `","reservation":"` + held + `","prompt":"consumed"}`)
		ticket, err := change.ticket(row)
		if model == "other" {
			if err == nil {
				t.Fatal("retired a changed model")
			}
			continue
		}
		if err != nil {
			t.Fatal(err)
		}
		session := storage.ComposerResume{Started: true, Parked: []struct{ ID, Content string }{{task, "pending request"}}}
		if err = change.requeue(planFields{}, row, ticket, task, "Codex CLI", session, false); err != nil {
			t.Fatal(err)
		}
		raw, err := json.Marshal(row)
		if err != nil {
			t.Fatal(err)
		}
		prompt, _, err := BuildQueuedLaunchPrompt(raw, true, nil)
		if err != nil || prompt != "pending request" || string(ticket["generation"]) != "2" || ticket["reservation"] != nil {
			t.Fatal(prompt, err, string(raw))
		}
	}
}
