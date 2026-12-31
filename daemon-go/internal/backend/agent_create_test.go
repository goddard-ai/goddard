package backend

import (
	"encoding/json"
	"testing"
)

func TestAgentChildSelection(t *testing.T) {
	var parent map[string]json.RawMessage
	if err := json.Unmarshal([]byte(`{"provider":"codex","model":"fixture","reasoning_effort":"high","runtime_mode":"ask","environment":"local"}`), &parent); err != nil {
		t.Fatal(err)
	}
	selection := func(extra string) (string, string, string, error) {
		selected, child, err := selectAgentChild(json.RawMessage(`{"type":"agentCreateSession","workspace":"local","project":"/fixture","prompt":"hello"`+extra+`}`), parent)
		if err == nil {
			err = applyChildTraits(selected, &child, nil)
		}
		return child.Mode, child.Model, child.Effort, err
	}
	if mode, model, effort, err := selection(""); err != nil || mode != "ask" || model != "fixture" || effort != "high" {
		t.Fatalf("inheritance: %q %q %q %v", mode, model, effort, err)
	}
	for _, extra := range []string{`,"provider":"claude"`, `,"model":"default","reasoningEffort":""`} {
		if mode, model, effort, err := selection(extra); err != nil || mode != "ask" || model != "" || effort != "" {
			t.Fatalf("default handling: %q %q %q %v", mode, model, effort, err)
		}
	}
	for _, extra := range []string{`,"title":"  "`, `,"provider":"unknown"`, `,"model":"auto","provider":"codex"`, `,"serviceTier":"fast"`} {
		if _, _, _, err := selection(extra); err == nil {
			t.Errorf("accepted unsupported selection %s", extra)
		}
	}
	if mode, _, _, err := selection(`,"runtimeMode":"fullAccess","environment":"cloud"`); err != nil || mode != "ask" {
		t.Fatalf("request overrode inherited access: %s %v", mode, err)
	}
	for _, extra := range []string{"", `,"baseBranch":" "`, `,"baseBranch":"--help"`} {
		if _, _, err := selectAgentChild(json.RawMessage(`{"type":"agentCreateSession","workspace":"worktree","project":"/fixture","prompt":"hello"`+extra+`}`), parent); err == nil {
			t.Fatalf("invalid worktree accepted %s", extra)
		}
	}
	for _, environment := range []string{`"sandbox"`, `"cloud"`, `{"kind":"sandbox"}`} {
		parent["environment"] = json.RawMessage(environment)
		if _, _, _, err := selection(""); err == nil {
			t.Errorf("lost access posture %s", environment)
		}
	}
}

func TestClientAgentChildWithoutSender(t *testing.T) {
	for _, tc := range []struct {
		extra string
		valid bool
	}{
		{"", false},
		{`,"provider":"codex","runtimeMode":"fullAccess"`, true},
		{`,"model":"auto"`, true},
		{`,"model":"auto","provider":"codex"`, false},
	} {
		_, child, err := selectAgentChild(json.RawMessage(`{"type":"agentCreateSession","workspace":"local","project":"/fixture","prompt":"hello"`+tc.extra+`}`), nil)
		if (err == nil) != tc.valid {
			t.Errorf("%s: %v", tc.extra, err)
		}
		if err == nil && (child.Sender != "" || child.Mode != "autoAcceptEdits") {
			t.Errorf("unexpected sender or mode: %q %q", child.Sender, child.Mode)
		}
	}
}
