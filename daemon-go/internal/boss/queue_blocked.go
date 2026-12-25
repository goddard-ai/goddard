package boss

import (
	"bytes"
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

type canonicalAdmissionBlocker struct {
	Kind   string            `json:"kind"`
	Used   *uint32           `json:"used,omitempty"`
	Limit  *uint32           `json:"limit,omitempty"`
	Detail *string           `json:"detail,omitempty"`
	Error  *PlanBindingError `json:"error,omitempty"`
}

func parseAdmissionBlockers(raw json.RawMessage) ([]canonicalAdmissionBlocker, error) {
	var entries []json.RawMessage
	if err := json.Unmarshal(raw, &entries); err != nil || entries == nil {
		return nil, errors.New("invalid admission blockers")
	}
	result := make([]canonicalAdmissionBlocker, 0, len(entries))
	for _, raw := range entries {
		object, err := continuityObject(raw)
		if err != nil {
			return nil, err
		}
		kind, err := continuityRequired[string](object, "kind")
		if err != nil {
			return nil, err
		}
		entry := canonicalAdmissionBlocker{Kind: kind}
		switch kind {
		case "modelLimit":
			used, err := continuityRequired[uint32](object, "used")
			if err != nil {
				return nil, err
			}
			limit, err := continuityRequired[uint32](object, "limit")
			if err != nil {
				return nil, err
			}
			entry.Used, entry.Limit = &used, &limit
		case "hostResources", "outcomeWait", "employeeBase":
			detail, err := continuityRequired[string](object, "detail")
			if err != nil {
				return nil, err
			}
			entry.Detail = &detail
		case "plan":
			value, err := continuityObject(object["error"])
			if err != nil {
				return nil, err
			}
			failure, err := continuityRequired[string](value, "kind")
			if err != nil {
				return nil, err
			}
			switch failure {
			case "missingPlan", "conflict", "unapproved", "legacyApproval", "contentChanged", "captureFailed", "integrity", "bindingChanged", "item", "lifecycle", "accessDenied", "runtimeAuthentication", "runtimeUnavailable", "deliveryUnsupported", "artifactInaccessible", "acknowledgement":
			default:
				return nil, errors.New("invalid plan failure kind")
			}
			detail, err := continuityRequired[string](value, "detail")
			if err != nil {
				return nil, err
			}
			entry.Error = &PlanBindingError{Kind: failure, Detail: detail}
		default:
			return nil, errors.New("invalid admission blocker kind")
		}
		result = append(result, entry)
	}
	return result, nil
}

// RecordAdmissionBlockedInTransaction stores a scheduler hold, or returns
// false when Rust's update would make no change. The caller holds the lifecycle
// gate and an immediate FULL-synchronous Boss transaction through commit.
// validate must read only, validate the complete Boss state and verify that the
// observation still belongs to this ticket or pending-resource request. The
// caller must roll back on error and publish only after a successful commit.
func (l *PromptAuthorityLease) RecordAdmissionBlockedInTransaction(ctx context.Context, conn *sql.Conn, session string, blockers json.RawMessage, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (bool, error) {
	if l == nil || validate == nil {
		return false, errors.New("Boss blocker authority is unavailable")
	}
	normalized, err := parseAdmissionBlockers(blockers)
	if err != nil {
		return false, err
	}
	canonical, err := json.Marshal(normalized)
	if err != nil {
		return false, err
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
		return false, errors.New("Boss blocker update requires FULL synchronous durability")
	}
	id, err := wireuuid.Normalize(session)
	if err != nil {
		return false, err
	}
	raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil {
		return false, err
	}
	if len(raw) == 0 {
		return false, errors.New("Boss state is unavailable")
	}
	state, err := continuityObject(raw)
	if err != nil {
		return false, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil || employees == nil {
		return false, errors.New("Boss employee roster is unavailable")
	}
	selected := -1
	var employee, ticket map[string]json.RawMessage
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
	if selected >= 0 && continuityPresent(employee["ticket"]) {
		ticket, err = continuityObject(employee["ticket"])
		if err != nil {
			return false, err
		}
		old := json.RawMessage(`[]`)
		if value, ok := ticket["blockedBy"]; ok {
			old = value
		}
		previous, err := parseAdmissionBlockers(old)
		if err != nil {
			return false, err
		}
		previousJSON, err := json.Marshal(previous)
		if err != nil {
			return false, err
		}
		if bytes.Equal(previousJSON, canonical) {
			return false, nil
		}
	}
	var employeeRaw json.RawMessage
	if selected >= 0 {
		employeeRaw = append(json.RawMessage(nil), employees[selected]...)
	}
	var before, after, schema, afterSchema int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&before, &schema); err != nil {
		return false, err
	}
	if err := validate(ctx, conn, append(json.RawMessage(nil), raw...), employeeRaw); err != nil {
		return false, err
	}
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&after, &afterSchema); err != nil || before != after || schema != afterSchema {
		return false, errors.New("Boss blocker validation changed storage")
	}
	changed := false
	if ticket != nil {
		lifecycle, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return false, err
		}
		if lifecycle != "queued" && lifecycle != "dispatching" && lifecycle != "working" && lifecycle != "finishing" && lifecycle != "expired" {
			return false, errors.New("invalid Boss employee lifecycle")
		}
		expired, err := bossBoolDefault(employee, "expired")
		if err != nil {
			return false, err
		}
		if expired {
			lifecycle = "expired"
		}
		if lifecycle == "queued" || continuityPresent(ticket["pendingResources"]) {
			if len(normalized) == 0 {
				delete(ticket, "blockedBy")
			} else {
				ticket["blockedBy"] = canonical
			}
			employee["ticket"], err = json.Marshal(ticket)
			if err != nil {
				return false, err
			}
			employees[selected], err = json.Marshal(employee)
			if err != nil {
				return false, err
			}
			state["employees"], err = json.Marshal(employees)
			if err != nil {
				return false, err
			}
			changed = true
		}
	}
	previousPins := append(json.RawMessage(nil), state["instructionPins"]...)
	now := time.Now().Unix()
	if now < 0 {
		now = 0
	}
	if err := reconcileInstructionPins(state, uint64(now)); err != nil {
		return false, err
	}
	changed = changed || !bytes.Equal(previousPins, state["instructionPins"])
	if !changed {
		return false, nil
	}
	stateRevision, err := continuityRequired[uint64](state, "revision")
	if err != nil {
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
