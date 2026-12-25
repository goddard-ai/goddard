package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type RepairAdoptionExpectation struct {
	Owners                             []string
	Revision, ProjectID, RootWorkspace string
	Repairs                            []RepairAdoptionTicket
}

type RepairAdoptionTicket struct {
	Project, Worktree string
}

// RepairAdoptionExpectationInTransaction reads the captured lineage for the current
// retry. The caller verifies the persisted workspace edges and the checkout
// before transferring ownership in the same transaction.
func (l *PromptAuthorityLease) RepairAdoptionExpectationInTransaction(ctx context.Context, conn *sql.Conn, recipient, source string) (*RepairAdoptionExpectation, error) {
	if l == nil || !l.mu.TryRLock() {
		return nil, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return nil, errors.New("Boss authority lease is closed")
	}
	if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
		return nil, err
	}
	raw, _, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil {
		return nil, err
	}
	return repairAdoptionExpectationFor(raw, recipient, source, l.journal)
}

func repairAdoptionExpectationFor(raw json.RawMessage, recipient, source string, journal *PromptRotationJournal) (*RepairAdoptionExpectation, error) {
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	chains, err := continuityArray(state, "chains")
	if err != nil || len(chains) == 0 {
		return nil, err
	}
	employees := make(map[string]map[string]json.RawMessage)
	for _, group := range []string{"employees", "retiredEmployees"} {
		records, err := continuityArray(state, group)
		if err != nil {
			return nil, err
		}
		for _, raw := range records {
			employee, err := continuityObject(raw)
			if err != nil {
				return nil, err
			}
			id, err := continuityUUID(employee, "sessionId")
			if err != nil {
				return nil, err
			}
			if employees[id] == nil {
				employees[id] = employee
			}
		}
	}
	requestID, err := optionalPlanUUID(employees[recipient], "requestId")
	if err != nil {
		return nil, err
	}
	for _, rawChain := range chains {
		chain, err := continuityObject(rawChain)
		if err != nil {
			return nil, err
		}
		steps, err := continuityArray(chain, "steps")
		if err != nil {
			return nil, err
		}
		index, err := continuityRequired[uint64](chain, "currentStep")
		if err != nil || index >= uint64(len(steps)) {
			return nil, errors.New("invalid current repair chain step")
		}
		step, err := continuityObject(steps[index])
		if err != nil {
			return nil, err
		}
		attempts, err := continuityArray(step, "attempts")
		if err != nil {
			return nil, err
		}
		if len(attempts) == 0 {
			continue
		}
		attempt, err := continuityObject(attempts[len(attempts)-1])
		if err != nil {
			return nil, err
		}
		id, err := optionalPlanUUID(attempt, "employeeId")
		if err != nil {
			return nil, err
		}
		dispatch, err := continuityUUID(attempt, "dispatchId")
		if err != nil {
			return nil, err
		}
		if id != recipient && dispatch != requestID {
			continue
		}
		if !continuityPresent(attempt["retryWorkspaceLineage"]) {
			return nil, nil
		}
		return validateRepairAdoption(raw, state, chain, step, attempts[:len(attempts)-1], attempt, employees, source, journal)
	}
	return nil, nil
}

