//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// NewSummonOutcome is the parent assigned to the new employee in the same
// durable enqueue transaction. The host supplies a fresh identity.
type NewSummonOutcome struct {
	ID, Outcome, SuccessCriteria string
}

// SummonUpdates are committed with the prepared shell and its ticket.
type SummonUpdates struct {
	Outcome    *NewSummonOutcome
	NameCursor *uint64
}

// EnqueueEmployee commits the roster ticket and its prepared task shell in one
// FULL SQLite transaction. The caller holds the employee lifecycle gate and
// publishes the committed shell before waking the scheduler. validate checks
// the caller, persona, workspace and already-resolved assignment contract.
func (l *PromptAuthorityLease) EnqueueEmployee(ctx context.Context, conn *sql.Conn, employee, ticket json.RawMessage, updates SummonUpdates, shell SessionWrite, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (json.RawMessage, error) {
	if l == nil || ctx == nil || conn == nil || shell == nil || validate == nil {
		return nil, errors.New("Boss enqueue authority is unavailable")
	}
	if !l.mu.TryRLock() {
		return nil, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return nil, errors.New("Boss authority lease is closed")
	}
	var queued json.RawMessage
	err := queueAttemptTransaction(ctx, conn, func() error {
		if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
			return err
		}
		raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		state, err := continuityObject(raw)
		if err != nil {
			return err
		}
		now := uint64(time.Now().Unix())
		if updates.NameCursor != nil {
			state["nameCursor"], _ = json.Marshal(*updates.NameCursor)
		}
		newOutcome := updates.Outcome
		validatedState := raw
		if newOutcome != nil {
			if err = appendSummonOutcome(state, *newOutcome, now); err != nil {
				return err
			}
			validatedState, err = json.Marshal(state)
			if err != nil {
				return err
			}
		}
		queued, err = enqueueEmployeeRecord(state, validatedState, employee, ticket, now)
		if err != nil {
			return err
		}
		if newOutcome != nil {
			fields, err := continuityObject(queued)
			if err != nil {
				return err
			}
			assignment, err := continuityObject(fields["assignment"])
			if err != nil {
				return err
			}
			id, err := continuityUUID(assignment, "outcomeId")
			if err != nil || id != newOutcome.ID {
				return errors.New("Boss summon does not serve the new outcome")
			}
			prerequisites, err := continuityArray(assignment, "prerequisites")
			if err != nil || len(prerequisites) != 0 {
				return errors.New("a new task has no sibling assignments to wait on")
			}
		}
		if err = validateAssistantOrigin(ctx, conn, raw, queued); err != nil {
			return err
		}
		if err = queueAttemptValidate(ctx, conn, raw, queued, validate); err != nil {
			return err
		}
		encoded, err := json.Marshal(state)
		if err != nil {
			return err
		}
		next, err := encodeSnapshot(encoded)
		if err != nil {
			return err
		}
		_, err = saveSnapshotUnderTransaction(ctx, conn, &revision, next, shell, true)
		return err
	})
	if err != nil {
		return nil, err
	}
	return queued, nil
}

