//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"slices"
	"time"
)

type employeeGrants struct {
	Buckets      []string `json:"bucketIds"`
	Integrations []string `json:"integrationIds"`
	Summon       bool     `json:"summonEmployees"`
	Computer     bool     `json:"computerUse"`
}

func (p *employeeGrants) clamp(parent employeeGrants) {
	p.Buckets = slices.DeleteFunc(p.Buckets, func(id string) bool { return !slices.Contains(parent.Buckets, id) })
	p.Integrations = slices.DeleteFunc(p.Integrations, func(id string) bool { return !slices.Contains(parent.Integrations, id) })
	p.Summon = p.Summon && parent.Summon
	p.Computer = p.Computer && parent.Computer
}

func permissionEdit(root string, state, employee planFields, caller string, changes json.RawMessage) (changed, capabilities bool, err error) {
	var before employeeGrants
	if continuityPresent(employee["permissions"]) {
		if err = json.Unmarshal(employee["permissions"], &before); err != nil {
			return
		}
	}
	next := employeeGrants{Buckets: slices.Clone(before.Buckets), Integrations: slices.Clone(before.Integrations), Summon: before.Summon, Computer: before.Computer}
	overrides, err := continuityObject(changes)
	if err != nil {
		return false, false, err
	}
	for key, raw := range overrides {
		if !continuityPresent(raw) {
			continue
		}
		switch key {
		case "bucketIds":
			next.Buckets, err = personaStrings(overrides, key)
			for _, id := range next.Buckets {
				if !knownPersonaBucket(root, id) {
					return false, false, errors.New("unknown memory bucket")
				}
			}
		case "integrationIds":
			next.Integrations, err = personaStrings(overrides, key)
		case "computerUse":
			err = json.Unmarshal(raw, &next.Computer)
		case "summonEmployees":
			err = json.Unmarshal(raw, &next.Summon)
		default:
			return false, false, errors.New("unknown employee permission")
		}
		if err != nil {
			return false, false, err
		}
	}
	if caller != "" {
		parent, err := lookupAssignmentEmployee(state, caller, false)
		if err != nil {
			return false, false, err
		}
		if parent != nil {
			authority, err := bossBoolDefault(parent, "bossAuthority")
			if err != nil {
				return false, false, err
			}
			if !authority {
				var ceiling employeeGrants
				if err = json.Unmarshal(parent["permissions"], &ceiling); err != nil {
					return false, false, err
				}
				next.clamp(ceiling)
			}
		}
	}
	capabilities = before.Computer != next.Computer || !slices.Equal(before.Integrations, next.Integrations)
	changed = capabilities || before.Summon != next.Summon || !slices.Equal(before.Buckets, next.Buckets)
	if !changed {
		return false, false, nil
	}
	if next.Buckets == nil {
		next.Buckets = []string{}
	}
	if next.Integrations == nil {
		next.Integrations = []string{}
	}
	employee["permissions"], err = json.Marshal(next)
	return
}

// A changed capability revokes the old launch before its host can stop.
// Persist the retirement with the grants so recovery can finish the same
// ticket even if the daemon exits between the two operations.
type permissionTransition struct {
	PlanRetryAttempt string `json:"planRetryAttempt,omitempty"`
	Generation       uint64 `json:"generation"`
	Resume           bool   `json:"resume"`
}

