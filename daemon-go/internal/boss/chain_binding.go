package boss

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ChainBinding identifies the current attempt that owns an employee, or a
// superseded historical binding. Nil means the employee has no chain.
type ChainBinding struct {
	Stale             bool
	ChainID           string
	ChainStatus       string
	AttemptID         string
	DefinitionVersion uint64
	DispatchID        string
	StepStatus        string
	Terminal          bool
}

// FindChainBinding mirrors Rust's current-attempt precedence over earlier
// stale references. The caller must validate the complete Boss state and keep
// it stable until the dependent operation. This does not verify workspace
// lineage or record the chain's Starting observation.
func FindChainBinding(rawState json.RawMessage, session string) (*ChainBinding, error) {
	id, err := wireuuid.Normalize(session)
	if err != nil {
		return nil, err
	}
	state, err := continuityObject(rawState)
	if err != nil {
		return nil, err
	}
	chains, err := continuityArray(state, "chains")
	if err != nil {
		return nil, err
	}
	stale := false
	for _, raw := range chains {
		chain, err := continuityObject(raw)
		if err != nil {
			return nil, err
		}
		steps, err := continuityArray(chain, "steps")
		if err != nil {
			return nil, err
		}
		index, err := continuityRequired[uint64](chain, "currentStep")
		if err != nil {
			return nil, err
		}
		if index >= uint64(len(steps)) {
			return nil, errors.New("invalid current chain step")
		}
		step, err := continuityObject(steps[index])
		if err != nil {
			return nil, err
		}
		attempts, err := continuityArray(step, "attempts")
		if err != nil {
			return nil, err
		}
		if len(attempts) > 0 {
			attempt, err := continuityObject(attempts[len(attempts)-1])
			if err != nil {
				return nil, err
			}
			employee, err := optionalPlanUUID(attempt, "employeeId")
			if err != nil {
				return nil, err
			}
			if employee == id {
				binding := &ChainBinding{}
				binding.ChainID, err = continuityUUID(chain, "id")
				if err != nil {
					return nil, err
				}
				binding.ChainStatus, err = continuityRequired[string](chain, "status")
				if err != nil || !validChainStatus(binding.ChainStatus) {
					return nil, errors.New("invalid chain status")
				}
				binding.AttemptID, err = continuityUUID(attempt, "id")
				if err != nil {
					return nil, err
				}
				binding.DefinitionVersion, err = continuityRequired[uint64](attempt, "definitionVersion")
				if err != nil {
					return nil, err
				}
				binding.DispatchID, err = continuityUUID(attempt, "dispatchId")
				if err != nil {
					return nil, err
				}
				binding.StepStatus, err = continuityRequired[string](attempt, "status")
				if err != nil || !validChainStepStatus(binding.StepStatus) {
					return nil, errors.New("invalid chain attempt status")
				}
				binding.Terminal = continuityPresent(attempt["terminal"])
				return binding, nil
			}
		}
		for _, rawStep := range steps {
			other, err := continuityObject(rawStep)
			if err != nil {
				return nil, err
			}
			attempts, err := continuityArray(other, "attempts")
			if err != nil {
				return nil, err
			}
			for _, rawAttempt := range attempts {
				attempt, err := continuityObject(rawAttempt)
				if err != nil {
					return nil, err
				}
				employee, err := optionalPlanUUID(attempt, "employeeId")
				if err != nil {
					return nil, err
				}
				if employee == id {
					stale = true
				}
			}
		}
	}
	if stale {
		return &ChainBinding{Stale: true}, nil
	}
	return nil, nil
}
func validChainStatus(status string) bool {
	switch status {
	case "waiting", "queued", "starting", "working", "waitingForEmployee", "checkingHandoff", "pausing", "cancelling", "paused", "completed", "cancelled":
		return true
	}
	return false
}
func validChainStepStatus(status string) bool {
	switch status {
	case "notStarted", "waiting", "queued", "starting", "working", "waitingForEmployee", "checkingHandoff", "succeeded", "failed", "cancelled":
		return true
	}
	return false
}

// ErrChainDispatchStopped requires the caller to run the queued employee's
// stop and settlement path. A stale or paused chain must not reach the broker.
var ErrChainDispatchStopped = errors.New("chain attempt no longer permits queued dispatch")

func checkQueuedChainBinding(state json.RawMessage, session string) (*ChainBinding, error) {
	binding, err := FindChainBinding(state, session)
	if err != nil {
		return nil, err
	}
	if binding != nil && (binding.Stale || binding.ChainStatus != "queued" || binding.StepStatus != "queued") {
		return binding, ErrChainDispatchStopped
	}
	return binding, nil
}
