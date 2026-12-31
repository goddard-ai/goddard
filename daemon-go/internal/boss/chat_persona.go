package boss

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"strings"
)

type promptPersona struct {
	ID, Name, Markdown string
	PinnedFiles        []string
}
type CoordinatorRoster struct {
	Counsel   struct{ SessionID string }
	SessionID string
	Planning  []struct {
		SessionID, PlanFile, Idea string
		FinalizedAt               *uint64
	}
}

func (r CoordinatorRoster) PlanFile(task string) string {
	for _, plan := range r.Planning {
		if plan.SessionID == task {
			return plan.PlanFile
		}
	}
	return ""
}

func PlanStorageContext(files, name string) string {
	absolute := filepath.Join(files, name)
	return fmt.Sprintf(planStorage, name, absolute, name, absolute)
}

type promptRoster struct {
	CoordinatorRoster
	PersonaID, EmployeePersonaID string
	Identity                     struct{ Name string }
	Personas                     []promptPersona
}

func (r promptRoster) persona(id string) *promptPersona {
	for i := range r.Personas {
		if id != "" && r.Personas[i].ID == id {
			return &r.Personas[i]
		}
	}
	return nil
}

func personaBlock(instructions, role string, pins []string, project string) string {
	context := ""
	if project != "" {
		context = fmt.Sprintf(projectGuidance, project)
	}
	return fmt.Sprintf("<boss-persona>\n%s\n\n%s\nPinned documents: %s. Read them selectively with `goddard-agent boss file read PATH`.\n%s\n</boss-persona>\n\n", instructions, role, strings.Join(pins, ", "), context)
}

// CoordinatorPersonaPrefix renders the saved coordinator persona from the
// roster revision that the caller will certify when recording the prompt.
func CoordinatorPersonaPrefix(raw json.RawMessage, task, files string) (string, error) {
	var r promptRoster
	if err := json.Unmarshal(raw, &r); err != nil {
		return "", err
	}
	if task == "" || (r.SessionID != task && r.PlanFile(task) == "") {
		return "", errors.New("desktop runtime access requires the active Boss chat")
	}
	p := r.persona(r.PersonaID)
	if p == nil {
		return "", errors.New("active Boss persona is unavailable")
	}
	role := fmt.Sprintf(coordinatorRole, r.Identity.Name, r.PersonaID, files)
	if r.SessionID == task {
		return personaBlock(p.Markdown, role+instructionGuidance, p.PinnedFiles, ""), nil
	}
	for _, plan := range r.Planning {
		if plan.SessionID != task {
			continue
		}
		if plan.FinalizedAt != nil {
			role += fmt.Sprintf(frozenRole, plan.PlanFile)
		} else {
			role += fmt.Sprintf(draftRole, plan.Idea, plan.PlanFile)
		}
		role += "\n" + PlanStorageContext(files, plan.PlanFile)
		return personaBlock(p.Markdown, role, p.PinnedFiles, filepath.Join(filepath.Dir(files), "workspace")), nil
	}
	return "", errors.New("planning session is unavailable")
}

func (r promptRoster) employeeInstructions(id string) string {
	base, custom := r.persona(r.EmployeePersonaID), r.persona(id)
	if id == r.PersonaID || id == r.EmployeePersonaID {
		custom = nil
	}
	if base == nil {
		if custom == nil {
			return ""
		}
		return custom.Markdown
	}
	if custom != nil && strings.TrimSpace(custom.Markdown) != "" {
		return fmt.Sprintf("%s\n\nAdditional role — %s:\n\n%s", base.Markdown, custom.Name, custom.Markdown)
	}
	if id == r.PersonaID {
		return base.Markdown + "\n\nThis employee's assigned role is the Boss persona, which cannot apply to an employee — work from the shared Employee responsibilities and report the role problem to your supervisor."
	}
	if id != r.EmployeePersonaID {
		return fmt.Sprintf("%s\n\nThis employee's assigned custom role (%s) is unavailable — work from the shared Employee responsibilities and report the missing role to your supervisor.", base.Markdown, id)
	}
	return base.Markdown
}

