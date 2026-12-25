//go:build darwin || linux

package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ForceStartQueuedEmployee records the durable queue priority flag. The
// scheduler still obtains normal broker capacity for the same generation.
// validate checks supervisor authority, including current rotation fences.
func (l *PromptAuthorityLease) ForceStartQueuedEmployee(ctx context.Context, conn *sql.Conn, task string, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (bool, error) {
	if l == nil || conn == nil || ctx == nil || validate == nil {
		return false, errors.New("Boss queue control authority is unavailable")
	}
	if !l.mu.TryRLock() {
		return false, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return false, errors.New("Boss authority lease is closed")
	}
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return false, err
	}
	flagged := false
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
		for i, entry := range employees {
			employee, err := continuityObject(entry)
			if err != nil {
				return err
			}
			candidate, err := continuityUUID(employee, "sessionId")
			if err != nil {
				return err
			}
			if candidate != id {
				continue
			}
			if err = queueAttemptValidate(ctx, conn, raw, entry, validate); err != nil {
				return err
			}
			lifecycle, err := planStringDefault(employee, "state", "working")
			if err != nil || lifecycle != "queued" {
				return err
			}
			expired, err := bossEmployeeExpired(employee)
			if err != nil {
				return err
			}
			cancelled, err := bossBoolDefault(employee, "cancelled")
			if err != nil {
				return err
			}
			if cancelled {
				return errors.New("Boss employee's queued ticket was cancelled")
			}
			if expired || !continuityPresent(employee["ticket"]) {
				return nil
			}
			ticket, err := continuityObject(employee["ticket"])
			if err != nil {
				return err
			}
			force, err := bossBoolDefault(ticket, "forceStart")
			if err != nil {
				return err
			}
			flagged = true
			if force {
				return nil
			}
			ticket["forceStart"] = json.RawMessage(`true`)
			employee["ticket"], _ = json.Marshal(ticket)
			employees[i], _ = json.Marshal(employee)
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
		return nil
	})
	return flagged && err == nil, err
}

// StopQueuedEmployee first persists cancellation intent, then releases the
// exact generation's pending broker claim and settles the roster record. A
// crash between those steps leaves a cancelled queued record to retry.
func (l *PromptAuthorityLease) StopQueuedEmployee(ctx context.Context, conn *sql.Conn, broker *resourcebroker.Broker, task string, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) error {
	if l == nil || ctx == nil || conn == nil || broker == nil || validate == nil {
		return errors.New("Boss queued stop authority is unavailable")
	}
	if !l.mu.TryRLock() {
		return storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return errors.New("Boss authority lease is closed")
	}
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return err
	}
	var generation uint64
	var cancelledTicket json.RawMessage
	pending := false
	for _, settle := range []bool{false, true} {
		if settle {
			if !pending {
				return nil
			}
			reservation, err := queuedReservationID(id, generation)
			if err != nil {
				return err
			}
			if err = broker.CancelPrepared(id, reservation); err != nil {
				return err
			}
		}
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
			for i, entry := range employees {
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
				if err = queueAttemptValidate(ctx, conn, raw, entry, validate); err != nil {
					return err
				}
				lifecycle, err := planStringDefault(employee, "state", "working")
				if err != nil {
					return err
				}
				cancelled, err := bossBoolDefault(employee, "cancelled")
				if err != nil {
					return err
				}
				expired, err := bossEmployeeExpired(employee)
				if err != nil {
					return err
				}
				if expired && cancelled && !settle {
					return nil
				}
				if lifecycle != "queued" || expired {
					return errors.New("Boss employee is no longer queued")
				}
				link, err := storage.LoadStableLink(ctx, conn, id)
				if err != nil {
					return err
				}
				if link != nil {
					return errors.New("queued Boss task still owns a runtime")
				}
				ticket, err := continuityObject(employee["ticket"])
				if err != nil {
					return err
				}
				currentGeneration, err := continuityRequired[uint64](ticket, "generation")
				if err != nil {
					return err
				}
				if settle {
					if !cancelled || generation != currentGeneration || !bytes.Equal(cancelledTicket, employee["ticket"]) {
						return errors.New("Boss cancellation ticket changed before settlement")
					}
					now := uint64(time.Now().Unix())
					if err = settleStoppedAssignment(state, employee, id, generation, now); err != nil {
						return err
					}
					employee["state"] = json.RawMessage(`"expired"`)
					employee["expired"] = json.RawMessage(`true`)
					employee["expiredAt"], _ = json.Marshal(now)
					employee["expiry"] = json.RawMessage(`{"cause":"stopped","resumable":true,"parkedPrompts":0}`)
					employee["workspaceTransition"] = json.RawMessage(`false`)
					delete(employee, "queuedAt")
					delete(ticket, "reservation")
					delete(ticket, "blockedBy")
					employee["ticket"], _ = json.Marshal(ticket)
				} else {
					pending, generation = true, currentGeneration
					cancelledTicket = employee["ticket"]
					if cancelled {
						return nil
					}
					employee["cancelled"] = json.RawMessage(`true`)
				}
				employees[i], _ = json.Marshal(employee)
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
			return err
		}
	}
	return nil
}

