//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

var ErrLiveWorkspace = errors.New("employee workspace requires runtime retirement")

// WorkspaceChange names the exact prepared checkout and assignment. A retry
// after host retirement must never create another worktree.
type WorkspaceChange struct {
	Project    string `json:"project"`
	From       string `json:"from"`
	Path       string `json:"path"`
	Name       string `json:"name,omitempty"`
	Base       string `json:"base,omitempty"`
	Generation uint64 `json:"generation"`
	Held       string `json:"held"`
	Pending    string `json:"pending,omitempty"`
}

func workspaceAssignment(state, employee planFields, task string) (WorkspaceChange, error) {
	var move WorkspaceChange
	if string(employee["workGoal"]) == `"assistant"` {
		return move, errors.New("an Assistant's workspace is fixed")
	}
	current, err := lookupAssignmentEmployee(state, task, false)
	if err != nil || current == nil || string(employee["state"]) != `"working"` {
		return move, errors.New("employee is not working")
	}
	grant, err := activeEmployeeAssignment(current)
	if err != nil || grant == nil || continuityPresent(employee["resourceRelease"]) {
		return move, errors.New("employee assignment unavailable")
	}
	raw, err := json.Marshal(state)
	if err != nil {
		return move, err
	}
	chain, err := FindChainBinding(raw, task)
	if err != nil {
		return move, err
	}
	if chain != nil {
		return move, errors.New("chain employee workspaces move through chain controls")
	}
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return move, err
	}
	move.Generation = grant.generation
	move.Project, err = continuityRequired[string](ticket, "project")
	if err != nil {
		return move, err
	}
	move.Held, err = continuityUUID(ticket, "reservation")
	if err != nil {
		return move, err
	}
	move.Pending, err = optionalPlanUUID(ticket, "pendingReservation")
	return move, err
}

func (g *PromptAuthorityGate) BeginWorkspaceChange(ctx context.Context, db *sql.DB, caller, task string, move WorkspaceChange) error {
	return g.editEmployee(ctx, db, caller, task, func(conn *sql.Conn, state, employee planFields) error {
		assignment, err := workspaceAssignment(state, employee, task)
		if err != nil {
			return err
		}
		if assignment.Project != move.Project {
			return errors.New("employee project changed before move")
		}
		assignment.Path, assignment.From, assignment.Name, assignment.Base = move.Path, move.From, move.Name, move.Base
		if err = assignment.validate(); err != nil {
			return err
		}
		employee["workspaceChange"], err = json.Marshal(assignment)
		employee["workspaceTransition"] = json.RawMessage("true")
		return err
	})
}

func (move WorkspaceChange) validate() error {
	local := move.Path == move.Project && move.Name == "" && move.Base == ""
	worktree := move.Path != move.Project && move.Name != "" && move.Base != ""
	if !filepath.IsAbs(move.Project) || !filepath.IsAbs(move.From) || !filepath.IsAbs(move.Path) ||
		move.From == move.Path || !(local || worktree) {
		return errors.New("invalid prepared employee workspace")
	}
	return nil
}

func PendingWorkspaceChange(ctx context.Context, db *sql.DB, task string) (*WorkspaceChange, error) {
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		return nil, err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	employee, err := lookupAssignmentEmployee(state, task, false)
	if err != nil || !continuityPresent(employee["workspaceChange"]) || string(employee["workspaceTransition"]) != "true" {
		return nil, err
	}
	var move WorkspaceChange
	if err = json.Unmarshal(employee["workspaceChange"], &move); err != nil {
		return nil, err
	}
	if _, err = move.ticket(employee); err != nil {
		return nil, err
	}
	return &move, nil
}

func (move WorkspaceChange) ticket(employee planFields) (planFields, error) {
	if err := move.validate(); err != nil {
		return nil, err
	}
	var current WorkspaceChange
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return nil, err
	}
	generation, e1 := continuityRequired[uint64](ticket, "generation")
	project, e2 := continuityRequired[string](ticket, "project")
	held, e3 := continuityUUID(ticket, "reservation")
	pending, e4 := optionalPlanUUID(ticket, "pendingReservation")
	if err = errors.Join(e1, e2, e3, e4); err != nil {
		return nil, err
	}
	if json.Unmarshal(employee["workspaceChange"], &current) != nil || current != move || string(employee["workspaceTransition"]) != "true" || generation != move.Generation || held != move.Held || pending != move.Pending || project != move.Project || string(employee["state"]) != `"working"` || string(employee["cancelled"]) == "true" {
		return nil, errors.New("employee changed during workspace move")
	}
	return ticket, nil
}

const workspaceContinuation = "Continue the job you were assigned."

func (l *PromptAuthorityLease) FinishWorkspaceChangeInTransaction(ctx context.Context, conn *sql.Conn, task string, move WorkspaceChange) error {
	return l.editEmployeeInTransaction(ctx, conn, "", task, func(conn *sql.Conn, state, employee planFields) error {
		ticket, err := move.ticket(employee)
		if err != nil {
			return err
		}
		session, err := storage.ReadComposerResume(ctx, conn, task)
		if err != nil {
			return err
		}
		delete(employee, "workspaceChange")
		employee["workspaceTransition"] = json.RawMessage("false")
		delete(ticket, "adoptWorktree")
		delete(ticket, "baseBranch")
		delete(ticket, "pendingPrompts")
		ticket["workspace"] = json.RawMessage(`"local"`)
		if move.Name != "" {
			ticket["workspace"] = json.RawMessage(`"worktree"`)
			ticket["baseBranch"], _ = json.Marshal(move.Base)
		}
		ticket["workspaceMovedFrom"], _ = json.Marshal(move.From)
		if _, err = requeueEmployeeTicket(state, employee, ticket, task, "", session, uint64(time.Now().Unix()), false); err != nil {
			return err
		}
		// Keep daemon instructions separate from all parked and newly
		// appended prompts, even if their text happens to match.
		ticket["prompt"], _ = json.Marshal(workspaceContinuation)
		employee["ticket"], err = json.Marshal(ticket)
		return err
	})
}

// WorkspaceLaunchContext uses the actual provider working directory and the
// previous checkout recorded by the move. Confirmation consumes the marker.
func WorkspaceLaunchContext(raw json.RawMessage, task string, launch *EmployeeLaunch) (string, error) {
	state, err := continuityObject(raw)
	if err != nil {
		return "", err
	}
	employee, err := lookupAssignmentEmployee(state, task, false)
	if err != nil {
		return "", err
	}
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return "", err
	}
	if !continuityPresent(ticket["workspaceMovedFrom"]) {
		return "", nil
	}
	from, err := continuityRequired[string](ticket, "workspaceMovedFrom")
	if err != nil || !filepath.IsAbs(from) || !filepath.IsAbs(launch.Workspace) || from == launch.Workspace {
		return "", errors.New("invalid workspace continuation")
	}
	if launch.Brief == workspaceContinuation {
		launch.Hidden = true
	} else if visible, ok := strings.CutPrefix(launch.Brief, workspaceContinuation+"\n\n"); ok {
		launch.VisibleBrief = visible
	} else {
		return "", errors.New("workspace continuation is missing")
	}
	return fmt.Sprintf("Your supervisor moved this session to a different workspace — your working directory is now %s. Treat it as the project root: read and write files only under it. The checkout it ran in before, %s, still exists — absolute paths recorded earlier in this conversation point there, and anything you left uncommitted stayed behind.\n\n", launch.Workspace, from), nil
}