func validateRepairAdoption(rawState json.RawMessage, state, chain, step map[string]json.RawMessage, prior []json.RawMessage, attempt map[string]json.RawMessage, employees map[string]map[string]json.RawMessage, source string, journal *PromptRotationJournal) (*RepairAdoptionExpectation, error) {
	lineage, err := continuityObject(attempt["retryWorkspaceLineage"])
	if err != nil {
		return nil, err
	}
	owners, err := continuityRequired[[]string](lineage, "owners")
	if err != nil || len(owners) < 2 {
		return nil, errors.New("repair lineage has no repair owner")
	}
	seen := make(map[string]bool)
	for i, id := range owners {
		owners[i], err = wireuuid.Normalize(id)
		if err != nil || seen[owners[i]] {
			return nil, errors.New("invalid repair ownership lineage")
		}
		seen[owners[i]] = true
	}
	if owners[len(owners)-1] != source {
		return nil, errors.New("repair worktree owner changed since retry")
	}
	definition, err := continuityObject(step["definition"])
	if err != nil {
		return nil, err
	}
	project, err := continuityUUID(definition, "projectId")
	if err != nil {
		return nil, err
	}
	request, err := continuityObject(chain["request"])
	if err != nil {
		return nil, err
	}
	outcome, err := continuityUUID(request, "outcomeId")
	if err != nil {
		return nil, err
	}
	var rootWorkspace string
	for i := len(prior) - 1; i >= 0; i-- {
		record, err := continuityObject(prior[i])
		if err != nil {
			return nil, err
		}
		id, err := optionalPlanUUID(record, "employeeId")
		if err != nil {
			return nil, err
		}
		if id != owners[0] {
			continue
		}
		execution, err := bossBoolDefault(record, "executionReleased")
		if err != nil {
			return nil, err
		}
		workspace, err := bossBoolDefault(record, "workspaceReleased")
		if err != nil {
			return nil, err
		}
		if execution && workspace {
			rootWorkspace, err = continuityRequired[string](record, "workspace")
			if err != nil {
				return nil, err
			}
			break
		}
	}
	if rootWorkspace == "" {
		return nil, errors.New("repair lineage has no released attempt root")
	}
	rootSupervisor, err := continuityUUID(employees[owners[0]], "supervisorId")
	if err != nil {
		return nil, err
	}
	sameSupervisor, err := repairSupervisorMatcher(state, journal, rootSupervisor)
	if err != nil {
		return nil, err
	}
	repairs := make([]RepairAdoptionTicket, 0, len(owners)-1)
	for i, id := range owners {
		employee := employees[id]
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return nil, err
		}
		transition, err := bossBoolDefault(employee, "workspaceTransition")
		if err != nil {
			return nil, err
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return nil, err
		}
		if !expired || transition || continuityPresent(ticket["reservation"]) || continuityPresent(ticket["pendingReservation"]) {
			return nil, errors.New("repair owner still has execution or admission claims")
		}
		if i != 0 {
			supervisor, err := continuityUUID(employee, "supervisorId")
			if err != nil || !sameSupervisor(supervisor) {
				return nil, errors.New("repair owner answers to a different supervisor")
			}
			binding, err := FindChainBinding(rawState, id)
			if err != nil || binding != nil {
				return nil, errors.New("repair owner is bound to a chain attempt")
			}
			kind, err := continuityRequired[string](ticket, "workspace")
			if err != nil || kind != "adopt" {
				return nil, errors.New("repair owner ticket did not adopt its worktree")
			}
			project, err := continuityRequired[string](ticket, "project")
			if err != nil {
				return nil, err
			}
			worktree, err := continuityRequired[string](ticket, "adoptWorktree")
			if err != nil {
				return nil, err
			}
			repairs = append(repairs, RepairAdoptionTicket{Project: project, Worktree: worktree})
			assignment, err := continuityObject(employee["assignment"])
			if err != nil {
				return nil, err
			}
			assigned, err := continuityUUID(assignment, "outcomeId")
			if err != nil {
				return nil, err
			}
			ticketOutcome, err := continuityUUID(ticket, "outcomeId")
			if err != nil || assigned != outcome || ticketOutcome != outcome {
				return nil, errors.New("repair owner is outside the chain outcome")
			}
		}
	}
	revision, err := continuityRequired[string](attempt, "startingRevision")
	if err != nil || revision == "" {
		return nil, errors.New("repair source revision is unavailable")
	}
	return &RepairAdoptionExpectation{Owners: owners, Revision: revision, ProjectID: project, RootWorkspace: rootWorkspace, Repairs: repairs}, nil
}

func repairSupervisorMatcher(state map[string]json.RawMessage, journal *PromptRotationJournal, root string) (func(string) bool, error) {
	main, err := optionalPlanUUID(state, "sessionId")
	if err != nil {
		return nil, err
	}
	plans, err := continuityArray(state, "planning")
	if err != nil {
		return nil, err
	}
	principals := map[string]bool{}
	if main != "" {
		principals[main] = true
	}
	for _, raw := range plans {
		plan, err := continuityObject(raw)
		if err != nil {
			return nil, err
		}
		id, err := continuityUUID(plan, "sessionId")
		if err != nil {
			return nil, err
		}
		principals[id] = true
	}
	rotated := journal != nil && len(journal.lineage) > 1 && journal.lineage[root]
	bossSupervised := principals[root] || rotated
	return func(candidate string) bool {
		return candidate == root || (bossSupervised && (principals[candidate] || (rotated && journal.lineage[candidate])))
	}, nil
}
