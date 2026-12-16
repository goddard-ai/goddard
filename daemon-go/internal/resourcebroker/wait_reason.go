package resourcebroker

import (
	"fmt"
	"strings"
)

func sharesCapacity(a, b resourceSet) bool {
	for _, key := range a.Exclusive {
		if contains(b.Exclusive, key) {
			return true
		}
	}
	return a.ResidentDevices > 0 && b.ResidentDevices > 0 || a.NativeBuilds > 0 && b.NativeBuilds > 0 || a.DesktopInput > 0 && b.DesktopInput > 0
}

func externalDevices(rows []reservation, obs observation) []string {
	var external []string
	for _, key := range obs.Devices {
		owned := false
		for _, row := range rows {
			if row.GrantedAt != nil && contains(row.Resources.Exclusive, key) {
				owned = true
				break
			}
		}
		if !owned {
			external = append(external, key)
		}
	}
	return external
}

func holderLabel(row reservation, obs observation, processes processState) string {
	label := "task " + row.Task
	if row.Cancelled || row.Released {
		if row.WorkloadPID != nil && processes.groupAlive(*row.WorkloadPID) {
			return fmt.Sprintf("%s (released; workload process group %d still running)", label, *row.WorkloadPID)
		}
		for _, key := range row.Resources.Exclusive {
			if residentDevice(key) && retainedDevice(key, obs) {
				return fmt.Sprintf("%s (released; device %s retained)", label, key)
			}
		}
	}
	return label
}

func waitReason(row reservation, position int, rows []reservation, policy resourcePolicy, obs observation, external []string, processes processState) string {
	r := row.Resources
	if r.ResidentDevices > 0 {
		for _, key := range r.Exclusive {
			for _, class := range obs.Blind {
				if strings.HasPrefix(key, class) {
					return "device inventory could not be probed"
				}
			}
		}
		for _, key := range r.Exclusive {
			if contains(external, key) {
				return fmt.Sprintf("device %s is running outside Goddard", key)
			}
		}
	}
	for _, key := range r.Exclusive {
		for _, held := range rows {
			if held.GrantedAt != nil && contains(held.Resources.Exclusive, key) {
				return fmt.Sprintf("device %s held by %s", key, holderLabel(held, obs, processes))
			}
		}
	}
	for _, earlier := range rows[:position] {
		if earlier.GrantedAt == nil && !earlier.Cancelled && !earlier.Released && sharesCapacity(earlier.Resources, r) {
			return fmt.Sprintf("queued behind an earlier reservation (%s)", earlier.ID)
		}
	}
	var exhausted []string
	report := func(name string, requested, limit uint32, count func(resourceSet) uint32) {
		if requested == 0 {
			return
		}
		var used uint64
		var holders []string
		for _, held := range rows {
			if held.GrantedAt != nil && count(held.Resources) > 0 {
				used += uint64(count(held.Resources))
				holders = append(holders, holderLabel(held, obs, processes))
			}
		}
		if uint64(requested)+used > uint64(limit) {
			exhausted = append(exhausted, fmt.Sprintf("%s %d/%d held by %s", name, used, limit, strings.Join(holders, ", ")))
		}
	}
	report("resident devices", r.ResidentDevices, policy.ResidentDevices, func(s resourceSet) uint32 { return s.ResidentDevices })
	report("native builds", r.NativeBuilds, policy.NativeBuilds, func(s resourceSet) uint32 { return s.NativeBuilds })
	report("desktop input", r.DesktopInput, policy.DesktopInput, func(s resourceSet) uint32 { return s.DesktopInput })
	if len(exhausted) > 0 {
		return strings.Join(exhausted, "; ")
	}
	return "host capacity"
}
