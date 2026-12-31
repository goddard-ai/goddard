//go:build darwin || linux

package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type planNotice struct {
	ID, Attempt, RuntimeGeneration string
	Binding                        PlanBinding
	Error                          PlanBindingError
	SupervisorNotifiedAt           *uint64
}
type planReporter struct {
	SessionID    string
	PlanBlockers []planNotice
}
type reportDelivery func(context.Context, storage.BossReport, func(context.Context, *sql.Conn) error) error

// Notices outlive employee credentials and may belong to retired attempts.
// Queue the hidden report and acknowledge it in one transaction.
func (g *PromptAuthorityGate) DeliverPlanBlockers(ctx context.Context, db *sql.DB, snapshot json.RawMessage, live *storage.LiveSessions, deliver reportDelivery) error {
	if !bytes.Contains(snapshot, []byte(`"planBlockers"`)) {
		return nil
	}
	var roster struct{ Employees, RetiredEmployees []planReporter }
	if err := json.Unmarshal(snapshot, &roster); err != nil {
		return err
	}
	var result error
	for _, employee := range append(roster.Employees, roster.RetiredEmployees...) {
		for _, notice := range employee.PlanBlockers {
			if notice.SupervisorNotifiedAt != nil {
				continue
			}
			err := g.deliverPlanNotice(ctx, db, employee.SessionID, notice.ID, live, deliver)
			result = errors.Join(result, err)
		}
	}
	return result
}

func (g *PromptAuthorityGate) deliverPlanNotice(ctx context.Context, db *sql.DB, task, id string, live *storage.LiveSessions, deliver reportDelivery) error {
	lease, err := g.TryObserve()
	if err != nil {
		return err
	}
	defer lease.Close()
	raw, revision, err := ReadSnapshot(ctx, db)
	if err != nil {
		return err
	}
	// Chain terminal disposition owns the single incident for this employee.
	chain, err := FindChainBinding(raw, task)
	if err != nil || chain != nil {
		return err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return err
	}
	for _, group := range []string{"employees", "retiredEmployees"} {
		employees, err := continuityArray(state, group)
		if err != nil {
			return err
		}
		for i, entry := range employees {
			var reporter planReporter
			if err = json.Unmarshal(entry, &reporter); err != nil {
				return err
			}
			if reporter.SessionID != task {
				continue
			}
			employee, err := continuityObject(entry)
			if err != nil {
				return err
			}
			for j, n := range reporter.PlanBlockers {
				if n.ID != id || n.SupervisorNotifiedAt != nil {
					continue
				}
				if n.ID == "" || n.ID != n.Attempt {
					return errors.New("invalid plan blocker identity")
				}
				target, err := blockerTarget(ctx, db, raw, employee)
				if err != nil || target == "" {
					return err
				}
				trigger, name, err := blockerTrigger(live, employee, task, id)
				if err != nil {
					return err
				}
				revisionID := "None"
				if n.Binding.RevisionID != "" {
					revisionID = "Some(" + n.Binding.RevisionID + ")"
				}
				prompt := fmt.Sprintf("Required-plan blocker %s recorded for employee %s (%s), attempt %s, runtime %s, plan %s, approved revision %s: %s. This notice belongs to that attempt; it does not change a replacement attempt's readiness.", id, name, task, n.Attempt, n.RuntimeGeneration, n.Binding.PlanID, revisionID, n.Error.Detail)
				report := storage.BossReport{Target: target, Sender: task, ID: id, Content: prompt, Trigger: trigger}
				return deliver(ctx, report, func(ctx context.Context, conn *sql.Conn) error {
					role, _, err := ReadPromptRolesInTransaction(ctx, conn, target, target)
					if err != nil {
						return err
					}
					if role.BossPrincipal() {
						if err = lease.EnsureCoordinatorInTransaction(ctx, conn, target); err != nil {
							return err
						}
					} else if !role.Employee {
						return ErrCoordinatorUnavailable
					}
					notices, err := continuityArray(employee, "planBlockers")
					if err != nil {
						return err
					}
					notice, err := continuityObject(notices[j])
					if err != nil {
						return err
					}
					notice["supervisorNotifiedAt"], _ = json.Marshal(time.Now().Unix())
					notices[j], _ = json.Marshal(notice)
					employee["planBlockers"], _ = json.Marshal(notices)
					employees[i], _ = json.Marshal(employee)
					state[group], err = json.Marshal(employees)
					if err != nil {
						return err
					}
					return saveRosterObservation(ctx, lease, conn, state, revision)
				})
			}
		}
	}
	return nil
}
