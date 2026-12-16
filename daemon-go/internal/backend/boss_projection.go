package backend

import (
	"context"
	"encoding/json"
	"errors"
)

// EmployeeSelection is the validated live Boss state needed to project a
// queued employee. The Boss service remains responsible for lifecycle and
// ticket ownership; this is not a persisted Boss record decoder.
type EmployeeSelection struct {
	Lifecycle string
	Ticket    *SelectionTicket
}

type SelectionTicket struct {
	Provider        string
	Model           string
	ReasoningEffort *string
}

// EmployeeLookup must read the authoritative live Boss state and return a
// detached snapshot. A nil employee means the session is not an employee.
type EmployeeLookup func(context.Context, string) (*EmployeeSelection, error)

// BossProjection projects queued or dispatching ticket settings onto the
// response copy; it must never change the session's stored selection.
func BossProjection(lookup EmployeeLookup) func(context.Context, string, map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	return func(ctx context.Context, id string, session map[string]json.RawMessage) (map[string]json.RawMessage, error) {
		if lookup == nil {
			return nil, errors.New("Boss employee lookup is unavailable")
		}
		employee, err := lookup(ctx, id)
		if err != nil {
			return nil, err
		}
		if employee == nil {
			return session, nil
		}
		switch employee.Lifecycle {
		case "queued", "dispatching":
			if employee.Ticket == nil {
				return session, nil
			}
			out := make(map[string]json.RawMessage, len(session))
			for key, value := range session {
				out[key] = append(json.RawMessage(nil), value...)
			}
			out["provider"], _ = json.Marshal(employee.Ticket.Provider)
			out["model"], _ = json.Marshal(employee.Ticket.Model)
			if employee.Ticket.ReasoningEffort == nil {
				delete(out, "reasoning_effort")
			} else {
				out["reasoning_effort"], _ = json.Marshal(*employee.Ticket.ReasoningEffort)
			}
			return out, nil
		case "working", "finishing", "expired":
			return session, nil
		default:
			return nil, errors.New("invalid Boss employee lifecycle")
		}
	}
}
