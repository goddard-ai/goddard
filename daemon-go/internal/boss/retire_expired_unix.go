//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
)

type retirementRecord struct {
	State, WorkGoal                                        string
	Expired, NeedsAttention                                bool
	ExpiredAt                                              *uint64
	ResourceRelease                                        string
	PermissionTransition, ModelTransition, WorkspaceChange *json.RawMessage
	Ticket                                                 struct{ PendingResources *json.RawMessage }
}

func (r retirementRecord) due(now uint64) bool {
	if !(r.Expired || r.State == "expired") || r.NeedsAttention || r.ExpiredAt == nil || now < *r.ExpiredAt {
		return false
	}
	// These recovery passes operate on the active roster. Let them finish
	// before moving the record out of reach.
	if r.ResourceRelease != "" || r.PermissionTransition != nil || r.ModelTransition != nil || r.WorkspaceChange != nil || r.Ticket.PendingResources != nil {
		return false
	}
	age := now - *r.ExpiredAt
	switch r.WorkGoal {
	case "goal":
		return age > 24*60*60
	case "", "actor", "errand", "assistant":
		return age >= 60*60
	default:
		return false
	}
}

// RetireExpired moves the roster record only. All session data, grants and
// assignment history remain available for transcript reads and resurrection.
func (g *PromptAuthorityGate) RetireExpired(ctx context.Context, db *sql.DB, observed json.RawMessage, now uint64) error {
	var preview struct{ Employees []retirementRecord }
	if err := json.Unmarshal(observed, &preview); err != nil {
		return err
	}
	for _, row := range preview.Employees {
		if row.due(now) {
			return g.retireExpired(ctx, db, now)
		}
	}
	return nil
}

func (g *PromptAuthorityGate) retireExpired(ctx context.Context, db *sql.DB, now uint64) error {
	lease, err := g.TryObserve()
	if err != nil {
		return err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	return queueAttemptTransaction(ctx, conn, func() error {
		// The employee may have been resumed or flagged since the scheduler read it.
		raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil || len(raw) == 0 {
			return err
		}
		state, err := continuityObject(raw)
		if err != nil {
			return err
		}
		employees, err := continuityArray(state, "employees")
		if err != nil {
			return err
		}
		retired, err := continuityArray(state, "retiredEmployees")
		if err != nil {
			return err
		}
		keep := employees[:0]
		for _, entry := range employees {
			var row retirementRecord
			if err = json.Unmarshal(entry, &row); err != nil {
				return err
			}
			if row.due(now) {
				retired = append(retired, entry)
			} else {
				keep = append(keep, entry)
			}
		}
		if len(keep) == len(employees) {
			return nil
		}
		if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
			return err
		}
		state["employees"], _ = json.Marshal(keep)
		state["retiredEmployees"], _ = json.Marshal(retired)
		next, err := json.Marshal(state)
		if err != nil {
			return err
		}
		_, err = lease.SaveSnapshotInTransaction(ctx, conn, &revision, next)
		return err
	})
}
