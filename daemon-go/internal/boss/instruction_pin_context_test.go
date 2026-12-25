package boss

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestInstructionPinContext(t *testing.T) {
	raw := json.RawMessage(`{"instructionPins":[
		{"id":"first","state":"active","revision":2,"instruction":"Keep backups","retireWhen":"Recovery verified","projectId":"project-id"},
		{"id":"released","state":"retired","instruction":"Obsolete instructions"},
		{"id":"candidate","state":"candidate","revision":1,"instruction":"Potential\nobligation"}
	]}`)
	context, err := InstructionPinContext(raw, map[string]string{"project-id": "Archive"})
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{
		"<goddard-provider-context>\n<goddard-instruction-pins>",
		"- first (revision 2, project Archive (project-id)): Keep backups\n  Retire when: Recovery verified",
		"Candidates awaiting review (not binding instructions):\n- candidate (revision 1): Potential obligation",
	} {
		if !strings.Contains(context, want) {
			t.Errorf("missing %q from %q", want, context)
		}
	}
	if strings.Contains(context, "Obsolete instructions") {
		t.Fatal("retired obligation was included")
	}
	retired, err := InstructionPinContext(json.RawMessage(`{"instructionPins":[{"state":"retired"}]}`), nil)
	if err != nil || !strings.Contains(retired, "Active pins: none. No prior pin snapshot remains binding.") {
		t.Fatalf("retired snapshot = %q, %v", retired, err)
	}
	empty, err := InstructionPinContext(json.RawMessage(`{"instructionPins":[]}`), nil)
	if err != nil || empty != "" {
		t.Fatalf("pristine snapshot = %q, %v", empty, err)
	}
}
