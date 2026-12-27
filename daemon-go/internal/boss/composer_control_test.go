package boss

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestComposerControlProjection(t *testing.T) {
	const a = "10000000-0000-4000-8000-000000000001"
	const b = "10000000-0000-4000-8000-000000000002"
	const c = "10000000-0000-4000-8000-000000000003"
	doc := json.RawMessage(`{
 "employeePromptControls":{"stale":{"reason":"stale"}},
 "employees":[{"sessionId":"` + b + `","state":"working"},{"sessionId":"` + c + `","state":"finishing"}],
 "retiredEmployees":[{"sessionId":"` + a + `","state":"expired"}],
 "chains":[{"status":"pausing","steps":[{"attempts":[{"employeeId":"` + a + `"},{"employeeId":"` + c + `"}]},{"attempts":[{},{"employeeId":"` + b + `"}]}]}]}`)
	projected, err := ProjectComposerControls(doc)
	if err != nil {
		t.Fatal(err)
	}
	var view struct{ EmployeePromptControls map[string]composerControl }
	if err = json.Unmarshal(projected, &view); err != nil {
		t.Fatal(err)
	}
	controls := view.EmployeePromptControls
	if len(controls) != 3 || !controls[a].Resumes || controls[a].Successor == nil || *controls[a].Successor != b {
		t.Fatal("stale or missing successor")
	}
	for id, reason := range map[string]string{a: "replaced", b: "stopping", c: "finishing"} {
		if controls[id].Reason == nil || !strings.Contains(*controls[id].Reason, reason) {
			t.Fatal(id, reason)
		}
	}
}

func TestComposerResumeRequiresReleaseAndPersona(t *testing.T) {
	const id = "10000000-0000-4000-8000-000000000001"
	for _, tc := range []struct{ fields, reason string }{
		{`"chains":[{"steps":[{"attempts":[{"employeeId":"` + id + `","executionReleased":true}]}]}]`, "releasing"},
		{`"employees":[{"sessionId":"10000000-0000-4000-8000-000000000002","identity":{"name":"same"}}]`, "reused"},
		{`"personas":[]`, "base persona"},
		{`"employeePersonaId":"p"`, "unavailable"},
		{`"employeePersonaId":"p","personas":[{"id":"p"}]`, ""},
	} {
		controls, err := composerControls(json.RawMessage(`{"retiredEmployees":[{"sessionId":"` + id + `","identity":{"name":"same"},"personaId":"p","expired":true}],` + tc.fields + `}`))
		if err != nil {
			t.Fatal(err)
		}
		reason := controls[id].Reason
		if !controls[id].Resumes || (reason == nil) != (tc.reason == "") || reason != nil && !strings.Contains(*reason, tc.reason) {
			t.Fatal("resume check", tc.reason)
		}
	}
}
