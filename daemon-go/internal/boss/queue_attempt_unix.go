//go:build darwin || linux

package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// QueueAdmissionAttempt describes a single scheduling attempt. An unresolved
// claim requires broker and runtime reconciliation before release or launch.
type QueueAdmissionAttempt struct {
	Dispatching              bool
	ChainStarting            bool
	Blocked                  bool
	BlockersChanged          bool
	ClaimNeedsReconciliation bool
	Request                  QueuedAdmission
	Chain                    *ChainBinding
}

// AttemptQueuedAdmission connects the Boss queue, broker and durable dispatch
// transition. The caller retains the employee lifecycle gate and this lease
// until it handles the result, and derives revival from an authoritative
// started-session observation under that gate. validate must be read-only and
// validate the complete Boss state, lifecycle ownership, project, chain,
// persona and all other scheduler gates at each invocation. No runtime is
// launched or notification published here. Dispatching is durable intent, not
// provider acceptance: the caller must deliver the prompt, mark the matching
// generation working, and reconcile failures and stop races.
// Result flags other than ClaimNeedsReconciliation are valid only on nil error.
// This is not production-ready until all Boss writers and runtime lifecycle
// operations use those same gates.
//
// Broker operations happen outside SQLite transactions. Any error after an
// admission request may have reached the broker returns the exact request with
// ClaimNeedsReconciliation set; it is never automatically released. The
// caller must reconcile that claim and any uncertain SQLite commit before
// releasing capacity, retrying, or starting a runtime.
func (l *PromptAuthorityLease) AttemptQueuedAdmission(ctx context.Context, conn *sql.Conn, broker *resourcebroker.Broker, session string, generation uint64, revival bool, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (QueueAdmissionAttempt, error) {
	var result QueueAdmissionAttempt
	if l == nil || ctx == nil || conn == nil || broker == nil || validate == nil {
		return result, errors.New("queued admission authority is unavailable")
	}
	id, err := wireuuid.Normalize(session)
	if err != nil {
		return result, err
	}
	var initial, initialEmployee json.RawMessage
	var request QueuedAdmission
	err = queueAttemptTransaction(ctx, conn, func() error {
		heads, err := l.QueuedHeadsInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		raw, _, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		state, err := continuityObject(raw)
		if err != nil {
			return err
		}
		entries, err := continuityArray(state, "employees")
		if err != nil {
			return err
		}
		var selected json.RawMessage
		for _, entry := range entries {
			fields, err := continuityObject(entry)
			if err != nil {
				return err
			}
			candidateID, err := continuityUUID(fields, "sessionId")
			if err != nil {
				return err
			}
			if candidateID == id {
				cancelled, err := bossBoolDefault(fields, "cancelled")
				if err != nil || cancelled {
					return err
				}
				selected = entry
				break
			}
		}
		if selected == nil {
			return nil
		}
		current := false
		for _, head := range heads {
			if head.SessionID == id && head.HasTicket && head.Generation == generation && reflect.DeepEqual([]byte(head.Record), []byte(selected)) {
				current = true
				break
			}
		}
		if !current {
			return nil
		}
		if err = queueAttemptValidate(ctx, conn, raw, selected, validate); err != nil {
			return err
		}
		result.Chain, err = checkQueuedChainBinding(raw, id)
		if err != nil {
			return err
		}
		checkErr := ValidateEmployeePlanBinding(raw, selected, revival)
		if checkErr == nil && !revival {
			ready, err := AssignmentReady(raw, selected)
			if err != nil {
				return err
			}
			if !ready {
				employee, err := continuityObject(selected)
				if err != nil {
					return err
				}
				assignment, err := continuityObject(employee["assignment"])
				if err != nil {
					return err
				}
				finisher, err := bossBoolDefault(assignment, "finishesOutcome")
				if err != nil {
					return err
				}
				checkErr = &AssignmentWaitError{Finisher: finisher}
			}
		}
		if checkErr != nil {
			var plan *PlanBindingError
			var wait *AssignmentWaitError
			var blocker any
			switch {
			case errors.As(checkErr, &plan):
				blocker = map[string]any{"kind": "plan", "error": plan}
			case errors.As(checkErr, &wait):
				blocker = map[string]any{"kind": "outcomeWait", "detail": wait.Error()}
			default:
				return checkErr
			}
			encoded, err := json.Marshal([]any{blocker})
			if err != nil {
				return err
			}
			changed, err := l.RecordAdmissionBlockedInTransaction(ctx, conn, id, encoded, validate)
			if err != nil {
				return err
			}
			result.Blocked, result.BlockersChanged = true, changed
			return nil
		}
		request, err = BuildQueuedAdmission(raw, selected)
		if err != nil {
			return err
		}
		initial = append(json.RawMessage(nil), raw...)
		initialEmployee = append(json.RawMessage(nil), selected...)
		return nil
	})
	if err != nil || initial == nil {
		return result, err
	}
	result.Request = request
	if _, err = ReconcileHostResourcePolicy(broker, initial); err != nil {
		return result, err
	}
	granted, status, err := TryQueuedAdmission(broker, request)
	if err == nil {
		desired, present, policyErr := desiredHostPolicy(initial)
		if policyErr != nil {
			err = policyErr
		} else if present && status.Policy != desired {
			err = errors.New("host resource policy changed during admission")
		}
	}
	if err != nil {
		result.ClaimNeedsReconciliation = true
		return result, err
	}
	if !granted {
		encoded, err := json.Marshal(status.AdmissionBlockers)
		if err != nil {
			return result, err
		}
		if len(status.AdmissionBlockers) == 0 {
			encoded = []byte(`[]`)
		}
		err = queueAttemptTransaction(ctx, conn, func() error {
			changed, err := l.RecordAdmissionBlockedInTransaction(ctx, conn, id, encoded, func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
				if err := sameQueuedRequest(state, employee, initial, initialEmployee, request, result.Chain); err != nil {
					return err
				}
				return validate(ctx, conn, state, employee)
			})
			if err != nil {
				return err
			}
			result.Blocked, result.BlockersChanged = true, changed
			return nil
		})
		return result, err
	}
	result.ClaimNeedsReconciliation = true
	err = queueAttemptTransaction(ctx, conn, func() error {
		marked, err := l.MarkQueuedDispatchingInTransaction(ctx, conn, id, generation, &request.Reservation, revival, func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
			if err := sameQueuedRequest(state, employee, initial, initialEmployee, request, result.Chain); err != nil {
				return err
			}
			if err := validate(ctx, conn, state, employee); err != nil {
				return err
			}
			verified, err := resourcebroker.VerifyAdmissionStatus(status, id, request.Reservation, request.Operation.Resources, request.Operation.Claim)
			if err != nil {
				return err
			}
			if !verified {
				return errors.New("queued admission grant is unavailable")
			}
			return nil
		})
		if err != nil {
			return err
		}
		if !marked {
			return errors.New("queued admission generation changed")
		}
		result.Dispatching = true
		return nil
	})
	if err != nil {
		result.Dispatching = false
		return result, err
	}
	if result.Chain != nil {
		var observation ChainStartingObservation
		err = queueAttemptTransaction(ctx, conn, func() error {
			var err error
			observation, err = l.ObserveChainStartingInTransaction(ctx, conn, id, generation, *result.Chain, func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
				before, beforePresent, err := desiredHostPolicy(initial)
				if err != nil {
					return err
				}
				after, afterPresent, err := desiredHostPolicy(state)
				if err != nil {
					return err
				}
				if beforePresent != afterPresent || (beforePresent && before != after) {
					return errors.New("host resource policy changed during chain start")
				}
				current, err := BuildQueuedAdmission(state, employee)
				if err != nil {
					return err
				}
				if !reflect.DeepEqual(current, request) {
					return errors.New("employee admission changed before chain start")
				}
				return validate(ctx, conn, state, employee)
			})
			return err
		})
		if err != nil {
			return result, err
		}
		if observation.ParentUnavailable {
			return result, ErrChainParentUnavailable
		}
		result.ChainStarting = true
	}
	result.ClaimNeedsReconciliation = false
	return result, nil
}

