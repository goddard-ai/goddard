package boss

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ValidateAssistantLaunch applies the Assistant runtime contract to both
// queued launches and recovery, including tickets imported from Rust.
func ValidateAssistantLaunch(raw json.RawMessage, mode, workspace string) error {
	var employee struct {
		WorkGoal      string
		BossAuthority bool
		Assignment    json.RawMessage
		Ticket        struct {
			Provider, Workspace, AssistantPrompt string
		}
	}
	if err := json.Unmarshal(raw, &employee); err != nil {
		return err
	}
	if employee.WorkGoal != "assistant" {
		return nil
	}
	ticket := employee.Ticket
	if employee.BossAuthority || continuityPresent(employee.Assignment) || ticket.Provider != "codex" || mode != "ask" ||
		(workspace != "" && workspace != "local") || (ticket.Workspace != "" && ticket.Workspace != "local") {
		return errors.New("Boss Assistant requires a local read-only Codex runtime")
	}
	if _, err := wireuuid.Normalize(ticket.AssistantPrompt); err != nil {
		return errors.New("Boss Assistant requires an originating user prompt")
	}
	return nil
}
