//go:build darwin || linux

package resourcebroker

import (
	"errors"
	"slices"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// VerifyAdmissionStatus checks that an observed active grant binds the exact
// task, reservation, normalized resources and admission claim. A status is a
// snapshot: callers must retain their own authority and reconcile it before
// using it after another broker transaction or an uncertain write.
func VerifyAdmissionStatus(status Status, task, id string, resources ResourceSet, claim AdmissionClaim) (bool, error) {
	var err error
	task, err = wireuuid.Normalize(task)
	if err != nil {
		return false, err
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return false, err
	}
	claim.Daemon, err = wireuuid.Normalize(claim.Daemon)
	if err != nil {
		return false, err
	}
	normalized, err := validateResources(resources, status.Policy, true)
	if err != nil {
		return false, err
	}
	for _, row := range status.Reservations {
		if row.ID != id || row.Task != task {
			continue
		}
		if row.GrantedAt == nil || row.Cancelled || row.Released {
			return false, nil
		}
		if row.Admission == nil || *row.Admission != claim || row.Resources.ResidentDevices != normalized.ResidentDevices || row.Resources.NativeBuilds != normalized.NativeBuilds || row.Resources.DesktopInput != normalized.DesktopInput || !slices.Equal(row.Resources.Exclusive, normalized.Exclusive) {
			return false, errors.New("existing admission grant does not match the queued ticket")
		}
		return true, nil
	}
	return false, nil
}
