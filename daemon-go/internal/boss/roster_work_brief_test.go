package boss

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestRosterWorkBriefPrioritizesPendingDecisions(t *testing.T) {
	raw := json.RawMessage(`{"employees":[
		{"sessionId":"worker","jobTitle":"Audit","identity":{"name":"Pat"},"state":"expired"},
		{"sessionId":"other","jobTitle":"Old work","state":"expired"}
	],"outcomes":[
		{"id":"waiting","outcome":"Wait for review","state":"open","createdAt":100,"waiting":{"type":"dependency"}},
		{"id":"decision","outcome":"Decide next step","state":"open","createdAt":1,"handoffs":[
			{"id":"pending","assignment":"worker","intent":"Review evidence"},
			{"id":"resolved","assignment":"other","resolution":{}}
		]}
	]}`)
	brief, err := RosterWorkBrief(raw, nil, 100)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(brief, "## Tasks\n  - \"Decide next step\" — needs attention") ||
		!strings.Contains(brief, "handoff pending pending — Pat (Audit) · intent: Review evidence") ||
		!strings.Contains(brief, "\"Wait for review\" — waiting") ||
		!strings.Contains(brief, "Pat (Audit) — idle — finished") ||
		strings.Contains(brief, "Old work") || strings.Contains(brief, "handoff resolved") {
		t.Fatalf("unexpected work brief: %s", brief)
	}
}
