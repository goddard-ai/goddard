package boss

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type composerControl struct {
	Reason    *string `json:"reason"`
	Successor *string `json:"successorId"`
	Resumes   bool    `json:"resumes"`
}

type composerEmployee struct {
	SessionID, State, PersonaID string
	Expired                     bool
	Identity                    struct{ Name string }
}

type composerAttempt struct {
	EmployeeID                           *string
	ExecutionReleased, WorkspaceReleased bool
}

// Compute controls from the roster and chain history, never from a cached
// employeePromptControls field. The last assignment of an employee wins
// within each chain, and the latest assigned successor supersedes it.
func composerControls(raw json.RawMessage) (map[string]composerControl, error) {
	var state struct {
		Employees, RetiredEmployees []composerEmployee
		EmployeePersonaID           *string
		PersonaID                   string
		Personas                    []struct{ ID string }
		Chains                      []struct {
			Status string
			Steps  []struct{ Attempts []composerAttempt }
		}
	}
	if err := json.Unmarshal(raw, &state); err != nil {
		return nil, err
	}
	controls := map[string]composerControl{}
	names := map[string]int{}
	personas := map[string]bool{}
	for _, p := range state.Personas {
		personas[p.ID] = true
	}
	for _, e := range state.Employees {
		names[e.Identity.Name]++
	}
	block := func(id, reason string, successor *string) {
		c := controls[id]
		c.Reason = &reason
		c.Successor = successor
		controls[id] = c
	}
	employees := append(state.Employees, state.RetiredEmployees...)
	for i, e := range employees {
		id, err := wireuuid.Normalize(e.SessionID)
		if err != nil {
			return nil, err
		}
		if _, ok := controls[id]; ok {
			return nil, errors.New("duplicate Boss employee")
		}
		employees[i].SessionID = id
		controls[id] = composerControl{Resumes: e.Expired || e.State == "expired"}
		if e.State == "finishing" {
			block(id, "This employee is finishing. Wait for it to settle before sending a message.", nil)
		}
	}
	for _, chain := range state.Chains {
		seen := map[string]bool{}
		var successor *string
		for i := len(chain.Steps) - 1; i >= 0; i-- {
			attempts := chain.Steps[i].Attempts
			for j := len(attempts) - 1; j >= 0; j-- {
				a := attempts[j]
				if a.EmployeeID == nil {
					continue
				}
				id, err := wireuuid.Normalize(*a.EmployeeID)
				if err != nil {
					return nil, err
				}
				if seen[id] {
					continue
				}
				seen[id] = true
				if c, ok := controls[id]; ok && c.Reason == nil {
					switch {
					case successor != nil:
						block(id, "This employee has been replaced by a later chain attempt.", successor)
					case c.Resumes && !(a.ExecutionReleased && a.WorkspaceReleased):
						block(id, "This employee is still releasing its execution or workspace. Wait before resuming it.", nil)
					case chain.Status == "pausing" || chain.Status == "cancelling":
						block(id, "The chain is stopping this employee. Wait before sending a message.", nil)
					}
				}
				if successor == nil {
					successor = &id
				}
			}
		}
	}
	for i, e := range employees {
		id := e.SessionID
		own := 0
		if i < len(state.Employees) {
			own = 1
		}
		if c := controls[id]; !c.Resumes || c.Reason != nil {
			continue
		}
		switch {
		case names[e.Identity.Name] > own:
			block(id, "This employee's name has been reused. Message the new employee instead.", nil)
		case state.EmployeePersonaID == nil:
			block(id, "Choose the Employee base persona in Settings → Boss → Personas before resuming this employee.", nil)
		case e.PersonaID == state.PersonaID || !personas[e.PersonaID]:
			block(id, "This employee's assigned persona is unavailable. Choose an employee persona before resuming it.", nil)
		}
	}
	return controls, nil
}

// ProjectComposerControls updates the detached client view without changing
// the persisted snapshot. Caller scoping removes unrelated control entries.
func ProjectComposerControls(raw json.RawMessage) (json.RawMessage, error) {
	controls, err := composerControls(raw)
	if err != nil {
		return nil, err
	}
	doc, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	if len(controls) == 0 {
		delete(doc, "employeePromptControls")
	} else {
		doc["employeePromptControls"], err = json.Marshal(controls)
		if err != nil {
			return nil, err
		}
	}
	return json.Marshal(doc)
}

// ControlPrompt is supervisor input. It never confers the composer's human
// capacity exemption, even when submitted by a desktop client.
type ControlPrompt struct {
	Sender, ID, Prompt, Delivery string
	JobTitle                     *string
}
