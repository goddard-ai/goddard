package boss

import (
	"encoding/json"
	"errors"
	"math"
	"strings"
)

// reconcileInstructionPins mirrors the reconciliation performed by a Rust
// Boss update. The caller persists the resulting state in the same commit.
func reconcileInstructionPins(state map[string]json.RawMessage, now uint64) error {
	pins, err := continuityArray(state, "instructionPins")
	if err != nil || len(pins) == 0 {
		return err
	}
	outcomes, err := continuityArray(state, "outcomes")
	if err != nil {
		return err
	}
	type completion struct{ evidence string }
	completed := make(map[string]completion)
	for _, raw := range outcomes {
		outcome, err := continuityObject(raw)
		if err != nil {
			return err
		}
		id, err := continuityUUID(outcome, "id")
		if err != nil {
			return err
		}
		var status string
		if raw, ok := outcome["state"]; ok {
			if json.Unmarshal(raw, &status) != nil || (status != "open" && status != "completed" && status != "cancelled") {
				return errors.New("invalid Boss outcome state")
			}
		}
		if status != "completed" || !continuityPresent(outcome["completedAt"]) || !continuityPresent(outcome["evidence"]) {
			continue
		}
		if _, err = continuityRequired[uint64](outcome, "completedAt"); err != nil {
			return err
		}
		evidence, err := continuityRequired[string](outcome, "evidence")
		if err != nil {
			return err
		}
		if strings.TrimSpace(evidence) != "" {
			if _, exists := completed[id]; !exists {
				completed[id] = completion{evidence: evidence}
			}
		}
	}
	changed := false
	for i, raw := range pins {
		pin, err := continuityObject(raw)
		if err != nil {
			return err
		}
		status, err := continuityRequired[string](pin, "state")
		if err != nil || (status != "candidate" && status != "active" && status != "retired" && status != "superseded") {
			return errors.New("invalid instruction pin state")
		}
		if status != "active" || !continuityPresent(pin["retireOn"]) {
			continue
		}
		condition, err := continuityObject(pin["retireOn"])
		if err != nil {
			return err
		}
		kind, err := continuityRequired[string](condition, "type")
		if err != nil || kind != "outcomeCompleted" || len(condition) != 2 {
			return errors.New("invalid instruction pin retirement condition")
		}
		id, err := continuityUUID(condition, "outcomeId")
		if err != nil {
			return err
		}
		completion, ok := completed[id]
		if !ok {
			continue
		}
		revision, err := continuityRequired[uint64](pin, "revision")
		if err != nil || revision == math.MaxUint64 {
			return errors.New("invalid instruction pin revision")
		}
		text := []rune(completion.evidence)
		evidence := completion.evidence
		if len(text) > 500 {
			evidence = string(text[:500]) + " […]"
		}
		pin["state"], _ = json.Marshal("retired")
		pin["revision"], _ = json.Marshal(revision + 1)
		pin["updatedAt"], _ = json.Marshal(now)
		pin["resolution"], _ = json.Marshal(struct {
			At           uint64  `json:"at"`
			Evidence     string  `json:"evidence"`
			SupersededBy *string `json:"supersededBy"`
		}{now, "Linked outcome " + id + " completed; evidence: " + evidence, nil})
		pins[i], err = json.Marshal(pin)
		if err != nil {
			return err
		}
		changed = true
	}
	if changed {
		state["instructionPins"], err = json.Marshal(pins)
	}
	return err
}
