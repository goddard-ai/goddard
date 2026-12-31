package boss

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestEmployeePersonaPrefix(t *testing.T) {
	raw := json.RawMessage(`{"employeePersonaId":"base","personaId":"owner","personas":[{"id":"base","name":"Renamed","markdown":"base responsibilities"},{"id":"special","name":"Employee","markdown":"assigned text","pinnedFiles":["not-assigned"]},{"id":"owner","markdown":"secret role"}],"employees":[{"sessionId":"worker","supervisorId":"leader","personaId":"special","identity":{"name":"Name"},"jobTitle":"Review","workGoal":"assistant","pinnedFiles":["docs/readme"],"permissions":{"bucketIds":["shared"],"computerUse":true},"ticket":{"generation":2,"project":"/fixture"},"assignmentKind":"research"}]}`)
	prefix, err := EmployeePersonaPrefix(raw, "worker", "leader", 2)
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{"<boss-persona>\nbase responsibilities\n\nAdditional role — Employee:\n\nassigned text", "docs/readme", "Project context: /fixture.", `"bucketIds":["shared"]`, `"computerUse":true`, "Research only", "Work read-only."} {
		if !strings.Contains(prefix, want) {
			t.Fatal("missing", want)
		}
	}
	if strings.Contains(prefix, "not-assigned") || strings.Contains(prefix, "secret role") {
		t.Fatal("unassigned grant leaked")
	}
	if _, err = EmployeePersonaPrefix(raw, "worker", "leader", 3); err == nil {
		t.Fatal("stale generation")
	}
	if _, err = EmployeePersonaPrefix(raw, "worker", "other", 2); err == nil {
		t.Fatal("wrong supervisor")
	}
	var roster promptRoster
	if err = json.Unmarshal(raw, &roster); err != nil {
		t.Fatal(err)
	}
	if got := roster.employeeInstructions("base"); got != "base responsibilities" {
		t.Fatal(got)
	}
	if got := roster.employeeInstructions("owner"); strings.Contains(got, "secret role") || !strings.Contains(got, "cannot apply") {
		t.Fatal(got)
	}
	if got := roster.employeeInstructions("missing"); !strings.Contains(got, "unavailable") {
		t.Fatal(got)
	}
}

func TestPlanningPersonaPrefix(t *testing.T) {
	raw := json.RawMessage(`{"sessionId":"chat","personaId":"owner","personas":[{"id":"owner","markdown":"Boss instructions"}],"planning":[{"sessionId":"draft","idea":"Design","planFile":"plans/new.md"},{"sessionId":"approved","planFile":"plans/old.md","finalizedAt":1}]}`)
	for task, want := range map[string]string{"draft": "your role is product designer", "approved": "finalized and frozen", "chat": "Temporary user obligations"} {
		prefix, err := CoordinatorPersonaPrefix(raw, task, "/boss/files")
		if err != nil || !strings.Contains(prefix, want) || !strings.Contains(prefix, "Boss instructions") {
			t.Fatalf("%s: %v %s", task, err, prefix)
		}
		if task != "chat" && (!strings.Contains(prefix, "/boss/files/plans/") || !strings.Contains(prefix, "Project context: /boss/workspace") || strings.Contains(prefix, instructionGuidance)) {
			t.Fatalf("wrong planner context: %s", prefix)
		}
	}
	if _, err := CoordinatorPersonaPrefix(raw, "employee", "/boss/files"); err == nil {
		t.Fatal("employee received coordinator authority")
	}
}
