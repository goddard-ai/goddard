package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"sort"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// QueuedEmployeeCandidate is a snapshot for ordering, not permission to
// dispatch. Record retains the employee data for later validation.
type QueuedEmployeeCandidate struct {
	SessionID, SupervisorID string
	HasTicket, ForceStart   bool
	Priority                int64
	Sequence, Generation    uint64
	Record                  json.RawMessage
}

// QueuedHeadsInTransaction returns all queued employees in Rust admission
// order. The caller must hold this authority lease and the SQLite transaction,
// validate the complete Boss state, and revalidate each candidate under its
// lifecycle gate before claiming resources or dispatching. A queued record
// without a ticket remains in the ordering and cannot itself be dispatched.
func (l *PromptAuthorityLease) QueuedHeadsInTransaction(ctx context.Context, conn *sql.Conn) ([]QueuedEmployeeCandidate, error) {
	if l == nil {
		return nil, errors.New("Boss authority lease is closed")
	}
	if !l.mu.TryRLock() {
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
	if err != nil || len(raw) == 0 {
		if err != nil {
			return nil, err
		}
		return nil, errors.New("Boss state is unavailable")
	}
	return QueuedEmployeeCandidates(raw)
}

// QueuedEmployeeCandidates returns the queued roster in admission order.
func QueuedEmployeeCandidates(raw json.RawMessage) ([]QueuedEmployeeCandidate, error) {
	return employeeCandidates(raw, "queued")
}

// DispatchingEmployeeCandidates identifies persisted launches to reconcile.
func DispatchingEmployeeCandidates(raw json.RawMessage) ([]QueuedEmployeeCandidate, error) {
	return employeeCandidates(raw, "dispatching")
}

func employeeCandidates(raw json.RawMessage, phase string) ([]QueuedEmployeeCandidate, error) {
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil || employees == nil {
		return nil, errors.New("Boss employee roster is unavailable")
	}
	result := make([]QueuedEmployeeCandidate, 0, len(employees))
	for _, rawEmployee := range employees {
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
		lifecycle := "working"
		if _, ok := employee["state"]; ok {
			lifecycle, err = continuityRequired[string](employee, "state")
			if err != nil || (lifecycle != "queued" && lifecycle != "dispatching" && lifecycle != "working" && lifecycle != "finishing" && lifecycle != "expired") {
				return nil, errors.New("invalid Boss employee lifecycle")
			}
		}
		if _, ok := employee["expired"]; ok {
			expired, err := continuityRequired[bool](employee, "expired")
			if err != nil {
				return nil, err
			}
			if expired {
				lifecycle = "expired"
			}
		}
		if lifecycle != phase {
			continue
		}
		if phase == "queued" {
			cancelled, err := bossBoolDefault(employee, "cancelled")
			if err != nil {
				return nil, err
			}
			if cancelled {
				continue
			}
		}
		item := QueuedEmployeeCandidate{SessionID: id, SupervisorID: supervisor, Record: append(json.RawMessage(nil), rawEmployee...)}
		if continuityPresent(employee["ticket"]) {
			ticket, err := continuityObject(employee["ticket"])
			if err != nil {
				return nil, err
			}
			item.HasTicket = true
			item.Sequence, err = continuityRequired[uint64](ticket, "sequence")
			if err != nil {
				return nil, err
			}
			item.Generation, err = continuityRequired[uint64](ticket, "generation")
			if err != nil {
				return nil, err
			}
			if _, ok := ticket["forceStart"]; ok {
				item.ForceStart, err = continuityRequired[bool](ticket, "forceStart")
				if err != nil {
					return nil, err
				}
			}
			if continuityPresent(ticket["priority"]) {
				item.Priority, err = continuityRequired[int64](ticket, "priority")
				if err != nil {
					return nil, err
				}
			}
		}
		result = append(result, item)
	}
	sort.SliceStable(result, func(i, j int) bool { return queueAdmissionLess(result[i], result[j]) })
	return result, nil
}

func queueAdmissionLess(left, right QueuedEmployeeCandidate) bool {
	if left.ForceStart != right.ForceStart {
		return left.ForceStart
	}
	if left.Priority != right.Priority {
		return left.Priority > right.Priority
	}
	return left.Sequence < right.Sequence
}

// QueuePositionInTransaction returns Rust's one-based position within the
// employee's supervisor-root group. Nil means it is not queued with a ticket.
// It has the same authority and complete-state validation requirements as
// QueuedHeadsInTransaction and is only a snapshot, not a dispatch claim.
func (l *PromptAuthorityLease) QueuePositionInTransaction(ctx context.Context, conn *sql.Conn, session string) (*uint64, error) {
	if l == nil {
		return nil, errors.New("Boss authority lease is closed")
	}
	if !l.mu.TryRLock() {
		return nil, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return nil, errors.New("Boss authority lease is closed")
	}
	if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
		return nil, err
	}
	id, err := wireuuid.Normalize(session)
	if err != nil {
		return nil, err
	}
	raw, _, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil || len(raw) == 0 {
		if err != nil {
			return nil, err
		}
		return nil, errors.New("Boss state is unavailable")
	}
	return employeeQueuePosition(raw, id)
}

func employeeQueuePosition(raw json.RawMessage, session string) (*uint64, error) {
	queued, err := QueuedEmployeeCandidates(raw)
	if err != nil {
		return nil, err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil {
		return nil, err
	}
	parents := make(map[string]string, len(employees))
	for _, rawEmployee := range employees {
		employee, err := continuityObject(rawEmployee)
		if err != nil {
			return nil, err
		}
		id, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return nil, err
		}
		parent, err := continuityUUID(employee, "supervisorId")
		if err != nil {
			return nil, err
		}
		if _, exists := parents[id]; !exists {
			parents[id] = parent
		}
	}
	// Rust resolves duplicate session IDs using the first roster record,
	// even when another duplicate appears in the queued list.
	var selected *QueuedEmployeeCandidate
	for _, rawEmployee := range employees {
		employee, _ := continuityObject(rawEmployee)
		id, _ := continuityUUID(employee, "sessionId")
		if id != session {
			continue
		}
		for i := range queued {
			if queued[i].SessionID == id && string(queued[i].Record) == string(rawEmployee) {
				selected = &queued[i]
				break
			}
		}
		break
	}
	if selected == nil || !selected.HasTicket {
		return nil, nil
	}
	root := func(entry QueuedEmployeeCandidate) string {
		current := entry.SupervisorID
		for range employees {
			parent, exists := parents[current]
			if !exists {
				return current
			}
			current = parent
		}
		return current
	}
	wantRoot := root(*selected)
	var position uint64
	for _, entry := range queued {
		if root(entry) == wantRoot && !queueAdmissionLess(*selected, entry) {
			position++
		}
	}
	return &position, nil
}