func (g *PromptAuthorityGate) SetEmployeePermissions(ctx context.Context, db *sql.DB, caller, task string, changes json.RawMessage, blockers *PlanBlockers) error {
	var blocked *planBlocker
	err := g.editEmployee(ctx, db, caller, task, func(conn *sql.Conn, state, employee planFields) error {
		current, err := lookupAssignmentEmployee(state, task, false)
		if err != nil {
			return err
		}
		if current == nil {
			return errors.New("unknown employee")
		}
		if string(employee["workGoal"]) == `"assistant"` {
			return errors.New("an Assistant's workspace, permissions, provider, and plan are fixed")
		}
		if employeeRestartPending(employee) {
			return errors.New("employee is still retiring its runtime")
		}
		lifecycle, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return err
		}
		switch lifecycle {
		case "dispatching":
			return errors.New("employee is dispatching — retry once it is working")
		case "finishing":
			return errors.New("employee is finishing; summon a fresh employee")
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return err
		}
		changed, capabilities, err := permissionEdit(g.owner.Root(), state, employee, caller, changes)
		if err != nil || !changed || lifecycle == "queued" {
			return err
		}
		bound := continuityPresent(employee["planBinding"]) && string(employee["assignmentKind"]) != `"research"`
		if !bound && (!capabilities || expired) {
			return nil
		}
		if bound && continuityPresent(employee["planReadiness"]) {
			blocked, err = blockChangedAuthority(employee, task)
			if err != nil {
				return err
			}
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return err
		}
		generation, err := continuityRequired[uint64](ticket, "generation")
		if err != nil {
			return err
		}
		transition := permissionTransition{Generation: generation}
		if !bound {
			err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM session_details WHERE session_id=? AND json_extract(data,'$.turns[#-1].status')='running')`, task).Scan(&transition.Resume)
			if err != nil {
				return err
			}
		}
		employee["permissionTransition"], err = json.Marshal(transition)
		return err
	})
	if err == nil && blocked != nil {
		blockers.pending.Store(blocked.ready.Attempt, *blocked)
	}
	return err
}

const continueWithPermissions = "Your supervisor updated your permissions. Verify the state of your partial work and continue under the current grants."

// FinishPermissionChange runs under the task lifecycle lock. Never stop a
// successor based on an earlier reconciliation snapshot.
func (g *PromptAuthorityGate) FinishPermissionChange(ctx context.Context, db *sql.DB, task string, stop func() error, cancel func(string) error) error {
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		return err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return err
	}
	employee, err := lookupAssignmentEmployee(state, task, false)
	if err != nil || !continuityPresent(employee["permissionTransition"]) {
		return err
	}
	var transition permissionTransition
	if err = json.Unmarshal(employee["permissionTransition"], &transition); err != nil {
		return err
	}
	ticket, err := transitionTicket(employee, transition)
	if err != nil {
		return err
	}
	if err = stop(); err != nil {
		return err
	}
	if transition.Resume {
		for _, field := range []string{"reservation", "pendingReservation"} {
			id, err := optionalPlanUUID(ticket, field)
			if err != nil {
				return err
			}
			if id != "" {
				if err = cancel(id); err != nil {
					return err
				}
			}
		}
	}
	return g.editEmployee(ctx, db, "", task, func(conn *sql.Conn, state, employee planFields) error {
		ticket, err := transitionTicket(employee, transition)
		if err != nil {
			return err
		}
		delete(employee, "permissionTransition")
		if !transition.Resume || string(employee["state"]) != `"working"` || string(employee["cancelled"]) == "true" {
			return nil
		}
		session, err := storage.ReadComposerResume(ctx, conn, task)
		if err != nil {
			return err
		}
		// The previous ticket's pending prompts already reached the provider.
		delete(ticket, "pendingPrompts")

		prompt := continueWithPermissions
		retryPlan := transition.PlanRetryAttempt != ""
		if retryPlan {
			prompt = "Retry the same required-plan binding. Preserve existing work; the daemon redelivers the complete approved revision before implementation."
		}
		_, err = requeueEmployeeTicket(state, employee, ticket, task, prompt, session, uint64(time.Now().Unix()), retryPlan)
		if err != nil {
			return err
		}

		employee["ticket"], err = json.Marshal(ticket)
		return err
	})
}

func transitionTicket(employee planFields, expected permissionTransition) (planFields, error) {
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return nil, err
	}
	generation, err := continuityRequired[uint64](ticket, "generation")
	if expected.PlanRetryAttempt != "" {
		attempt, e := blockedPlanAttempt(employee)
		if e != nil || attempt != expected.PlanRetryAttempt || !expected.Resume {
			return nil, errors.New("blocked plan attempt changed before retry")
		}
	}
	var current permissionTransition
	if err != nil || generation != expected.Generation || json.Unmarshal(employee["permissionTransition"], &current) != nil || current != expected {
		return nil, errors.New("employee assignment changed during permission retirement")
	}
	return ticket, nil
}
