//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

// ReconcileHostResourcePolicy applies the Boss's configured host policy to
// the shared broker, as the Rust scheduler does before admission. The caller
// must validate the complete Boss snapshot and retain authority to reconcile
// it; if the Boss policy can change concurrently, it must recheck before
// admitting work. A missing host override leaves the broker policy untouched.
func ReconcileHostResourcePolicy(broker *resourcebroker.Broker, rawState json.RawMessage) (bool, error) {
	if broker == nil {
		return false, errors.New("resource broker is unavailable")
	}
	policy, present, err := desiredHostPolicy(rawState)
	if err != nil || !present {
		return false, err
	}
	return broker.ReconcilePolicy(policy)
}

func desiredHostPolicy(rawState json.RawMessage) (resourcebroker.ResourcePolicy, bool, error) {
	var empty resourcebroker.ResourcePolicy
	state, err := continuityObject(rawState)
	if err != nil {
		return empty, false, err
	}
	if !continuityPresent(state["resourcePolicy"]) {
		return empty, false, nil
	}
	policy, err := continuityObject(state["resourcePolicy"])
	if err != nil {
		return empty, false, err
	}
	if !continuityPresent(policy["host"]) {
		return empty, false, nil
	}
	host, err := decodeHostPolicy(policy["host"])
	return host, err == nil, err
}
func decodeHostPolicy(raw json.RawMessage) (resourcebroker.ResourcePolicy, error) {
	var empty resourcebroker.ResourcePolicy
	host, err := continuityObject(raw)

	if err != nil {
		return empty, err
	}
	if len(host) != 3 {
		return empty, errors.New("invalid host resource policy")
	}
	resident, err := continuityRequired[uint32](host, "resident_devices")
	if err != nil {
		return empty, err
	}
	builds, err := continuityRequired[uint32](host, "native_builds")
	if err != nil {
		return empty, err
	}
	desktop, err := continuityRequired[uint32](host, "desktop_input")
	if err != nil {
		return empty, err
	}
	return resourcebroker.ResourcePolicy{ResidentDevices: resident, NativeBuilds: builds, DesktopInput: desktop}, nil
}
