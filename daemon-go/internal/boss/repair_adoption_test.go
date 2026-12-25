package boss

import "testing"

func TestRepairAdoptionChecksCapturedOwnerAndRevision(t *testing.T) {
	const root = "20000000-0000-4000-8000-000000000001"
	const owner = "20000000-0000-4000-8000-000000000002"
	const recipient = "20000000-0000-4000-8000-000000000003"
	const supervisor = "20000000-0000-4000-8000-000000000004"
	const outcome = "20000000-0000-4000-8000-000000000005"
	raw := []byte(`{"employees":[
		{"sessionId":"` + root + `","supervisorId":"` + supervisor + `","expired":true,"ticket":{}},
		{"sessionId":"` + owner + `","supervisorId":"` + supervisor + `","expired":true,"ticket":{"workspace":"adopt","project":"/project","adoptWorktree":"/worktree","outcomeId":"` + outcome + `"},"assignment":{"outcomeId":"` + outcome + `"}}
	],"chains":[{"currentStep":0,"request":{"outcomeId":"` + outcome + `"},"steps":[{"definition":{"projectId":"20000000-0000-4000-8000-000000000006"},"attempts":[
		{"employeeId":"` + root + `","executionReleased":true,"workspaceReleased":true,"workspace":"/worktree"},
		{"employeeId":"` + recipient + `","dispatchId":"20000000-0000-4000-8000-000000000007","startingRevision":"fixture-head","retryWorkspaceLineage":{"owners":["` + root + `","` + owner + `"]}}
	]}]}]}`)
	got, err := repairAdoptionExpectationFor(raw, recipient, owner, nil)
	if err != nil || got == nil || got.Revision != "fixture-head" || len(got.Repairs) != 1 || got.RootWorkspace != "/worktree" {
		t.Fatalf("expectation=%+v err=%v", got, err)
	}
	if got, err = repairAdoptionExpectationFor(raw, recipient, root, nil); err == nil || got != nil {
		t.Fatalf("changed owner accepted: %+v %v", got, err)
	}
}

func TestRepairSupervisorMatchesRotationAndPlanning(t *testing.T) {
	const old = "20000000-0000-4000-8000-000000000001"
	const active = "20000000-0000-4000-8000-000000000002"
	const planning = "20000000-0000-4000-8000-000000000003"
	const employee = "20000000-0000-4000-8000-000000000004"
	raw := []byte(`{"sessionId":"` + active + `","planning":[{"sessionId":"` + planning + `"}]}`)
	state, err := continuityObject(raw)
	if err != nil {
		t.Fatal(err)
	}
	journal := &PromptRotationJournal{lineage: map[string]bool{old: true, active: true}}
	match, err := repairSupervisorMatcher(state, journal, old)
	if err != nil || !match(active) || !match(planning) || match(employee) {
		t.Fatalf("rotated Boss supervisor match failed: %v", err)
	}
	match, err = repairSupervisorMatcher(state, journal, employee)
	if err != nil || !match(employee) || match(active) || match(planning) {
		t.Fatalf("ordinary employee authority expanded: %v", err)
	}
}
