//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// ModelChange binds a pending provider restart to the assignment it replaces.
// Recovery uses this decision even if the catalog has changed since acceptance.
type ModelChange struct {
	IdleSourceModel string `json:"idleSourceModel,omitempty"`
	IdleRetune      bool   `json:"idleRetune,omitempty"`
	Source          string `json:"source,omitempty"`
	Generation      uint64 `json:"generation"`
	Provider        string `json:"provider"`
	Model           string `json:"model"`
	Effort          string `json:"effort,omitempty"`
	Held            string `json:"held,omitempty"`
	Pending         string `json:"pending,omitempty"`
}

var ErrExpiredModel = errors.New("expired employee needs a new admission")
var ErrQueuedModel = errors.New("queued employee needs a shell edit")

func (g *PromptAuthorityGate) BeginModelChange(ctx context.Context, db *sql.DB, caller, task, source, provider, model string, effort *string) error {
	change := ModelChange{Source: source, Provider: provider, Model: model}
	if effort != nil {
		change.Effort = *effort
	}
	err := g.editEmployee(ctx, db, caller, task, func(conn *sql.Conn, state, employee planFields) error {
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return err
		}
		if expired {
			return ErrExpiredModel
		}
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
		if err != nil || current != source {
			return errors.New("employee source provider changed")
		}
		if err = validateEmployeeProvider(employee, provider); err != nil {
			return err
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
		var running, idle bool
		var savedModel sql.NullString
		if err = conn.QueryRowContext(ctx, `SELECT coalesce(json_extract(d.data,'$.turns[#-1].status')='running',0), s.status='idle',s.model FROM sessions s JOIN session_details d ON d.session_id=s.id WHERE s.id=? AND s.provider=? AND s.boss_managed=1 AND s.archived_at IS NULL`, task, source).Scan(&running, &idle, &savedModel); err != nil {
			return err
		}
		if !running {
			prior, err := continuityRequired[string](ticket, "model")
			if err != nil || !idle || prior == "" || !savedModel.Valid || savedModel.String != prior || change.Pending != "" {
				return errors.New("employee has no running turn to reconfigure")
			}
			change.IdleRetune = source == provider && prior == model
			if !change.IdleRetune {
				change.IdleSourceModel = prior
			}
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
	if change.IdleRetune || change.IdleSourceModel != "" {
		prior, err := continuityRequired[string](ticket, "model")
		samePair := change.Provider == provider && change.Model == prior
		expected := change.IdleSourceModel
		if change.IdleRetune {
			expected = change.Model
		}
		if err != nil || prior != expected || change.IdleRetune != samePair || pending != "" {
			return nil, errors.New("idle employee selection changed during retirement")
		}
	}
	if json.Unmarshal(employee["modelTransition"], &stored) != nil || stored != change || change.Model == "" || !storage.StableProviderSupported(change.Provider) || generation != change.Generation || provider != change.PreviousProvider() || held != change.Held || pending != change.Pending || string(employee["state"]) != `"working"` || string(employee["cancelled"]) == "true" {
		return nil, errors.New("employee assignment changed during model retirement")
	}
	return ticket, nil
}

// FinishModelChangeInTransaction publishes the shell and replacement ticket
// together after the old runtime has retired. An idle effort edit retains
// the assignment and starts no turn until the next prompt.
func (l *PromptAuthorityLease) FinishModelChangeInTransaction(ctx context.Context, conn *sql.Conn, task, providerLabel string, change ModelChange) error {
	return l.editEmployeeInTransaction(ctx, conn, "", task, func(conn *sql.Conn, state, employee planFields) error {
		ticket, err := change.ticket(employee)
		if err != nil {
			return err
		}
		if change.IdleRetune {
			delete(employee, "modelTransition")
			delete(ticket, "reasoningEffort")
			if change.Effort != "" {
				ticket["reasoningEffort"], _ = json.Marshal(change.Effort)
			}
			employee["ticket"], err = json.Marshal(ticket)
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

		return change.requeue(state, employee, ticket, task, providerLabel, session, false)
	})
}

// ReviveModelInTransaction checks the prior role and workspace before reopening
// the assignment. A never-started employee keeps the original brief.
func (l *PromptAuthorityLease) ReviveModelInTransaction(ctx context.Context, conn *sql.Conn, caller, task, providerLabel string, change ModelChange) error {
	return l.editEmployeeInTransaction(ctx, conn, caller, task, func(conn *sql.Conn, state, employee planFields) error {
		if employeeRestartPending(employee) || string(employee["workGoal"]) == `"assistant"` {
			return errors.New("employee model is unavailable")
		}
		raw, err := json.Marshal(state)
		if err != nil {
			return err
		}
		controls, err := composerControls(raw)
		if err != nil {
			return err
		}
		control := controls[task]
		if control.Reason != nil {
			return errors.New(*control.Reason)
		}
		if !control.Resumes {
			return errors.New("employee is no longer expired")
		}
		binding, err := FindChainBinding(raw, task)
		if err != nil {
			return err
		}
		if binding != nil && caller != "" {
			return errors.New("chain attempts requeue through chain controls; direct resume requires a human")
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return err
		}
		prior, err := continuityRequired[string](ticket, "provider")
		if err != nil || prior != change.Source {
			return errors.New("employee source provider changed")
		}
		if err = validateEmployeeProvider(employee, change.Provider); err != nil {
			return err
		}
		if continuityPresent(ticket["reservation"]) || continuityPresent(ticket["pendingReservation"]) || continuityPresent(employee["resourceRelease"]) {
			return errors.New("employee resources are still being released")
		}
		session, err := storage.ReadComposerResume(ctx, conn, task)
		if err != nil {
			return err
		}
		var count uint32
		if continuityPresent(ticket["resumeCount"]) {
			if err = json.Unmarshal(ticket["resumeCount"], &count); err != nil {
				return err
			}
		}
		if count < math.MaxUint32 {
			count++
		}
		ticket["resumeCount"], _ = json.Marshal(count)
		cause := "finished"
		if continuityPresent(employee["expiry"]) {
			expiry, err := continuityObject(employee["expiry"])
			if err != nil {
				return err
			}
			cause, err = continuityRequired[string](expiry, "cause")
			if err != nil {
				return err
			}
		}
		ticket["lastResumedCause"], _ = json.Marshal(cause)
		if session.Started {
			delete(ticket, "pendingPrompts")
		}
		return change.requeue(state, employee, ticket, task, providerLabel, session, true)
	})
}

func (change ModelChange) requeue(state, employee, ticket planFields, task, providerLabel string, session storage.ComposerResume, expired bool) error {
	delete(ticket, "reasoningEffort")
	delete(ticket, "serviceTier")
	delete(ticket, "contextWindow")
	ticket["provider"], _ = json.Marshal(change.Provider)
	ticket["model"], _ = json.Marshal(change.Model)
	label := providerLabel + " " + change.Model
	if change.Effort != "" {
		ticket["reasoningEffort"], _ = json.Marshal(change.Effort)
		if !expired {
			label += " at " + change.Effort + " effort"
		}
	}
	prefix := "You were interrupted — your supervisor"
	if expired {
		prefix = "Your supervisor"
	}
	prompt := fmt.Sprintf("%s changed your model configuration to %s. Verify the state of your partial work and continue where it left off.", prefix, label)
	// Switching an idle employee to another capacity pool still requires
	// admission, but only a turn that was interrupted needs a continuation.
	if change.IdleSourceModel != "" {
		prompt = ""
	}
	prior := ticket["pendingPrompts"]
	if !session.Started {
		var err error
		prompt, err = continuityRequired[string](ticket, "prompt")
		if err != nil {
			return err
		}
	}
	if _, err := requeueEmployeeTicket(state, employee, ticket, task, prompt, session, uint64(time.Now().Unix()), true); err != nil {
		return err
	}
	if !session.Started && continuityPresent(prior) {
		ticket["pendingPrompts"] = prior
	}
	var err error
	employee["ticket"], err = json.Marshal(ticket)
	return err
}

// Older pending decisions were restricted to the original provider.
func (change ModelChange) PreviousProvider() string {
	if change.Source == "" {
		return change.Provider
	}
	return change.Source
}