func enqueueEmployeeRecord(state map[string]json.RawMessage, rawState, rawEmployee, rawTicket json.RawMessage, now uint64) (json.RawMessage, error) {
	employee, err := continuityObject(rawEmployee)
	if err != nil {
		return nil, err
	}
	id, err := continuityUUID(employee, "sessionId")
	if err != nil {
		return nil, err
	}
	supervisor, err := continuityUUID(employee, "supervisorId")
	if err != nil {
		return nil, err
	}
	identity, err := continuityObject(employee["identity"])
	if err != nil {
		return nil, err
	}
	identityID, err := continuityUUID(identity, "id")
	if err != nil || identityID != id {
		return nil, errors.New("Boss employee identity differs from its session")
	}
	name, err := continuityRequired[string](identity, "name")
	if err != nil || strings.TrimSpace(name) == "" {
		return nil, errors.New("Boss employee name is unavailable")
	}
	if err = validateEnqueueName(state, name); err != nil {
		return nil, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil {
		return nil, err
	}
	retired, err := continuityArray(state, "retiredEmployees")
	if err != nil {
		return nil, err
	}
	for _, group := range [][]json.RawMessage{employees, retired} {
		for _, raw := range group {
			prior, err := continuityObject(raw)
			if err != nil {
				return nil, err
			}
			existing, err := continuityUUID(prior, "sessionId")
			if err != nil {
				return nil, err
			}
			if existing == id {
				return nil, errors.New("Boss employee is already registered")
			}
		}
	}
	if err = ValidateEmployeePlanBinding(rawState, rawEmployee, false); err != nil {
		return nil, err
	}
	ticket, err := continuityObject(rawTicket)
	if err != nil {
		return nil, err
	}
	generation, err := continuityRequired[uint64](ticket, "generation")
	if err != nil || generation == 0 || continuityPresent(ticket["reservation"]) || continuityPresent(ticket["pendingReservation"]) {
		return nil, errors.New("invalid new Boss ticket generation or reservation")
	}
	sequence, err := incrementEnqueueCounter(state, "nextSequence")
	if err != nil {
		return nil, err
	}
	ticket["sequence"] = sequence
	employee["state"] = json.RawMessage(`"queued"`)
	employee["expired"] = json.RawMessage(`false`)
	employee["workspaceTransition"] = json.RawMessage(`false`)
	employee["queuedAt"], _ = json.Marshal(now)
	employee["ticket"], err = json.Marshal(ticket)
	if err != nil {
		return nil, err
	}
	group, err := optionalPlanString(ticket, "groupId")
	if err != nil {
		return nil, err
	}
	if group != nil {
		if err = enqueueWaveMember(state, *group, id, supervisor); err != nil {
			return nil, err
		}
	}
	if err = enqueueOutcomeAssignment(state, employee, ticket, id, generation, now); err != nil {
		return nil, err
	}
	record, err := json.Marshal(employee)
	if err != nil {
		return nil, err
	}
	state["employees"], err = json.Marshal(append(employees, record))
	if err != nil {
		return nil, err
	}
	if err = reconcileInstructionPins(state, now); err != nil {
		return nil, err
	}
	if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
		return nil, err
	}
	return record, nil
}

func incrementEnqueueCounter(state map[string]json.RawMessage, key string) (json.RawMessage, error) {
	var value uint64
	var err error
	if _, ok := state[key]; ok {
		value, err = continuityRequired[uint64](state, key)
		if err != nil {
			return nil, err
		}
	}
	if value < math.MaxUint64 {
		value++
	}
	raw, err := json.Marshal(value)
	state[key] = raw
	return raw, err
}

func validateEnqueueName(state map[string]json.RawMessage, name string) error {
	identities := []json.RawMessage{state["identity"]}
	if continuityPresent(state["counsel"]) {
		counsel, err := continuityObject(state["counsel"])
		if err != nil {
			return err
		}
		if continuityPresent(counsel["identity"]) {
			identities = append(identities, counsel["identity"])
		}
	}
	for _, raw := range identities {
		identity, err := continuityObject(raw)
		if err != nil {
			return err
		}
		used, err := continuityRequired[string](identity, "name")
		if err != nil {
			return err
		}
		if strings.ToLower(strings.TrimSpace(name)) == strings.ToLower(strings.TrimSpace(used)) {
			return errors.New("name is already used by Boss or Counsel")
		}
	}
	return nil
}

