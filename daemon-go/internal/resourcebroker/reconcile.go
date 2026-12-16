package resourcebroker

import "strings"

// processState separates host process observation and fenced orphan cleanup
// from ledger decisions. Reaping must never free capacity before group exit.
type processState interface {
	alive(uint32) bool
	groupAlive(uint32) bool
	startTime(uint32) (uint64, bool)
	reap(*reservation, uint32, uint64)
}

func residentDevice(key string) bool {
	return strings.HasPrefix(key, "ios:") || strings.HasPrefix(key, "android:") || strings.HasPrefix(key, "linux:")
}

func retainedDevice(key string, obs observation) bool {
	if contains(obs.Devices, key) {
		return true
	}
	for _, class := range obs.Blind {
		if strings.HasPrefix(key, class) {
			return true
		}
	}
	return false
}

// reconcileReservations must run under the ledger authority lock, before
// scheduling. Its processState must implement identity-fenced orphan reaping.
func reconcileReservations(rows []reservation, obs observation, now uint64, processes processState) []reservation {
	kept := rows[:0]
	for _, row := range rows {
		daemonAnchor, holderAnchor := row.DaemonPID, row.HolderPID
		if row.OwnerPID != nil {
			daemonAnchor = *row.OwnerPID
			if row.HolderPID == row.DaemonPID {
				holderAnchor = *row.OwnerPID
			}
		}
		holderAlive := processes.alive(holderAnchor)
		if !processes.alive(daemonAnchor) || !holderAlive {
			row.Cancelled = true
		}
		if row.GrantedAt == nil {
			if !row.Cancelled && !row.Released && row.Deadline > now && holderAlive {
				kept = append(kept, row)
			}
			continue
		}
		if !holderAlive && row.WorkloadPID != nil && processes.groupAlive(*row.WorkloadPID) {
			processes.reap(&row, *row.WorkloadPID, now)
		}
		liveWork := row.WorkloadPID != nil && processes.groupAlive(*row.WorkloadPID)
		liveDevice := false
		for _, key := range row.Resources.Exclusive {
			if residentDevice(key) && retainedDevice(key, obs) {
				liveDevice = true
				break
			}
		}
		if !liveWork && (row.Cancelled || row.Released) && liveDevice {
			row.Resources.NativeBuilds = 0
			row.Resources.DesktopInput = 0
			retained := make([]string, 0, len(row.Resources.Exclusive))
			for _, key := range row.Resources.Exclusive {
				if residentDevice(key) && retainedDevice(key, obs) {
					retained = append(retained, key)
				}
			}
			row.Resources.Exclusive = retained
			row.Resources.ResidentDevices = uint32(len(retained))
		}
		if liveWork || liveDevice || (!row.Cancelled && !row.Released && holderAlive) {
			kept = append(kept, row)
		}
	}
	return kept
}
