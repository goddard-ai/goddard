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

func TestStableConfigurationNextRevision(t *testing.T) {
	model := "model-a"
	cases := []struct {
		name, provider, requested, revision, effective string
		options                                        StableSessionOptions
		want                                           uint64
		reset, pending, invalid                        bool
	}{
		{"advance beyond effective", "codex", `{}`, `2`, `{"revision":4,"config":{}}`, StableSessionOptions{Model: &model}, 5, false, false, false},
		{"refuse implicit reset", "codex", `{"model":"model-a"}`, `3`, `null`, StableSessionOptions{}, 0, true, false, false},
		{"devin already pending", "devin", `{"provider":"devin","model":"model-a"}`, `3`, `{"revision":2,"config":{}}`, StableSessionOptions{Model: &model}, 0, false, true, false},
		{"revision overflow", "codex", `{}`, `9223372036854775807`, `null`, StableSessionOptions{Model: &model}, 0, false, false, true},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			details := stableInventoryRequests{Requested: json.RawMessage(tc.requested), RequestedRevision: json.RawMessage(tc.revision), Effective: json.RawMessage(tc.effective)}
			revision, reset, pending, err := stableNextConfiguration(tc.provider, tc.options, details)
			if revision != tc.want || reset != tc.reset || pending != tc.pending || (err != nil) != tc.invalid {
				t.Fatalf("revision=%d reset=%v pending=%v err=%v", revision, reset, pending, err)
			}
		})
	}
}
