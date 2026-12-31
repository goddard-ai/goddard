//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// BeginActiveEmployeeStop records the finishing phase while the caller owns
// the task lifecycle. The runtime link and broker reservation remain held
// until the teardown completes. A retry returns the existing stop record.
func (l *PromptAuthorityLease) BeginActiveEmployeeStop(ctx context.Context, conn *sql.Conn, task string, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (json.RawMessage, error) {
	return l.changeActiveEmployee(ctx, conn, task, validate, func(_ map[string]json.RawMessage, employee map[string]json.RawMessage) (bool, error) {
		return prepareActiveEmployeeStop(employee)
	})
}

// CompleteActiveEmployeeStop settles the roster and assignment in one
// transaction. The lifecycle owner must first retire the runtime and release
// its broker claims. A surviving stable link prevents settlement.
func (l *PromptAuthorityLease) CompleteActiveEmployeeStop(ctx context.Context, conn *sql.Conn, task string, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) error {
	_, err := l.changeActiveEmployee(ctx, conn, task, validate, func(state, employee map[string]json.RawMessage) (bool, error) {
		id, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return false, err
		}
		link, err := storage.LoadStableLink(ctx, conn, id)
		if err != nil {
			return false, err
		}
		if link != nil {
			return false, errors.New("stopping Boss employee still owns a runtime")
		}
		return completeActiveEmployeeStop(state, employee, id, uint64(time.Now().Unix()))
	})
	return err
}

func (l *PromptAuthorityLease) changeActiveEmployee(ctx context.Context, conn *sql.Conn, task string, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error, change func(map[string]json.RawMessage, map[string]json.RawMessage) (bool, error)) (json.RawMessage, error) {
	return l.changeEmployee(ctx, conn, task, false, validate, change)
}

func (l *PromptAuthorityLease) changeEmployee(ctx context.Context, conn *sql.Conn, task string, includeRetired bool, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error, change func(map[string]json.RawMessage, map[string]json.RawMessage) (bool, error)) (json.RawMessage, error) {
	if l == nil || ctx == nil || conn == nil || validate == nil {
		return nil, errors.New("Boss employee authority is unavailable")
	}
	if !l.mu.TryRLock() {
		return nil, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return nil, errors.New("Boss authority lease is closed")
	}
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return nil, err
	}
	var updated json.RawMessage
	err = queueAttemptTransaction(ctx, conn, func() error {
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
		employees, err := continuityArray(state, "employees")
		if err != nil {
			return err
		}
		var retired []json.RawMessage
		if includeRetired {
			retired, err = continuityArray(state, "retiredEmployees")
			if err != nil {
				return err
			}
		}
		for i, entry := range append(employees, retired...) {
			employee, err := continuityObject(entry)
			if err != nil {
				return err
			}
			current, err := continuityUUID(employee, "sessionId")
			if err != nil {
				return err
			}
			if current != id {
				continue
			}
			if err := queueAttemptValidate(ctx, conn, raw, entry, validate); err != nil {
				return err
			}
			changed, err := change(state, employee)
			if err != nil {
				return err
			}
			if !changed {
				updated = entry
				return nil
			}
			updated, _ = json.Marshal(employee)
			if i < len(employees) {
				employees[i] = updated
			} else {
				if string(employee["state"]) != `"queued"` {
					return errors.New("retired employee requires a new admission")
				}
				j := i - len(employees)
				retired = append(retired[:j], retired[j+1:]...)
				state["retiredEmployees"], _ = json.Marshal(retired)
				employees = append(employees, updated)
			}
			state["employees"], _ = json.Marshal(employees)
			if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
				return err
			}
			next, err := json.Marshal(state)
			if err != nil {
				return err
			}
			_, err = l.saveSnapshotInTransaction(ctx, conn, &revision, next)
			return err
		}
		return errors.New("Boss employee is unavailable")
	})
	if err != nil {
		return nil, err
	}
	return updated, nil
}

func prepareActiveEmployeeStop(employee map[string]json.RawMessage) (bool, error) {
	expired, err := bossEmployeeExpired(employee)
	if err != nil {
		return false, err
	}
	state, err := planStringDefault(employee, "state", "working")
	if err != nil {
		return false, err
	}
	cancelled, err := bossBoolDefault(employee, "cancelled")
	if err != nil {
		return false, err
	}
	if state == "finishing" && cancelled && !expired {
		expiry, err := continuityObject(employee["expiry"])
		if err != nil {
			return false, err
		}
		cause, err := continuityRequired[string](expiry, "cause")
		if err != nil {
			return false, err
		}
		if cause == "stopped" {
			return false, nil
		}
	}
	if expired || (state != "working" && state != "dispatching") {
		return false, errors.New("Boss employee has no active task to stop")
	}
	employee["cancelled"] = json.RawMessage(`true`)
	employee["state"] = json.RawMessage(`"finishing"`)
	employee["expiry"] = json.RawMessage(`{"cause":"stopped","resumable":true,"parkedPrompts":0}`)
	employee["workspaceTransition"] = json.RawMessage(`false`)
	return true, nil
}

func completeActiveEmployeeStop(state, employee map[string]json.RawMessage, id string, now uint64) (bool, error) {
	lifecycle, err := planStringDefault(employee, "state", "working")
	if err != nil {
		return false, err
	}
	cancelled, err := bossBoolDefault(employee, "cancelled")
	if err != nil {
		return false, err
	}
	if !cancelled || (lifecycle != "finishing" && lifecycle != "expired") {
		return false, errors.New("Boss employee has no pending stop")
	}
	expiry, err := continuityObject(employee["expiry"])
	if err != nil {
		return false, err
	}
	cause, err := continuityRequired[string](expiry, "cause")
	if err != nil {
		return false, err
	}
	if cause != "stopped" {
		return false, errors.New("Boss employee is settling for another cause")
	}
	if lifecycle == "expired" {
		return false, nil
	}
	var generation uint64
	if continuityPresent(employee["ticket"]) {
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return false, err
		}
		generation, err = continuityRequired[uint64](ticket, "generation")
		if err != nil {
			return false, err
		}
		delete(ticket, "reservation")
		delete(ticket, "pendingReservation")
		delete(ticket, "blockedBy")
		employee["ticket"], _ = json.Marshal(ticket)
	}
	if err := settleStoppedAssignment(state, employee, id, generation, now); err != nil {
		return false, err
	}
	employee["state"] = json.RawMessage(`"expired"`)
	employee["expired"] = json.RawMessage(`true`)
	employee["expiredAt"], _ = json.Marshal(now)
	delete(employee, "queuedAt")
	delete(employee, "modelTransition")
	delete(employee, "workspaceChange")
	return true, nil
}
