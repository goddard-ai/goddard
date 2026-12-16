package resourcebroker

import (
	"errors"
	"sort"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// validateResources normalizes a copy so failed requests never mutate caller
// state. An empty set is allowed only for daemon-owned admission tickets.
func validateResources(input resourceSet, policy resourcePolicy, allowEmpty bool) (resourceSet, error) {
	r := input
	r.Exclusive = append([]string(nil), input.Exclusive...)
	for i, key := range r.Exclusive {
		switch {
		case strings.HasPrefix(key, "ios:"):
			id, err := wireuuid.Normalize(strings.TrimPrefix(key, "ios:"))
			if err != nil {
				return resourceSet{}, errors.New("iOS resource must name a simulator UUID")
			}
			r.Exclusive[i] = "ios:" + strings.ToUpper(id)
		case key == "android:":
			return resourceSet{}, errors.New("Android resource must name an AVD")
		case key == "linux:":
			return resourceSet{}, errors.New("Linux resource must name a VM")
		}
	}
	sort.Strings(r.Exclusive)
	r.Exclusive = compactStrings(r.Exclusive)
	if len(r.Exclusive) > 32 {
		return resourceSet{}, errors.New("exclusive resource names must contain 1–256 bytes (at most 32 names)")
	}
	var devices uint32
	for _, key := range r.Exclusive {
		if strings.TrimSpace(key) == "" || len(key) > 256 {
			return resourceSet{}, errors.New("exclusive resource names must contain 1–256 bytes (at most 32 names)")
		}
		if residentDevice(key) {
			devices++
		}
	}
	if devices != r.ResidentDevices {
		return resourceSet{}, errors.New("resident_devices must equal the number of ios:<UDID>/android:<AVD>/linux:<name> exclusive resources")
	}
	if r.ResidentDevices > policy.ResidentDevices || r.NativeBuilds > policy.NativeBuilds || r.DesktopInput > policy.DesktopInput {
		return resourceSet{}, errors.New("request exceeds host capacity policy")
	}
	if !allowEmpty && len(r.Exclusive) == 0 && r.NativeBuilds == 0 && r.DesktopInput == 0 {
		return resourceSet{}, errors.New("request must name at least one resource")
	}
	return r, nil
}