func enqueueWaveMember(state map[string]json.RawMessage, group, session, supervisor string) error {
	waves, err := continuityArray(state, "waves")
	if err != nil {
		return err
	}
	member, _ := json.Marshal(map[string]string{"sessionId": session})
	for i, raw := range waves {
		wave, err := continuityObject(raw)
		if err != nil {
			return err
		}
		id, err := continuityRequired[string](wave, "id")
		if err != nil {
			return err
		}
		if id != group {
			continue
		}
		members, err := continuityArray(wave, "members")
		if err != nil {
			return err
		}
		delete(wave, "resolvedAt")
		found := false
		for _, raw := range members {
			record, err := continuityObject(raw)
			if err != nil {
				return err
			}
			id, err := continuityUUID(record, "sessionId")
			if err != nil {
				return err
			}
			found = found || id == session
		}
		if !found {
			members = append(members, member)
		}
		wave["members"], _ = json.Marshal(members)
		waves[i], _ = json.Marshal(wave)
		state["waves"], err = json.Marshal(waves)
		return err
	}
	wave, _ := json.Marshal(map[string]any{"id": group, "supervisorId": supervisor, "members": []json.RawMessage{member}})
	state["waves"], err = json.Marshal(append(waves, wave))
	return err
}

func appendSummonOutcome(state map[string]json.RawMessage, outcome NewSummonOutcome, now uint64) error {
	id, err := wireuuid.Normalize(outcome.ID)
	if err != nil || id != outcome.ID {
		return errors.New("invalid new Boss outcome identity")
	}
	title := strings.TrimSpace(outcome.Outcome)
	if title == "" {
		return errors.New("a task needs a title")
	}
	rows, err := continuityArray(state, "outcomes")
	if err != nil {
		return err
	}
	for _, raw := range rows {
		existing, err := continuityObject(raw)
		if err != nil {
			return err
		}
		prior, err := continuityUUID(existing, "id")
		if err != nil {
			return err
		}
		if prior == id {
			return errors.New("Boss outcome identity already exists")
		}
	}
	record, err := json.Marshal(map[string]any{"id": id, "outcome": title, "successCriteria": strings.TrimSpace(outcome.SuccessCriteria),
		"state": "open", "createdAt": now, "lastActivityAt": now})
	if err != nil {
		return err
	}
	state["outcomes"], err = json.Marshal(append(rows, record))
	return err
}

func enqueueOutcomeAssignment(state, employee, ticket map[string]json.RawMessage, session string, generation, now uint64) error {
	outcomeID, err := optionalPlanUUID(ticket, "outcomeId")
	if err != nil {
		return err
	}
	if !continuityPresent(employee["assignment"]) {
		if outcomeID != "" {
			return errors.New("Boss ticket outcome needs a resolved assignment")
		}
		return nil
	}
	assignment, err := continuityObject(employee["assignment"])
	if err != nil {
		return err
	}
	assigned, err := continuityUUID(assignment, "outcomeId")
	if err != nil || assigned != outcomeID {
		return errors.New("Boss ticket outcome differs from the resolved assignment")
	}
	finishes, err := bossBoolDefault(assignment, "finishesOutcome")
	if err != nil {
		return err
	}
	outcomes, err := continuityArray(state, "outcomes")
	if err != nil {
		return err
	}
	for i, raw := range outcomes {
		outcome, err := continuityObject(raw)
		if err != nil {
			return err
		}
		id, err := continuityUUID(outcome, "id")
		if err != nil {
			return err
		}
		if id != outcomeID {
			continue
		}
		status, err := planStringDefault(outcome, "state", "open")
		if err != nil || status != "open" {
			return errors.New("Boss assignment outcome is closed")
		}
		records, err := continuityArray(outcome, "assignments")
		if err != nil {
			return err
		}
		row := map[string]any{"session": session, "generation": generation, "identity": employee["identity"], "finishesOutcome": finishes, "assignedAt": now}
		if continuityPresent(employee["jobTitle"]) {
			row["jobTitle"] = employee["jobTitle"]
		}
		if !finishes && continuityPresent(assignment["afterSuccess"]) {
			row["afterSuccess"] = assignment["afterSuccess"]
		}
		prerequisites, err := continuityArray(assignment, "prerequisites")
		if err != nil {
			return err
		}
		if err = validateAssignmentAdmission(state, outcome, outcomeID, finishes, prerequisites); err != nil {
			return err
		}
		if len(prerequisites) > 0 {
			row["prerequisites"] = prerequisites
		}
		if finishes {
			criteria, err := planStringDefault(outcome, "successCriteria", "")
			if err != nil || strings.TrimSpace(criteria) == "" {
				return errors.New("a finishing assignment requires explicit success criteria")
			}
			intent, err := optionalPlanString(assignment, "afterSuccess")
			if err != nil || (intent != nil && strings.TrimSpace(*intent) != "") {
				return errors.New("a finishing assignment cannot carry follow-up intent")
			}
			outcome["finishingAssignment"], _ = json.Marshal(session)
			delete(outcome, "completionConflict")
		}
		outcome["lastActivityAt"], _ = json.Marshal(now)
		delete(outcome, "unattendedSince")
		encoded, err := json.Marshal(row)
		if err != nil {
			return err
		}
		outcome["assignments"], _ = json.Marshal(append(records, encoded))
		outcomes[i], _ = json.Marshal(outcome)
		state["outcomes"], err = json.Marshal(outcomes)
		return err
	}
	return errors.New("Boss assignment outcome is missing")
}