type promptEmployee struct {
	SessionID, SupervisorID, PersonaID, JobTitle, WorkGoal, AssignmentKind string
	BossAuthority                                                          bool
	PinnedFiles                                                            []string
	Identity                                                               struct{ Name string }
	Ticket                                                                 struct {
		Project    string
		Generation uint64
	}
	PlanBinding *struct{ PlanID, OwnerID, RevisionID, ContentDigest string }
	Permissions struct {
		BucketIDs       []string `json:"bucketIds"`
		IntegrationIDs  []string `json:"integrationIds"`
		SummonEmployees bool     `json:"summonEmployees"`
		ComputerUse     bool     `json:"computerUse"`
	}
}

// EmployeePersonaPrefix uses the assignment's frozen permissions and pins,
// alongside the current instructions of its base and assigned personas.
func EmployeePersonaPrefix(raw json.RawMessage, task, supervisor string, generation uint64) (string, error) {
	return employeePrefix(raw, task, &supervisor, generation)
}

// QueuedEmployeePersonaPrefix renders the current assignment. The queue
// consumer revalidates its receipt and roster revision before publication.
func QueuedEmployeePersonaPrefix(raw json.RawMessage, task string) (string, error) {
	return employeePrefix(raw, task, nil, 0)
}

func employeePrefix(raw json.RawMessage, task string, supervisor *string, generation uint64) (string, error) {
	var state struct {
		promptRoster
		Employees []promptEmployee
	}
	if err := json.Unmarshal(raw, &state); err != nil {
		return "", err
	}
	var employee *promptEmployee
	for i := range state.Employees {
		if state.Employees[i].SessionID == task {
			if employee != nil {
				return "", errors.New("ambiguous employee persona")
			}
			employee = &state.Employees[i]
		}
	}
	if employee == nil || supervisor != nil && (employee.SupervisorID != *supervisor || employee.Ticket.Generation != generation) {
		return "", errors.New("employee assignment changed before persona injection")
	}
	instructions := state.employeeInstructions(employee.PersonaID)
	if instructions == "" && state.persona(state.EmployeePersonaID) == nil && state.persona(employee.PersonaID) == nil {
		return "", nil
	}
	finish := employeeErrand
	switch employee.WorkGoal {
	case "actor":
		finish = employeeActor
	case "goal":
		finish = employeeGoal
	case "assistant":
		finish = employeeAssistant
	case "", "errand":
	default:
		return "", errors.New("unknown employee goal")
	}
	grant := ""
	if employee.BossAuthority {
		grant = delegatedAuthority
	}
	permissions := employee.Permissions
	if permissions.BucketIDs == nil {
		permissions.BucketIDs = []string{}
	}
	if permissions.IntegrationIDs == nil {
		permissions.IntegrationIDs = []string{}
	}
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(permissions); err != nil {
		return "", err
	}
	role := fmt.Sprintf(employeeRole, employee.Identity.Name, employee.JobTitle, employee.SupervisorID, strings.TrimSuffix(buf.String(), "\n"), grant, strings.Join(employee.PinnedFiles, ", "), finish)
	switch employee.AssignmentKind {
	case "research":
		role += "\nAssignment: Research only — shared drafts are research material, never implementation authority."
	case "", "implementation":
		if plan := employee.PlanBinding; plan != nil {
			role += fmt.Sprintf("\nAssignment: Implementation bound to plan %s owned by %s, approved revision %s, digest %s. This authority stays fixed for this assignment.", plan.PlanID, plan.OwnerID, plan.RevisionID, plan.ContentDigest)
		}
	default:
		return "", errors.New("unknown employee assignment kind")
	}
	return personaBlock(instructions, role, employee.PinnedFiles, employee.Ticket.Project), nil
}
