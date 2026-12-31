package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strconv"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// MarkQueuedDispatchingInTransaction records a claimed queued generation as
// dispatching. The caller owns the employee lifecycle gate, this Boss lease,
// and an immediate FULL-synchronous transaction through commit. validate must
// read only, validate the complete Boss state, and verify the exact broker
// reservation and dispatch authority. revival must come from an authoritative
// started-session observation under the same lifecycle gate. The accepted plan
// binding and first-dispatch assignment readiness are revalidated here. The caller must roll back
// on error, release an unused claim when marked is false, and reconcile an
// uncertain commit before releasing a claim or dispatching. This does not
// launch a runtime or publish a notification.
// A stale generation returns false without reconciling instruction pins; that
// remaining Rust update behavior requires the complete Boss service.
func (l *PromptAuthorityLease) MarkQueuedDispatchingInTransaction(ctx context.Context, conn *sql.Conn, session string, generation uint64, reservation *string, revival bool, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (bool, error) {
	return l.transitionDispatchInTransaction(ctx, conn, session, generation, reservation, "queued", "dispatching", revival, validate, nil)
}

// MarkDispatchingWorkingInTransaction confirms a launched generation while the
// caller retains its lifecycle gate and an immediate FULL-synchronous Boss
// transaction through commit. validate must read only and verify complete state,
// launch ownership and the exact reservation. A false result means the caller
// must tear down its stale launch. On an uncertain commit, reconcile before
// releasing a reservation or changing runtime ownership. This does not launch
// a runtime, deliver queued prompts, or publish notifications. Like the queued
// transition, stale results do not yet reconcile instruction pins.
func (l *PromptAuthorityLease) MarkDispatchingWorkingInTransaction(ctx context.Context, conn *sql.Conn, session string, generation uint64, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (bool, error) {
	return l.transitionDispatchInTransaction(ctx, conn, session, generation, nil, "dispatching", "working", false, validate, nil)
}

func (l *PromptAuthorityLease) transitionDispatchInTransaction(ctx context.Context, conn *sql.Conn, session string, generation uint64, reservation *string, from, to string, revival bool, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error, confirm func(context.Context, *sql.Conn, map[string]json.RawMessage, map[string]json.RawMessage) error) (bool, error) {
	if l == nil || validate == nil {
		return false, errors.New("Boss dispatch authority is unavailable")
	}
	if !l.mu.TryRLock() {
		return false, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return false, errors.New("Boss authority lease is closed")
	}
	if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
		return false, err
	}
	var synchronous int
	if err := conn.QueryRowContext(ctx, `PRAGMA synchronous`).Scan(&synchronous); err != nil {
		return false, err
	}
	if synchronous < 2 {
		return false, errors.New("Boss dispatch requires FULL synchronous durability")
	}
	id, err := wireuuid.Normalize(session)
	if err != nil {
		return false, err
	}
	if reservation != nil {
		normal, err := wireuuid.Normalize(*reservation)
		if err != nil || normal != *reservation {
			return false, errors.New("invalid Boss dispatch reservation")
		}
	}
	raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil || len(raw) == 0 {
		if err != nil {
			return false, err
		}
		return false, errors.New("Boss state is unavailable")
	}
	state, err := continuityObject(raw)
	if err != nil {
		return false, err
	}
	stateRevision, err := continuityRequired[uint64](state, "revision")
	if err != nil {
		return false, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil || employees == nil {
		return false, errors.New("Boss employee roster is unavailable")
	}
	selected := -1
	var employee map[string]json.RawMessage
	for i, entry := range employees {
		candidate, err := continuityObject(entry)
		if err != nil {
			return false, err
		}
		candidateID, err := continuityUUID(candidate, "sessionId")
		if err != nil {
			return false, err
		}
		if candidateID == id {
			selected, employee = i, candidate
			break
		}
	}
	if selected < 0 {
		return false, nil
	}
	stateName := "working"
	if _, ok := employee["state"]; ok {
		stateName, err = continuityRequired[string](employee, "state")
		if err != nil || (stateName != "queued" && stateName != "dispatching" && stateName != "working" && stateName != "finishing" && stateName != "expired") {
			return false, errors.New("invalid Boss employee lifecycle")
		}
	}
	if _, ok := employee["expired"]; ok {
		expired, err := continuityRequired[bool](employee, "expired")
		if err != nil {
			return false, err
		}
		if expired {
			stateName = "expired"
		}
	}
	if stateName != from || !continuityPresent(employee["ticket"]) {
		return false, nil
	}
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return false, err
	}
	currentGeneration, err := continuityRequired[uint64](ticket, "generation")
	if err != nil {
		return false, err
	}
	if currentGeneration != generation {
		return false, nil
	}
	var before, after, schema, afterSchema int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&before, &schema); err != nil {
		return false, err
	}
	if err := validate(ctx, conn, append(json.RawMessage(nil), raw...), append(json.RawMessage(nil), employees[selected]...)); err != nil {
		return false, err
	}
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&after, &afterSchema); err != nil || before != after || schema != afterSchema {
		return false, errors.New("Boss dispatch validation changed storage")
	}
	if from == "queued" {
		if err := ValidateEmployeePlanBinding(raw, employees[selected], revival); err != nil {
			return false, err
		}
		if !revival {
			ready, err := AssignmentReady(raw, employees[selected])
			if err != nil {
				return false, err
			}
			if !ready {
				assignment, err := continuityObject(employee["assignment"])
				if err != nil {
					return false, err
				}
				finisher, err := bossBoolDefault(assignment, "finishesOutcome")
				if err != nil {
					return false, err
				}
				return false, &AssignmentWaitError{Finisher: finisher}
			}
		}
	}
	if confirm == nil && to == "working" && continuityPresent(employee["planBinding"]) && string(employee["assignmentKind"]) != `"research"` {
		return false, errors.New("implementation requires confirmed plan delivery")
	}
	if confirm != nil {
		if err = confirm(ctx, conn, state, employee); err != nil {
			return false, err
		}
	}
	employee["state"], _ = json.Marshal(to)
	employee["expired"] = json.RawMessage(`false`)
	if from == "queued" {
		employee["workspaceTransition"] = json.RawMessage(`false`)
		delete(employee, "queuedAt")
		delete(ticket, "blockedBy")
		if reservation != nil {
			ticket["reservation"], _ = json.Marshal(*reservation)
		} else if !continuityPresent(ticket["reservation"]) {
			delete(ticket, "reservation")
		}
		if employee["ticket"], err = json.Marshal(ticket); err != nil {
			return false, err
		}
	}
	if employees[selected], err = json.Marshal(employee); err != nil {
		return false, err
	}
	if state["employees"], err = json.Marshal(employees); err != nil {
		return false, err
	}
	now := time.Now().Unix()
	if now < 0 {
		now = 0
	}
	if err = reconcileInstructionPins(state, uint64(now)); err != nil {
		return false, err
	}
	if stateRevision < math.MaxUint64 {
		stateRevision++
	}
	state["revision"] = json.RawMessage(strconv.FormatUint(stateRevision, 10))
	updated, err := json.Marshal(state)
	if err != nil {
		return false, err
	}
	if _, err = l.saveSnapshotInTransaction(ctx, conn, &revision, updated); err != nil {
		return false, err
	}
	return true, nil
}