// ErrChainParentUnavailable means a durable pause was recorded; the caller
// must settle the dispatch and reconcile its claim instead of launching.
var ErrChainParentUnavailable = errors.New("chain outcome is missing or closed")

func sameQueuedRequest(state, employee, initial, initialEmployee json.RawMessage, expected QueuedAdmission, expectedChain *ChainBinding) error {
	currentChain, err := checkQueuedChainBinding(state, expected.Session)
	if err != nil {
		return err
	}
	if !reflect.DeepEqual(currentChain, expectedChain) {
		return errors.New("chain binding changed during admission")
	}
	if !bytes.Equal(employee, initialEmployee) {
		return errors.New("queued employee changed during admission")
	}
	before, beforePresent, err := desiredHostPolicy(initial)
	if err != nil {
		return err
	}
	after, afterPresent, err := desiredHostPolicy(state)
	if err != nil {
		return err
	}
	if beforePresent != afterPresent || (beforePresent && before != after) {
		return errors.New("host resource policy changed during admission")
	}
	current, err := BuildQueuedAdmission(state, employee)
	if err != nil {
		return err
	}
	if !reflect.DeepEqual(current, expected) {
		return errors.New("queued admission ticket or model policy changed")
	}
	return nil
}

func queueAttemptValidate(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) error {
	var before, after, schema, afterSchema int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&before, &schema); err != nil {
		return err
	}
	if err := validate(ctx, conn, append(json.RawMessage(nil), state...), append(json.RawMessage(nil), employee...)); err != nil {
		return err
	}
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&after, &afterSchema); err != nil || before != after || schema != afterSchema {
		return errors.New("queued admission validation changed storage")
	}
	return nil
}

func queueAttemptTransaction(ctx context.Context, conn *sql.Conn, run func() error) error {
	var synchronous int
	if err := conn.QueryRowContext(ctx, `PRAGMA synchronous`).Scan(&synchronous); err != nil {
		return err
	}
	if synchronous < 2 {
		return errors.New("queued admission requires FULL synchronous durability")
	}
	if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	if err := run(); err != nil {
		return err
	}
	if _, err := conn.ExecContext(ctx, `COMMIT`); err != nil {
		return fmt.Errorf("commit queued admission: %w", err)
	}
	return nil
}
