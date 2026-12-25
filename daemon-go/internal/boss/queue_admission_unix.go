//go:build darwin || linux

package boss

import (
	"encoding/hex"
	"encoding/json"
	"errors"
	"math"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

// QueuedAdmission is the exact broker request for one accepted generation.
type QueuedAdmission struct {
	Session     string
	Generation  uint64
	Reservation string
	Operation   resourcebroker.Operation
}

// BuildQueuedAdmission derives Rust's resource and model claim from a stable
// Boss snapshot. The caller must validate the complete state and employee,
// hold the employee lifecycle gate, reconcile host policy and all other
// scheduler gates, and revalidate the snapshot across the broker operation.
// This function does not grant capacity or authorize launch.
func BuildQueuedAdmission(rawState, rawEmployee json.RawMessage) (QueuedAdmission, error) {
	var out QueuedAdmission
	state, err := continuityObject(rawState)
	if err != nil {
		return out, err
	}
	employee, err := continuityObject(rawEmployee)
	if err != nil {
		return out, err
	}
	out.Session, err = continuityUUID(employee, "sessionId")
	if err != nil {
		return out, err
	}
	identity, err := continuityObject(state["identity"])
	if err != nil {
		return out, err
	}
	daemon, err := continuityUUID(identity, "id")
	if err != nil {
		return out, err
	}
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return out, err
	}
	out.Generation, err = continuityRequired[uint64](ticket, "generation")
	if err != nil {
		return out, err
	}
	out.Reservation, err = queuedReservationID(out.Session, out.Generation)
	if err != nil {
		return out, err
	}
	provider, err := continuityRequired[string](ticket, "provider")
	if err != nil {
		return out, err
	}
	provider, err = admissionProvider(provider)
	if err != nil {
		return out, err
	}
	model, err := continuityRequired[string](ticket, "model")
	if err != nil {
		return out, err
	}
	purpose, err := planStringDefault(employee, "jobTitle", "")
	if err != nil {
		return out, err
	}
	force, err := bossBoolDefault(ticket, "forceStart")
	if err != nil {
		return out, err
	}
	burst, err := bossBoolDefault(ticket, "allowBurst")
	if err != nil {
		return out, err
	}
	human, err := bossBoolDefault(ticket, "humanInteraction")
	if err != nil {
		return out, err
	}
	claim := resourcebroker.AdmissionClaim{Daemon: daemon, Provider: provider, Model: model, LiveLimit: math.MaxUint32, HardCap: math.MaxUint32, AllowBurst: burst || force, SkipWaitOrder: force}
	if !human && continuityPresent(state["resourcePolicy"]) {
		policy, err := continuityObject(state["resourcePolicy"])
		if err != nil {
			return out, err
		}
		rules, err := continuityArray(policy, "modelLimits")
		if err != nil {
			return out, err
		}
		for _, raw := range rules {
			rule, err := continuityObject(raw)
			if err != nil {
				return out, err
			}
			ruleProvider, err := continuityRequired[string](rule, "provider")
			if err != nil {
				return out, err
			}
			ruleProvider, err = admissionProvider(ruleProvider)
			if err != nil {
				return out, err
			}
			ruleModel, err := continuityRequired[string](rule, "model")
			if err != nil {
				return out, err
			}
			if ruleProvider == provider && ruleModel == model {
				claim.LiveLimit, err = continuityRequired[uint32](rule, "liveLimit")
				if err != nil {
					return out, err
				}
				claim.HardCap, err = continuityRequired[uint32](rule, "hardCap")
				if err != nil {
					return out, err
				}
				break
			}
		}
	}
	resources := resourcebroker.ResourceSet{Exclusive: []string{}}
	if _, ok := ticket["resources"]; ok {
		fields, err := continuityObject(ticket["resources"])
		if err != nil {
			return out, err
		}
		if raw, ok := fields["exclusive"]; ok {
			if err = json.Unmarshal(raw, &resources.Exclusive); err != nil || resources.Exclusive == nil {
				return out, errors.New("invalid admission exclusive resources")
			}
		}
		if _, ok := fields["resident_devices"]; ok {
			resources.ResidentDevices, err = continuityRequired[uint32](fields, "resident_devices")
			if err != nil {
				return out, err
			}
		}
		if _, ok := fields["native_builds"]; ok {
			resources.NativeBuilds, err = continuityRequired[uint32](fields, "native_builds")
			if err != nil {
				return out, err
			}
		}
		if _, ok := fields["desktop_input"]; ok {
			resources.DesktopInput, err = continuityRequired[uint32](fields, "desktop_input")
			if err != nil {
				return out, err
			}
		}
	}
	out.Operation = resourcebroker.Operation{Action: "admission", ID: out.Reservation, Resources: resources, Purpose: purpose, Claim: claim}
	return out, nil
}

func queuedReservationID(session string, generation uint64) (string, error) {
	decoded, err := hex.DecodeString(strings.ReplaceAll(session, "-", ""))
	if err != nil || len(decoded) != 16 {
		return "", errors.New("invalid queued admission session")
	}
	for i := 15; i >= 8; i-- {
		decoded[i] ^= byte(generation)
		generation >>= 8
	}
	hexID := hex.EncodeToString(decoded)
	return hexID[:8] + "-" + hexID[8:12] + "-" + hexID[12:16] + "-" + hexID[16:20] + "-" + hexID[20:], nil
}

func admissionProvider(provider string) (string, error) {
	switch provider {
	case "antigravity", "amp", "claude", "codex", "copilot", "cursor", "devin", "droid", "fx", "goose", "grok", "kimi", "muse", "pi":
		return provider, nil
	case "deepSeek":
		return "deepseek", nil
	case "openCode", "openCode2":
		return "opencode", nil
	case "ohMyPi":
		return "ohmypi", nil
	default:
		return "", errors.New("invalid admission provider")
	}
}

// TryQueuedAdmission submits a prepared request to the host broker. The caller
// must own the lifecycle gate and reconcile an uncertain broker result before
// releasing a reservation. A granted row is evidence of capacity, not launch
// authority: before committing dispatch the caller must recheck the ticket,
// model policy, exact reservation contents, and every other admission gate.
func TryQueuedAdmission(broker *resourcebroker.Broker, request QueuedAdmission) (bool, resourcebroker.Status, error) {
	if broker == nil {
		return false, resourcebroker.Status{}, errors.New("resource broker is unavailable")
	}
	status, err := broker.Operate(request.Session, "", request.Operation)
	if err != nil {
		return false, resourcebroker.Status{}, err
	}
	granted, err := resourcebroker.VerifyAdmissionStatus(status, request.Session, request.Reservation, request.Operation.Resources, request.Operation.Claim)
	if err != nil {
		return false, status, err
	}
	return granted, status, nil
}
