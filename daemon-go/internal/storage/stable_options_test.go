package storage

import (
	"encoding/json"
	"testing"
)

func TestStableConfigurationConfirmation(t *testing.T) {
	model, effort := "model-a", "high"
	cases := []struct {
		name, requested, revision, effective string
		options                              StableSessionOptions
		want, invalid                        bool
	}{
		{"confirmed", `{"model":"model-a","effort":"high"}`, `3`, `{"revision":3,"config":{"provider":"codex","model":"model-a","effort":"high"}}`, StableSessionOptions{Model: &model, ReasoningEffort: &effort}, true, false},
		{"not yet active", `{"model":"model-a"}`, `3`, `{"revision":2,"config":{"provider":"codex","model":"model-a"}}`, StableSessionOptions{Model: &model}, false, false},
		{"different model", `{}`, `0`, `{"revision":1,"config":{"provider":"codex","model":"other"}}`, StableSessionOptions{Model: &model}, false, false},
		{"reset cannot be confirmed", `{"model":"model-a"}`, `1`, `{"revision":1,"config":{"provider":"codex","model":"model-a"}}`, StableSessionOptions{}, false, false},
		{"unspecified accepts provider default", `{}`, `0`, `{"revision":1,"config":{"provider":"codex","model":"default"}}`, StableSessionOptions{}, true, false},
		{"no activation", `{}`, `0`, `null`, StableSessionOptions{}, false, false},
		{"foreign provider", `{}`, `0`, `{"revision":1,"config":{"provider":"devin"}}`, StableSessionOptions{}, false, false},
		{"invalid revision", `{}`, `null`, `{"revision":1,"config":{"provider":"codex"}}`, StableSessionOptions{}, false, true},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			details := stableInventoryRequests{Requested: json.RawMessage(tc.requested), RequestedRevision: json.RawMessage(tc.revision), Effective: json.RawMessage(tc.effective)}
			got, err := stableConfigurationConfirmed("codex", tc.options, details)
			if got != tc.want || (err != nil) != tc.invalid {
				t.Fatalf("confirmed=%v err=%v", got, err)
			}
		})
	}
}
