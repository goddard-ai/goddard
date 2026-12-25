package boss

import (
	"encoding/json"
	"fmt"
	"strings"
)

// InstructionPinContext renders the full current snapshot. An empty active
// list is necessary when an earlier prompt may contain a retired obligation.
func InstructionPinContext(raw json.RawMessage, projectNames map[string]string) (string, error) {
	var roster struct {
		InstructionPins []struct {
			ID, State, Instruction, RetireWhen string
			Revision                           uint64
			ProjectID                          *string
		}
	}
	if err := json.Unmarshal(raw, &roster); err != nil {
		return "", err
	}
	if len(roster.InstructionPins) == 0 {
		return "", nil
	}
	var active, candidates strings.Builder
	var candidateCount int
	for _, pin := range roster.InstructionPins {
		switch pin.State {
		case "active":
			scope := "all projects"
			if pin.ProjectID != nil {
				name, ok := projectNames[*pin.ProjectID]
				scope = "project " + *pin.ProjectID
				if ok {
					runes := []rune(name)
					scope = fmt.Sprintf("project %s (%s)", string(runes[:min(len(runes), 80)]), *pin.ProjectID)
				}
			}
			fmt.Fprintf(&active, "- %s (revision %d, %s): %s\n  Retire when: %s\n", pin.ID, pin.Revision, scope, pin.Instruction, pin.RetireWhen)
		case "candidate":
			candidateCount++
			if candidateCount <= 4 {
				preview := []rune(strings.ReplaceAll(pin.Instruction, "\n", " "))
				text := string(preview[:min(len(preview), 250)])
				if len(preview) > 250 {
					text += " […]"
				}
				fmt.Fprintf(&candidates, "- %s (revision %d): %s\n", pin.ID, pin.Revision, text)
			}
		case "retired", "superseded":
		default:
			return "", fmt.Errorf("invalid instruction pin state %q", pin.State)
		}
	}
	if active.Len() == 0 {
		active.WriteString("Active pins: none. No prior pin snapshot remains binding.\n")
	}
	if candidateCount > 0 {
		active.WriteString("Candidates awaiting review (not binding instructions):\n")
		active.WriteString(candidates.String())
		if candidateCount > 4 {
			fmt.Fprintf(&active, "%d more candidates; inspect with `goddard-agent boss instructions list`.\n", candidateCount-4)
		}
	}
	return "<goddard-provider-context>\n<goddard-instruction-pins>\n" +
		"This is the current instruction-pin snapshot and supersedes all earlier pin snapshots. Only pins listed as active here remain binding. Temporary user obligations complement personas and memory buckets. Apply active pins within their stated scope; keep them active until their retirement condition has evidence. Carry applicable constraints when delegating work. Manage pins with `goddard-agent boss instructions --help`.\n" +
		active.String() + "</goddard-instruction-pins>\n</goddard-provider-context>\n\n", nil
}
