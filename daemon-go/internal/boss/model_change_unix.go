//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// ModelChange binds a pending provider restart to the assignment it replaces.
// Recovery uses this decision even if the catalog has changed since acceptance.
type ModelChange struct {
	Generation uint64 `json:"generation"`
	Provider   string `json:"provider"`
	Model      string `json:"model"`
	Effort     string `json:"effort,omitempty"`
	Held       string `json:"held,omitempty"`
	Pending    string `json:"pending,omitempty"`
}

var ErrQueuedModel = errors.New("queued employee needs a shell edit")

func (g *PromptAuthorityGate) BeginModelChange(ctx context.Context, db *sql.DB, caller, task, provider, model string, effort *string) error {
	change := ModelChange{Provider: provider, Model: model}
	if effort != nil {
		change.Effort = *effort
	}
	err := g.editEmployee(ctx, db, caller, task, func(conn *sql.Conn, state, employee planFields) error {
		if string(employee["state"]) == `"queued"` {
			return ErrQueuedModel
		}
		if string(employee["workGoal"]) == `"assistant"` {
			return errors.New("an Assistant's model is fixed")
		}
		active, err := lookupAssignmentEmployee(state, task, false)
		if err != nil {
			return err
		}
		if active == nil {
			return errors.New("employee is not active")
		}
		grant, err := activeEmployeeAssignment(active)
		if err != nil || grant == nil || string(employee["state"]) != `"working"` {
			return errors.New("employee is not working")
		}
		raw, err := json.Marshal(state)
		if err != nil {
			return err
		}
		binding, err := FindChainBinding(raw, task)
		if err != nil {
			return err
		}
		if binding != nil {
			return errors.New("chain employees require chain controls")
		}
		controls, err := composerControls(raw)
		if err != nil {
			return err
		}
		if reason := controls[task].Reason; reason != nil {
			return errors.New(*reason)
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return err
		}
		current, err := continuityRequired[string](ticket, "provider")
		if err != nil || current != provider {
			return errors.New("a running employee requires a provider handoff to change providers")
		}
		change.Generation = grant.generation
		change.Held, err = continuityUUID(ticket, "reservation")
		if err != nil {
			return err
		}
		change.Pending, err = optionalPlanUUID(ticket, "pendingReservation")
		if err != nil {
			return err
		}
		var running bool
		if err = conn.QueryRowContext(ctx, `SELECT coalesce(json_extract(d.data,'$.turns[#-1].status')='running',0) FROM sessions s JOIN session_details d ON d.session_id=s.id WHERE s.id=? AND s.provider=? AND s.boss_managed=1 AND s.archived_at IS NULL`, task, provider).Scan(&running); err != nil {
			return err
		}
		if !running {
			return errors.New("employee has no running turn to reconfigure")
		}
		employee["modelTransition"], err = json.Marshal(change)
		return err
	})
	return err
}

func PendingModelChange(ctx context.Context, db *sql.DB, task string) (*ModelChange, error) {
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		return nil, err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	employee, err := lookupAssignmentEmployee(state, task, false)
	if err != nil || !continuityPresent(employee["modelTransition"]) || string(employee["state"]) != `"working"` || string(employee["cancelled"]) == "true" {
		return nil, err
	}
	var change ModelChange
	if err = json.Unmarshal(employee["modelTransition"], &change); err != nil {
		return nil, err
	}
	if _, err = change.ticket(employee); err != nil {
		return nil, err
	}
	return &change, nil
}

func (change ModelChange) ticket(employee planFields) (planFields, error) {
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return nil, err
	}
	var stored ModelChange
	generation, e1 := continuityRequired[uint64](ticket, "generation")
	provider, e2 := continuityRequired[string](ticket, "provider")
	held, e3 := continuityUUID(ticket, "reservation")
	pending, e4 := optionalPlanUUID(ticket, "pendingReservation")
	if err = errors.Join(e1, e2, e3, e4); err != nil {
		return nil, err
	}
	if json.Unmarshal(employee["modelTransition"], &stored) != nil || stored != change || change.Model == "" || !storage.StableProviderSupported(change.Provider) || generation != change.Generation || provider != change.Provider || held != change.Held || pending != change.Pending || string(employee["state"]) != `"working"` || string(employee["cancelled"]) == "true" {
		return nil, errors.New("employee assignment changed during model retirement")
	}
	return ticket, nil
}

// FinishModelChangeInTransaction publishes the shell and replacement ticket
// together after the old runtime and both reservations have retired.
func (l *PromptAuthorityLease) FinishModelChangeInTransaction(ctx context.Context, conn *sql.Conn, task, providerLabel string, change ModelChange) error {
	return l.editEmployeeInTransaction(ctx, conn, "", task, func(conn *sql.Conn, state, employee planFields) error {
		ticket, err := change.ticket(employee)
		if err != nil {
			return err
		}
		session, err := storage.ReadComposerResume(ctx, conn, task)
		if err != nil {
			return err
		}
		delete(employee, "modelTransition")
		// This working generation consumed its launch prompts. Only parked
		// messages in the session queue still need delivery.
		delete(ticket, "pendingPrompts")

		delete(ticket, "reasoningEffort")
		delete(ticket, "serviceTier")
		delete(ticket, "contextWindow")
		ticket["model"], _ = json.Marshal(change.Model)
		label := providerLabel + " " + change.Model
		if change.Effort != "" {
			ticket["reasoningEffort"], _ = json.Marshal(change.Effort)
			label += " at " + change.Effort + " effort"
		}
		prompt := fmt.Sprintf("You were interrupted — your supervisor changed your model configuration to %s. Verify the state of your partial work and continue where it left off.", label)
		if _, err = requeueEmployeeTicket(state, employee, ticket, task, prompt, session, uint64(time.Now().Unix()), true); err != nil {
			return err
		}
		employee["ticket"], err = json.Marshal(ticket)
		return err
	})
}