func settleStoppedAssignment(state, employee map[string]json.RawMessage, session string, generation, now uint64) error {
	if !continuityPresent(employee["assignment"]) {
		return nil
	}
	assignment, err := continuityObject(employee["assignment"])
	if err != nil {
		return err
	}
	outcomeID, err := continuityUUID(assignment, "outcomeId")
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
		finisher, err := optionalPlanUUID(outcome, "finishingAssignment")
		if err != nil {
			return err
		}
		if finisher == session {
			delete(outcome, "finishingAssignment")
		}
		records, err := continuityArray(outcome, "assignments")
		if err != nil {
			return err
		}
		settled, _ := json.Marshal(map[string]any{"verdict": "cancelled", "cause": "stopped", "blocked": continuityPresent(employee["blocker"]), "at": now})
		matched := false
		for j, raw := range records {
			row, err := continuityObject(raw)
			if err != nil {
				return err
			}
			owner, err := continuityUUID(row, "session")
			if err != nil {
				return err
			}
			attempt, err := continuityRequired[uint64](row, "generation")
			if err != nil {
				return err
			}
			if owner == session && attempt == generation {
				row["settled"] = settled
				records[j], _ = json.Marshal(row)
				matched = true
				break
			}
		}
		if !matched {
			finishes, err := bossBoolDefault(assignment, "finishesOutcome")
			if err != nil {
				return err
			}
			row := map[string]any{
				"session": session, "generation": generation, "settled": settled,
				"finishesOutcome": finishes,
			}
			for _, field := range []string{"identity", "jobTitle"} {
				if continuityPresent(employee[field]) {
					row[field] = employee[field]
				}
			}
			if !finishes && continuityPresent(assignment["afterSuccess"]) {
				row["afterSuccess"] = assignment["afterSuccess"]
			}
			if continuityPresent(assignment["prerequisites"]) {
				row["prerequisites"] = assignment["prerequisites"]
			}
			if continuityPresent(employee["queuedAt"]) {
				row["assignedAt"] = employee["queuedAt"]
			} else if generation <= 1 && continuityPresent(employee["createdAt"]) {
				row["assignedAt"] = employee["createdAt"]
			}
			encoded, err := json.Marshal(row)
			if err != nil {
				return err
			}
			records = append(records, encoded)
		}
		outcome["assignments"], _ = json.Marshal(records)
		outcome["lastActivityAt"], _ = json.Marshal(now)
		delete(outcome, "unattendedSince")
		outcomes[i], _ = json.Marshal(outcome)
		state["outcomes"], err = json.Marshal(outcomes)
		return err
	}
	return nil
}

func CancelledQueuedEmployeeIDs(raw json.RawMessage) ([]string, error) {
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil {
		return nil, err
	}
	var ids []string
	for _, entry := range employees {
		employee, err := continuityObject(entry)
		if err != nil {
			return nil, err
		}
		lifecycle, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return nil, err
		}
		if lifecycle != "queued" {
			continue
		}
		cancelled, err := bossBoolDefault(employee, "cancelled")
		if err != nil {
			return nil, err
		}
		if !cancelled {
			continue
		}
		id, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return nil, err
		}
		ids = append(ids, id)
	}
	return ids, nil
}
