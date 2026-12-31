//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
)

func editableQueuedTicket(state, employee planFields, task string) (planFields, error) {
	active, err := lookupAssignmentEmployee(state, task, false)
	if err != nil {
		return nil, err
	}
	if active == nil {
		return nil, errors.New("employee is not active")
	}
	expired, err := bossEmployeeExpired(employee)
	if err != nil {
		return nil, err
	}
	cancelled, err := bossBoolDefault(employee, "cancelled")
	if err != nil {
		return nil, err
	}
	if string(employee["workGoal"]) == `"assistant"` {
		return nil, errors.New("an Assistant's workspace, permissions, provider, and plan are fixed")
	}
	if string(employee["state"]) != `"queued"` || employeeRestartPending(employee) || expired || cancelled {
		return nil, errors.New("employee is no longer queued")
	}
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return nil, err
	}
	if continuityPresent(ticket["reservation"]) || continuityPresent(ticket["pendingReservation"]) {
		return nil, errors.New("employee admission is in progress")
	}
	return ticket, nil
}

func (g *PromptAuthorityGate) SetQueuedWorkspace(ctx context.Context, db *sql.DB, caller, task, workspace string, base *string) error {
	if workspace != "local" && workspace != "worktree" {
		return errors.New("adopting a worktree is summon-only")
	}
	if workspace == "worktree" {
		if base == nil {
			return errors.New("worktree workspaces require a base branch")
		}
		branch := strings.TrimSpace(*base)
		if branch == "" || strings.HasPrefix(branch, "-") || strings.ContainsRune(branch, 0) {
			return errors.New("invalid worktree base branch")
		}
		base = &branch
	}
	return g.editEmployee(ctx, db, caller, task, func(conn *sql.Conn, state, employee planFields) error {
		if string(employee["state"]) == `"working"` {
			if _, err := workspaceAssignment(state, employee, task); err != nil {
				return err
			}
			return ErrLiveWorkspace
		}
		ticket, err := editableQueuedTicket(state, employee, task)
		if err != nil {
			return err
		}
		var prepared bool
		if err = conn.QueryRowContext(ctx, `SELECT coalesce(json_extract(workspace,'$.kind'),'local')!='local' OR EXISTS(SELECT 1 FROM messages WHERE session_id=?) FROM sessions WHERE id=? AND boss_managed=1`, task, task).Scan(&prepared); err != nil {
			return err
		}
		if prepared {
			return errors.New("employee workspace is already prepared")
		}
		ticket["workspace"], _ = json.Marshal(workspace)
		delete(ticket, "adoptWorktree")
		delete(ticket, "baseBranch")
		if workspace == "worktree" {
			ticket["baseBranch"], _ = json.Marshal(*base)
		}
		employee["ticket"], err = json.Marshal(ticket)
		return err
	})
}

// SetQueuedModelInTransaction shares the task shell update's transaction. A
// change of capacity pool cannot carry forward a human admission exemption.
func (l *PromptAuthorityLease) SetQueuedModelInTransaction(ctx context.Context, conn *sql.Conn, caller, task, provider, model string, effort *string) error {
	return l.editEmployeeInTransaction(ctx, conn, caller, task, func(_ *sql.Conn, state, employee planFields) error {
		ticket, err := editableQueuedTicket(state, employee, task)
		if err != nil {
			return err
		}
		if err = validateEmployeeProvider(employee, provider); err != nil {
			return err
		}
		priorProvider, err := continuityRequired[string](ticket, "provider")
		if err != nil {
			return err
		}
		priorModel, err := continuityRequired[string](ticket, "model")
		if err != nil {
			return err
		}
		if priorProvider != provider || priorModel != model {
			ticket["humanInteraction"] = json.RawMessage("false")
			delete(ticket, "serviceTier")
			delete(ticket, "contextWindow")
		}
		ticket["provider"], _ = json.Marshal(provider)
		ticket["model"], _ = json.Marshal(model)
		delete(ticket, "reasoningEffort")
		if effort != nil {
			ticket["reasoningEffort"], _ = json.Marshal(*effort)
		}
		employee["ticket"], err = json.Marshal(ticket)
		return err
	})
}

func validateEmployeeProvider(employee planFields, provider string) error {
	if continuityPresent(employee["planBinding"]) && string(employee["assignmentKind"]) != `"research"` && provider != "codex" && provider != "devin" {
		return errors.New("model provider cannot accept the complete approved plan")
	}
	return nil
}
