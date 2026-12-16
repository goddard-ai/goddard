//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"fmt"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// reconcileLedger applies retention and scheduling under the authority lock.
// It is not a complete resource operation: request ownership and wait-reason
// diagnostics still need to be implemented before exposing it to clients.
func reconcileLedger(l *lockedLedger, obs observation, now uint64, processes processState) error {
	var raw []json.RawMessage
	if err := json.Unmarshal(l.fields["reservations"], &raw); err != nil {
		return err
	}
	fields := make([]map[string]json.RawMessage, len(raw))
	rows := make([]reservation, len(raw))
	for i, value := range raw {
		var err error
		fields[i], err = object(value, reservationSchema, false)
		if err != nil {
			return err
		}
		row := &rows[i]
		row.origin = i
		// Decode exact field names; encoding/json's case-insensitive struct
		// matching would let unknown future fields overwrite known ones.
		targets := map[string]any{
			"task": &row.Task, "resources": &row.Resources, "holder_pid": &row.HolderPID, "daemon_pid": &row.DaemonPID,
			"owner_pid": &row.OwnerPID, "workload_pid": &row.WorkloadPID, "workload_started": &row.WorkloadStarted,
			"reap_signalled_at": &row.ReapSignalledAt, "deadline": &row.Deadline, "granted_at": &row.GrantedAt,
			"cancelled": &row.Cancelled, "released": &row.Released,
		}
		for key, target := range targets {
			if data, ok := fields[i][key]; ok {
				if err = json.Unmarshal(data, target); err != nil {
					return fmt.Errorf("%s: %w", key, err)
				}
			}
		}
		row.Task, err = wireuuid.Normalize(row.Task)
		if err != nil {
			return err
		}
	}
	before := make([]reservation, len(rows))
	copy(before, rows)
	rows = reconcileReservations(rows, obs, now, processes)
	schedule(rows, l.policy, obs, now)
	if reflect.DeepEqual(before, rows) {
		return l.syncDirectory()
	}
	out := make([]json.RawMessage, 0, len(rows))
	for _, row := range rows {
		entry := fields[row.origin]
		resources := row.Resources
		if resources.Exclusive == nil {
			resources.Exclusive = []string{}
		}
		updates := map[string]any{"resources": resources, "cancelled": row.Cancelled, "released": row.Released, "granted_at": row.GrantedAt}
		if row.ReapSignalledAt != nil {
			updates["reap_signalled_at"] = row.ReapSignalledAt
		} else {
			delete(entry, "reap_signalled_at")
		}
		var requested uint64
		if err := json.Unmarshal(entry["requested_at"], &requested); err != nil {
			return err
		}
		start := requested
		if row.GrantedAt != nil {
			start = *row.GrantedAt
		}
		if now > start {
			updates["duration_seconds"] = now - start
		} else {
			updates["duration_seconds"] = uint64(0)
		}
		if row.GrantedAt != nil || row.Cancelled || row.Released {
			delete(entry, "waiting_on")
		}
		for key, value := range updates {
			encoded, err := json.Marshal(value)
			if err != nil {
				return err
			}
			entry[key] = encoded
		}
		encoded, err := json.Marshal(entry)
		if err != nil {
			return err
		}
		out = append(out, encoded)
	}
	encoded, err := json.Marshal(out)
	if err != nil {
		return err
	}
	l.fields["reservations"] = encoded
	return l.commit()
}
