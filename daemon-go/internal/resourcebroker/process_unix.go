//go:build darwin || linux

package resourcebroker

import (
	"errors"
	"math"
	"syscall"
)

type hostProcesses struct{}

func (hostProcesses) startTime(pid uint32) (uint64, bool) { return processStartTime(pid) }

func (hostProcesses) alive(pid uint32) bool {
	err := syscall.Kill(int(int32(pid)), 0)
	return err == nil || errors.Is(err, syscall.EPERM)
}

func (hostProcesses) groupAlive(pid uint32) bool {
	if pid <= 1 || pid > math.MaxInt32 {
		return false
	}
	err := syscall.Kill(-int(pid), 0)
	return err == nil || errors.Is(err, syscall.EPERM)
}

// reap mirrors Rust's birth-stamp fence. It is called only for an observed
// live process group. Legacy rows cannot authorize any signal.
func (p hostProcesses) reap(row *reservation, pid uint32, now uint64) {
	if pid <= 1 || pid > math.MaxInt32 || row.WorkloadStarted == nil {
		return
	}
	stamp, ok := processStartTime(pid)
	if (!ok || stamp != *row.WorkloadStarted) && p.alive(pid) {
		return
	}
	if row.ReapSignalledAt == nil {
		_ = syscall.Kill(-int(pid), syscall.SIGTERM)
		row.ReapSignalledAt = &now
	} else if now >= *row.ReapSignalledAt && now-*row.ReapSignalledAt >= 2 {
		_ = syscall.Kill(-int(pid), syscall.SIGKILL)
	}
}
