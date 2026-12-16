// Package resourcebroker implements the host-wide resource authority. Its
// scheduler is not connected to live reservations until ledger transactions,
// liveness reconciliation and device observation are implemented.
package resourcebroker

import "strings"

type resourceSet struct {
	Exclusive       []string `json:"exclusive"`
	ResidentDevices uint32   `json:"resident_devices"`
	NativeBuilds    uint32   `json:"native_builds"`
	DesktopInput    uint32   `json:"desktop_input"`
}

type resourcePolicy struct {
	ResidentDevices uint32 `json:"resident_devices"`
	NativeBuilds    uint32 `json:"native_builds"`
	DesktopInput    uint32 `json:"desktop_input"`
}

type admissionOwner struct {
	Daemon        string `json:"daemon"`
	Provider      string `json:"provider"`
	Model         string `json:"model"`
	LiveLimit     uint32 `json:"live_limit"`
	HardCap       uint32 `json:"hard_cap"`
	AllowBurst    bool   `json:"allow_burst"`
	SkipWaitOrder bool   `json:"skip_wait_order"`
}

type reservation struct {
	origin          int
	ID              string          `json:"id"`
	Purpose         string          `json:"purpose"`
	Task            string          `json:"task"`
	Resources       resourceSet     `json:"resources"`
	GrantedAt       *uint64         `json:"granted_at"`
	Cancelled       bool            `json:"cancelled"`
	Released        bool            `json:"released"`
	HolderPID       uint32          `json:"holder_pid"`
	DaemonPID       uint32          `json:"daemon_pid"`
	OwnerPID        *uint32         `json:"owner_pid,omitempty"`
	TurnID          *string         `json:"turn_id,omitempty"`
	WorkloadPID     *uint32         `json:"workload_pid"`
	WorkloadStarted *uint64         `json:"workload_started,omitempty"`
	ReapSignalledAt *uint64         `json:"reap_signalled_at,omitempty"`
	Deadline        uint64          `json:"deadline"`
	RequestedAt     uint64          `json:"requested_at"`
	DurationSeconds uint64          `json:"duration_seconds"`
	WaitingOn       *string         `json:"waiting_on,omitempty"`
	Admission       *admissionOwner `json:"admission,omitempty"`
}

type observation struct {
	Devices []string `json:"devices"`
	Blind   []string `json:"blind"`
	Errors  []string `json:"errors"`
}

func contains(values []string, value string) bool {
	for _, v := range values {
		if v == value {
			return true
		}
	}
	return false
}

func unavailable(key string, external []string, observed observation) bool {
	if contains(external, key) {
		return true
	}
	for _, class := range observed.Blind {
		if strings.HasPrefix(key, class) {
			return true
		}
	}
	return false
}

// blocked counts granted reservations even if cancelled or released: their
// live workload or retained device can still occupy capacity. The caller must
// reconcile those rows before invoking the scheduler.
func blocked(request resourceSet, rows []reservation, policy resourcePolicy, observed observation, excludeTask string, queuedBefore int) bool {
	held := make([]resourceSet, 0, len(rows))
	for _, row := range rows {
		if row.GrantedAt != nil && (excludeTask == "" || row.Task != excludeTask) {
			held = append(held, row.Resources)
		}
	}
	var external []string
	for _, device := range observed.Devices {
		owned := false
		for _, resources := range held {
			if contains(resources.Exclusive, device) {
				owned = true
				break
			}
		}
		if !owned {
			external = append(external, device)
		}
	}
	if request.ResidentDevices > 0 {
		for _, key := range request.Exclusive {
			if unavailable(key, external, observed) {
				return true
			}
		}
	}
	claims := held
	for _, row := range rows[:queuedBefore] {
		if row.GrantedAt != nil || row.Cancelled || row.Released {
			continue
		}
		claim := row.Resources
		claim.Exclusive = make([]string, 0, len(row.Resources.Exclusive))
		var dropped uint32
		for _, key := range row.Resources.Exclusive {
			if unavailable(key, external, observed) {
				dropped++
			} else {
				claim.Exclusive = append(claim.Exclusive, key)
			}
		}
		if dropped >= claim.ResidentDevices {
			claim.ResidentDevices = 0
		} else {
			claim.ResidentDevices -= dropped
		}
		claims = append(claims, claim)
	}
	resident, builds, desktop := uint64(request.ResidentDevices), uint64(request.NativeBuilds), uint64(request.DesktopInput)
	for _, claim := range claims {
		for _, key := range request.Exclusive {
			if contains(claim.Exclusive, key) {
				return true
			}
		}
		resident += uint64(claim.ResidentDevices)
		builds += uint64(claim.NativeBuilds)
		desktop += uint64(claim.DesktopInput)
	}
	return request.ResidentDevices > 0 && resident > uint64(policy.ResidentDevices) ||
		request.NativeBuilds > 0 && builds > uint64(policy.NativeBuilds) ||
		request.DesktopInput > 0 && desktop > uint64(policy.DesktopInput)
}

func schedule(rows []reservation, policy resourcePolicy, observed observation, now uint64) {
	for i := range rows {
		row := &rows[i]
		if row.GrantedAt != nil || row.Cancelled || row.Released {
			continue
		}
		if !blocked(row.Resources, rows, policy, observed, "", i) {
			stamp := now
			row.GrantedAt = &stamp
		}
	}
}
