package storage

import (
	"encoding/json"
	"testing"
)

func TestAgentQueueWaitsForIdleAndUserResume(t *testing.T) {
	const sender = "10000000-0000-4000-8000-000000000001"
	const message = "10000000-0000-4000-8000-000000000002"
	var queue []map[string]json.RawMessage
	if err := json.Unmarshal([]byte(`[{"id":"`+message+`","content":"hello","created_at":1,"source":{"agent":{"sentBy":"`+sender+`"}}}]`), &queue); err != nil {
		t.Fatal(err)
	}
	prompt := SubmittedPrompt{MessageID: message, Message: "hello", SentByTask: new(string)}
	*prompt.SentByTask = sender
	for _, tc := range []struct {
		name, turns, active string
		ready               bool
	}{
		{name: "idle", turns: `[]`, ready: true},
		{name: "running", turns: `[{"status":"running"}]`, active: "active"},
		{name: "user stopped", turns: `[{"status":"interrupted","interruption":"you"}]`},
		{name: "completed", turns: `[{"status":"completed"}]`, ready: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var turns []map[string]json.RawMessage
			if err := json.Unmarshal([]byte(tc.turns), &turns); err != nil {
				t.Fatal(err)
			}
			err := validateAgentQueueSubmission(prompt, queue, turns, tc.active)
			if (err == nil) != tc.ready {
				t.Fatalf("queue readiness: %v", err)
			}
		})
	}
}
