//go:build darwin || linux

package boss

import (
	"bytes"
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"math"
	"strconv"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ChainStartingObservation distinguishes a recorded start from a replay or a
// parent-unavailable pause. ParentUnavailable never authorizes a launch.
type ChainStartingObservation struct{ Changed, Replayed, ParentUnavailable bool }

// ObserveChainStartingInTransaction records the Rust Starting observation
// after the employee's dispatch intent committed. The caller holds the same
// employee lifecycle gate and Boss lease, and an immediate FULL-synchronous
// transaction through commit. validate must read only, validate the complete
// Boss state and verify the exact employee, reservation, and runtime authority.
// A successful return is not provider acceptance; recheck ownership before
// launch and reconcile an uncertain commit rather than replaying side effects.
func (l *PromptAuthorityLease) ObserveChainStartingInTransaction(ctx context.Context, conn *sql.Conn, session string, generation uint64, expected ChainBinding, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (ChainStartingObservation, error) {
	return l.observeChainExecutionInTransaction(ctx, conn, session, generation, expected, "starting", "", "", validate)
}

// ObserveChainWorkingInTransaction records the actual checkout and revision
// after launch and after the employee was marked working. The caller holds the
// lifecycle gate and a FULL-synchronous immediate transaction, validates the
// complete Boss state and verifies runtime ownership and workspace evidence.
// A replay is accepted only while the same attempt still owns this evidence.
func (l *PromptAuthorityLease) ObserveChainWorkingInTransaction(ctx context.Context, conn *sql.Conn, session string, generation uint64, expected ChainBinding, startingRevision, workspace string, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (ChainStartingObservation, error) {
	return l.observeChainExecutionInTransaction(ctx, conn, session, generation, expected, "working", startingRevision, workspace, validate)
}

func (l *PromptAuthorityLease) observeChainExecutionInTransaction(ctx context.Context, conn *sql.Conn, session string, generation uint64, expected ChainBinding, mode, startingRevision, workspace string, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (ChainStartingObservation, error) {
	var result ChainStartingObservation
	if l == nil || validate == nil || expected.Stale {
		return result, errors.New("chain observation authority is unavailable")
	}
	if !l.mu.TryRLock() {
		return result, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return result, errors.New("Boss authority lease is closed")
	}
	if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
		return result, err
	}
	var synchronous int
	if err := conn.QueryRowContext(ctx, `PRAGMA synchronous`).Scan(&synchronous); err != nil {
		return result, err
	}
	if synchronous < 2 {
		return result, errors.New("chain observation requires FULL synchronous durability")
	}
	id, err := wireuuid.Normalize(session)
	if err != nil {
		return result, err
	}
	chainID, err := wireuuid.Normalize(expected.ChainID)
	if err != nil {
		return result, err
	}
	attemptID, err := wireuuid.Normalize(expected.AttemptID)
	if err != nil {
		return result, err
	}
	dispatchID, err := wireuuid.Normalize(expected.DispatchID)
	if err != nil {
		return result, err
	}
	tag := uint64(2)
	employeeStatus := "dispatching"
	if mode == "working" {
		tag = 3
		employeeStatus = "working"
	}
	eventID, err := queuedReservationID(dispatchID, tag)
	if err != nil {
		return result, err
	}
	raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil {
		return result, err
	}
	if len(raw) == 0 {
		return result, errors.New("Boss state is unavailable")
	}
	state, err := continuityObject(raw)
	if err != nil {
		return result, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil || employees == nil {
		return result, errors.New("Boss employee roster is unavailable")
	}
	var employeeRaw json.RawMessage
	for _, entry := range employees {
		employee, err := continuityObject(entry)
		if err != nil {
			return result, err
		}
		candidate, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return result, err
		}
		if candidate != id {
			continue
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return result, err
		}
		status, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return result, err
		}
		if expired || status != employeeStatus || !continuityPresent(employee["ticket"]) {
			return result, errors.New("chain employee lifecycle changed")
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return result, err
		}
		current, err := continuityRequired[uint64](ticket, "generation")
		if err != nil {
			return result, err
		}
		if current != generation {
			return result, errors.New("chain employee generation changed")
		}
		employeeRaw = entry
		break
	}
	if employeeRaw == nil {
		return result, errors.New("chain employee is missing")
	}
	if err = queueAttemptValidate(ctx, conn, raw, employeeRaw, validate); err != nil {
		return result, err
	}
	chains, err := continuityArray(state, "chains")
	if err != nil {
		return result, err
	}
	index := -1
	var chain map[string]json.RawMessage
	for i, entry := range chains {
		candidate, err := continuityObject(entry)
		if err != nil {
			return result, err
		}
		value, err := continuityUUID(candidate, "id")
		if err != nil {
			return result, err
		}
		if value == chainID {
			index, chain = i, candidate
			break
		}
	}
	if index < 0 {
		return result, errors.New("chain is missing")
	}
	history, err := continuityArray(chain, "history")
	if err != nil || history == nil {
		return result, errors.New("chain history is unavailable")
	}
	for _, entry := range history {
		item, err := continuityObject(entry)
		if err != nil {
			return result, err
		}
		existing, err := continuityUUID(item, "eventId")
		if err != nil {
			return result, err
		}
		if existing == eventID {
			event, err := continuityRequired[string](item, "event")
			if err != nil {
				return result, err
			}
			result.Replayed = true
			result.ParentUnavailable = event == "parent unavailable"
			if !result.ParentUnavailable {
				current, err := FindChainBinding(raw, id)
				if err != nil {
					return result, err
				}
				if event != mode || current == nil || current.Stale || current.ChainID != chainID || current.AttemptID != attemptID || current.DispatchID != dispatchID || current.DefinitionVersion != expected.DefinitionVersion || current.ChainStatus != mode || current.StepStatus != mode || current.Terminal {
					return result, errors.New("replayed chain observation no longer owns execution")
				}
				if mode == "working" {
					steps, err := continuityArray(chain, "steps")
					if err != nil {
						return result, err
					}
					idx, err := continuityRequired[uint64](chain, "currentStep")
					if err != nil || idx >= uint64(len(steps)) {
						return result, errors.New("invalid current chain step")
					}
					step, err := continuityObject(steps[idx])
					if err != nil {
						return result, err
					}
					attempts, err := continuityArray(step, "attempts")
					if err != nil || len(attempts) == 0 {
						return result, errors.New("chain attempt is unavailable")
					}
					attempt, err := continuityObject(attempts[len(attempts)-1])
					if err != nil {
						return result, err
					}
					priorRevision, err := continuityRequired[string](attempt, "startingRevision")
					if err != nil {
						return result, err
					}
					priorWorkspace, err := continuityRequired[string](attempt, "workspace")
					if err != nil {
						return result, err
					}
					if priorRevision != startingRevision || priorWorkspace != workspace {
						return result, errors.New("replayed chain workspace changed")
					}
				}
			}
			return reconcileChainNoop(ctx, l, conn, state, revision, result)
		}
	}
	status, err := continuityRequired[string](chain, "status")
	if err != nil || !validChainStatus(status) {
		return result, errors.New("invalid chain status")
	}
	if status == "completed" || status == "cancelled" {
		return result, errors.New("chain is terminal")
	}
	request, err := continuityObject(chain["request"])
	if err != nil {
		return result, err
	}
	outcomeID, err := continuityUUID(request, "outcomeId")
	if err != nil {
		return result, err
	}
	outcomes, err := continuityArray(state, "outcomes")
	if err != nil {
		return result, err
	}
	outcomeIndex := -1
	var outcome map[string]json.RawMessage
	for i, entry := range outcomes {
		item, err := continuityObject(entry)
		if err != nil {
			return result, err
		}
		candidate, err := continuityUUID(item, "id")
		if err != nil {
			return result, err
		}
		if candidate == outcomeID {
			outcomeIndex, outcome = i, item
			break
		}
	}
	parentOpen := false
	if outcome != nil {
		stateName, err := planStringDefault(outcome, "state", "open")
		if err != nil {
			return result, err
		}
		if stateName != "open" && stateName != "completed" && stateName != "cancelled" {
			return result, errors.New("invalid Boss outcome state")
		}
		parentOpen = stateName == "open"
	}
	steps, err := continuityArray(chain, "steps")
	if err != nil {
		return result, err
	}
	currentStep, err := continuityRequired[uint64](chain, "currentStep")
	if err != nil || currentStep >= uint64(len(steps)) {
		return result, errors.New("invalid current chain step")
	}
	step, err := continuityObject(steps[currentStep])
	if err != nil {
		return result, err
	}
	attempts, err := continuityArray(step, "attempts")
	if err != nil {
		return result, err
	}
	var currentAttempt map[string]json.RawMessage
	var currentAttemptID any
	if len(attempts) > 0 {
		currentAttempt, err = continuityObject(attempts[len(attempts)-1])
		if err != nil {
			return result, err
		}
		currentAttemptID, err = continuityUUID(currentAttempt, "id")
		if err != nil {
			return result, err
		}
	}
	event := mode
	now := chainUnixTime()
	if !parentOpen {
		event = "parent unavailable"
		result.ParentUnavailable = true
		chain["status"] = json.RawMessage(`"paused"`)
		chain["reason"] = json.RawMessage(`"chain outcome missing or closed"`)
		replaceAttention := !continuityPresent(chain["attention"])
		if !replaceAttention {
			attention, err := continuityObject(chain["attention"])
			if err != nil {
				return result, err
			}
			replaceAttention = continuityPresent(attention["handledAt"])
		}
		if replaceAttention {
			attentionID, err := newChainAttentionID()
			if err != nil {
				return result, err
			}
			chain["attention"], err = json.Marshal(map[string]any{"id": attentionID, "reason": "chain outcome missing or closed", "raisedAt": now, "handledAt": nil})
			if err != nil {
				return result, err
			}
		}
	} else {
		if status == "pausing" || status == "cancelling" || status == "paused" {
			return result, errors.New("chain dispatch is stopped")
		}
		if currentAttempt == nil || currentAttemptID != attemptID {
			return result, errors.New("stale chain attempt")
		}
		version, err := continuityRequired[uint64](currentAttempt, "definitionVersion")
		if err != nil {
			return result, err
		}
		if version != expected.DefinitionVersion {
			return result, errors.New("stale chain attempt")
		}
		currentDispatch, err := continuityUUID(currentAttempt, "dispatchId")
		if err != nil {
			return result, err
		}
		if currentDispatch != dispatchID {
			return result, errors.New("chain dispatch identity changed")
		}
		if continuityPresent(currentAttempt["sealed"]) {
			return result, errors.New("sealed attempt is immutable")
		}
		released, err := continuityRequired[bool](currentAttempt, "executionReleased")
		if err != nil {
			return result, err
		}
		if released || continuityPresent(currentAttempt["terminal"]) {
			return result, errors.New("attempt execution already ended")
		}
		currentEmployee, err := optionalPlanUUID(currentAttempt, "employeeId")
		if err != nil {
			return result, err
		}
		currentStatus, err := continuityRequired[string](currentAttempt, "status")
		if err != nil {
			return result, err
		}
		if currentEmployee != id {
			return result, errors.New("chain employee identity changed")
		}
		if mode == "starting" {
			if currentStatus != "queued" {
				return result, errors.New("attempt is not eligible to start")
			}
		} else {
			if currentStatus != "starting" && currentStatus != "working" {
				return result, errors.New("execution not preceded by dispatch")
			}
			if startingRevision == "" || workspace == "" {
				return result, errors.New("observed workspace and revision required")
			}
			priorRevision, err := optionalPlanString(currentAttempt, "startingRevision")
			if err != nil {
				return result, err
			}
			priorWorkspace, err := optionalPlanString(currentAttempt, "workspace")
			if err != nil {
				return result, err
			}
			if (priorRevision != nil && *priorRevision != startingRevision) || (priorWorkspace != nil && *priorWorkspace != workspace) {
				return result, errors.New("attempt workspace changed")
			}
			currentAttempt["startingRevision"], _ = json.Marshal(startingRevision)
			currentAttempt["workspace"], _ = json.Marshal(workspace)
		}
		currentAttempt["status"], _ = json.Marshal(mode)
		attempts[len(attempts)-1], err = json.Marshal(currentAttempt)
		if err != nil {
			return result, err
		}
		step["attempts"], err = json.Marshal(attempts)
		if err != nil {
			return result, err
		}
		step["status"], _ = json.Marshal(mode)
		steps[currentStep], err = json.Marshal(step)
		if err != nil {
			return result, err
		}
		chain["steps"], err = json.Marshal(steps)
		if err != nil {
			return result, err
		}
		chain["status"], _ = json.Marshal(mode)
		chain["reason"] = json.RawMessage(`null`)
		outcome["lastActivityAt"] = json.RawMessage(strconv.FormatUint(chainUnixTime(), 10))
		outcomes[outcomeIndex], err = json.Marshal(outcome)
		if err != nil {
			return result, err
		}
		state["outcomes"], err = json.Marshal(outcomes)
		if err != nil {
			return result, err
		}
	}
	chainRevision, err := continuityRequired[uint64](chain, "revision")
	if err != nil {
		return result, err
	}
	if chainRevision == math.MaxUint64 {
		return result, errors.New("chain revision exhausted")
	}
	chainRevision++
	definitionVersion, err := continuityRequired[uint64](chain, "definitionVersion")
	if err != nil {
		return result, err
	}
	historyEntry, err := json.Marshal(map[string]any{"eventId": eventID, "actor": map[string]any{"type": "daemon"}, "step": currentStep, "attemptId": currentAttemptID, "definitionVersion": definitionVersion, "revision": chainRevision, "event": event, "at": now})
	if err != nil {
		return result, err
	}
	history = append(history, historyEntry)
	chain["history"], err = json.Marshal(history)
	if err != nil {
		return result, err
	}
	chain["revision"] = json.RawMessage(strconv.FormatUint(chainRevision, 10))
	chains[index], err = json.Marshal(chain)
	if err != nil {
		return result, err
	}
	state["chains"], err = json.Marshal(chains)
	if err != nil {
		return result, err
	}
	if err = reconcileInstructionPins(state, chainUnixTime()); err != nil {
		return result, err
	}
	if err = saveRosterObservation(ctx, l, conn, state, revision); err != nil {
		return result, err
	}
	result.Changed = true
	return result, nil
}

func reconcileChainNoop(ctx context.Context, l *PromptAuthorityLease, conn *sql.Conn, state map[string]json.RawMessage, revision int64, result ChainStartingObservation) (ChainStartingObservation, error) {
	previous := append(json.RawMessage(nil), state["instructionPins"]...)
	if err := reconcileInstructionPins(state, chainUnixTime()); err != nil {
		return result, err
	}
	if !bytes.Equal(previous, state["instructionPins"]) {
		if err := saveRosterObservation(ctx, l, conn, state, revision); err != nil {
			return result, err
		}
		result.Changed = true
	}
	return result, nil
}
func saveRosterObservation(ctx context.Context, l *PromptAuthorityLease, conn *sql.Conn, state map[string]json.RawMessage, revision int64) error {
	value, err := continuityRequired[uint64](state, "revision")
	if err != nil {
		return err
	}
	if value < math.MaxUint64 {
		value++
	}
	state["revision"] = json.RawMessage(strconv.FormatUint(value, 10))
	raw, err := json.Marshal(state)
	if err != nil {
		return err
	}
	_, err = l.saveSnapshotInTransaction(ctx, conn, &revision, raw)
	return err
}
func chainUnixTime() uint64 {
	value := time.Now().Unix()
	if value < 0 {
		return 0
	}
	return uint64(value)
}
func newChainAttentionID() (string, error) {
	var value [16]byte
	if _, err := rand.Read(value[:]); err != nil {
		return "", err
	}
	value[6] = (value[6] & 0x0f) | 0x40
	value[8] = (value[8] & 0x3f) | 0x80
	text := hex.EncodeToString(value[:])
	return text[:8] + "-" + text[8:12] + "-" + text[12:16] + "-" + text[16:20] + "-" + text[20:], nil
}
