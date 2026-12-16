//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"fmt"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// reconcileLedger applies retention and scheduling under the authority lock.
// It is not a complete resource operation: request ownership and operation
// semantics still need to be implemented before exposing it to clients.
func reconcileLedger(l *lockedLedger, obs observation, now uint64, processes processState) ([]reservation, error) {
	return reconcileLedgerOperation(l, obs, now, processes, brokerOperation{kind: operationStatus})
}

func reconcileLedgerOperation(l *lockedLedger, obs observation, now uint64, processes processState, op brokerOperation) ([]reservation, error) {
	var raw []json.RawMessage
	if err := json.Unmarshal(l.fields["reservations"], &raw); err != nil {
		return nil, err
	}
	fields := make([]map[string]json.RawMessage, len(raw))
	rows := make([]reservation, len(raw))
	for i, value := range raw {
		var err error
		fields[i], err = object(value, reservationSchema, false)
		if err != nil {
			return nil, err
		}
		row := &rows[i]
		row.origin = i
		// Decode exact field names; encoding/json's case-insensitive struct
		// matching would let unknown future fields overwrite known ones.
		targets := map[string]any{
			"id": &row.ID, "task": &row.Task, "purpose": &row.Purpose, "resources": &row.Resources, "holder_pid": &row.HolderPID, "daemon_pid": &row.DaemonPID,
			"owner_pid": &row.OwnerPID, "turn_id": &row.TurnID, "workload_pid": &row.WorkloadPID, "workload_started": &row.WorkloadStarted,
			"reap_signalled_at": &row.ReapSignalledAt, "deadline": &row.Deadline, "granted_at": &row.GrantedAt,
			"cancelled": &row.Cancelled, "released": &row.Released, "requested_at": &row.RequestedAt, "duration_seconds": &row.DurationSeconds, "waiting_on": &row.WaitingOn,
		}
		for key, target := range targets {
			if data, ok := fields[i][key]; ok {
				if err = json.Unmarshal(data, target); err != nil {
					return nil, fmt.Errorf("%s: %w", key, err)
				}
			}
		}
		row.ID, err = wireuuid.Normalize(row.ID)
		if err != nil {
			return nil, err
		}
		row.Task, err = wireuuid.Normalize(row.Task)
		if err != nil {
			return nil, err
		}
		if row.TurnID != nil {
			turn, err := wireuuid.Normalize(*row.TurnID)
			if err != nil {
				return nil, err
			}
			row.TurnID = &turn
		}
		if admission, ok := fields[i]["admission"]; ok {
			row.Admission, err = decodeAdmission(admission)
			if err != nil {
				return nil, err
			}
		}
	}
	before := make([]reservation, len(rows))
	copy(before, rows)
	rows = reconcileReservations(rows, obs, now, processes)
	var acquired acquireOutcome
	var admitted admissionOutcome
	if op.kind == operationAcquire {
		if op.outcome == nil {
			return nil, fmt.Errorf("acquisition result is required")
		}
		var err error
		rows, acquired, err = applyAcquire(rows, op, l.policy, now, processes)
		if err != nil {
			return nil, err
		}
	} else if op.kind == operationAdmission {
		if op.admissionOutcome == nil {
			return nil, fmt.Errorf("admission result is required")
		}
		var err error
		rows, admitted, err = applyAdmission(rows, op, l.policy, obs, now)
		if err != nil {
			return nil, err
		}
	} else if err := applyOperation(rows, op, processes); err != nil {
		return nil, err
	}
	schedule(rows, l.policy, obs, now)
	if op.kind == operationAdmission {
		for _, row := range rows {
			if row.ID == admitted.ID && row.GrantedAt != nil {
				admitted.Granted = true
				break
			}
		}
	}
	persist := op.kind != operationStatus && op.kind != operationLeaseStatus || !reflect.DeepEqual(before, rows)
	external := externalDevices(rows, obs)
	for i := range rows {
		row := &rows[i]
		start := row.RequestedAt
		if row.GrantedAt != nil {
			start = *row.GrantedAt
		}
		row.DurationSeconds = 0
		if now > start {
			row.DurationSeconds = now - start
		}
		row.WaitingOn = nil
		if row.GrantedAt == nil && !row.Cancelled && !row.Released {
			reason := waitReason(*row, i, rows, l.policy, obs, external, processes)
			row.WaitingOn = &reason
		}
	}
	if !persist {
		return rows, l.syncDirectory()
	}
	out := make([]json.RawMessage, 0, len(rows))
	for _, row := range rows {
		var entry map[string]json.RawMessage
		if row.origin < 0 {
			entry = make(map[string]json.RawMessage)
		} else {
			entry = fields[row.origin]
		}
		resources := row.Resources
		if resources.Exclusive == nil {
			resources.Exclusive = []string{}
		}
		updates := map[string]any{"resources": resources, "cancelled": row.Cancelled, "released": row.Released, "granted_at": row.GrantedAt, "holder_pid": row.HolderPID, "workload_pid": row.WorkloadPID, "purpose": row.Purpose}
		if row.origin < 0 {
			updates["id"], updates["task"], updates["daemon_pid"] = row.ID, row.Task, row.DaemonPID
			updates["requested_at"], updates["deadline"] = row.RequestedAt, row.Deadline
			if row.TurnID != nil {
				updates["turn_id"] = row.TurnID
			}
			if row.Admission != nil {
				updates["admission"] = row.Admission
			}
		}
		if row.WorkloadStarted != nil {
			updates["workload_started"] = row.WorkloadStarted
		} else {
			delete(entry, "workload_started")
		}
		if row.OwnerPID != nil {
			updates["owner_pid"] = row.OwnerPID
		} else {
			delete(entry, "owner_pid")
		}
		if row.ReapSignalledAt != nil {
			updates["reap_signalled_at"] = row.ReapSignalledAt
		} else {
			delete(entry, "reap_signalled_at")
		}
		updates["duration_seconds"] = row.DurationSeconds
		if row.WaitingOn == nil {
			delete(entry, "waiting_on")
		} else {
			updates["waiting_on"] = row.WaitingOn
		}
		for key, value := range updates {
			encoded, err := json.Marshal(value)
			if err != nil {
				return nil, err
			}
			entry[key] = encoded
		}
		encoded, err := json.Marshal(entry)
		if err != nil {
			return nil, err
		}
		out = append(out, encoded)
	}
	encoded, err := json.Marshal(out)
	if err != nil {
		return nil, err
	}
	l.fields["reservations"] = encoded
	if err := l.commit(); err != nil {
		return nil, err
	}
	if op.kind == operationAcquire && op.outcome != nil {
		*op.outcome = acquired
	}
	if op.kind == operationAdmission && op.admissionOutcome != nil {
		*op.admissionOutcome = admitted
	}
	return rows, nil
}