func validateAssignmentAdmission(state, outcome map[string]json.RawMessage, outcomeID string, finishes bool, prerequisites []json.RawMessage) error {
	finisher, err := optionalPlanUUID(outcome, "finishingAssignment")
	if err != nil {
		return err
	}
	if finisher != "" {
		employee, err := lookupAssignmentEmployee(state, finisher, false)
		if err != nil {
			return err
		}
		if employee != nil {
			expired, err := bossEmployeeExpired(employee)
			if err != nil {
				return err
			}
			cancelled, err := bossBoolDefault(employee, "cancelled")
			if err != nil {
				return err
			}
			if !expired && !cancelled {
				return errors.New("Boss outcome is in its finishing phase")
			}
		}
	}
	if finishes {
		chains, err := continuityArray(state, "chains")
		if err != nil {
			return err
		}
		for _, raw := range chains {
			chain, err := continuityObject(raw)
			if err != nil {
				return err
			}
			reserved, err := bossBoolDefault(chain, "finisherReserved")
			if err != nil {
				return err
			}
			if !reserved {
				continue
			}
			request, err := continuityObject(chain["request"])
			if err != nil {
				return err
			}
			parent, err := continuityUUID(request, "outcomeId")
			if err != nil {
				return err
			}
			if parent == outcomeID {
				return errors.New("Boss outcome has a reserved chain finisher")
			}
		}
	}
	for _, raw := range prerequisites {
		var value string
		if json.Unmarshal(raw, &value) != nil {
			return errors.New("invalid Boss prerequisite identity")
		}
		id, err := wireuuid.Normalize(value)
		if err != nil {
			return err
		}
		employee, err := lookupAssignmentEmployee(state, id, true)
		if err != nil {
			return err
		}
		if employee == nil {
			return errors.New("Boss prerequisite assignment is unknown")
		}
		assignment, err := continuityObject(employee["assignment"])
		if err != nil {
			return errors.New("Boss prerequisite is not an assignment of this outcome")
		}
		parent, err := continuityUUID(assignment, "outcomeId")
		if err != nil || parent != outcomeID {
			return errors.New("Boss prerequisite is not an assignment of this outcome")
		}
		cancelled, err := bossBoolDefault(employee, "cancelled")
		if err != nil {
			return err
		}
		if cancelled {
			return errors.New("Boss prerequisite was cancelled")
		}
	}
	return nil
}

func lookupAssignmentEmployee(state map[string]json.RawMessage, id string, includeRetired bool) (map[string]json.RawMessage, error) {
	groups := []string{"employees"}
	if includeRetired {
		groups = append(groups, "retiredEmployees")
	}
	for _, group := range groups {
		records, err := continuityArray(state, group)
		if err != nil {
			return nil, err
		}
		for _, raw := range records {
			employee, err := continuityObject(raw)
			if err != nil {
				return nil, err
			}
			session, err := continuityUUID(employee, "sessionId")
			if err != nil {
				return nil, err
			}
			if session == id {
				return employee, nil
			}
		}
	}
	return nil, nil
}
