package boss

import (
	"encoding/json"
	"errors"
)

// CounselState fills Rust's serde defaults for older rosters while keeping
// recommendation history intact. Only the current Counsel chat may read it
// through an agent connection.
func CounselState(roster json.RawMessage, caller string) (map[string]json.RawMessage, error) {
	if len(roster) == 0 {
		roster = json.RawMessage(`{}`)
	}
	state, err := continuityObject(roster)
	if err != nil {
		return nil, err
	}
	fields, err := counselFields(state)
	if err != nil {
		return nil, err
	}
	if caller != "" {
		id, err := continuityUUID(fields, "sessionId")
		if err != nil || id != caller {
			return nil, errors.New("only Counsel or the human can inspect or propose advice")
		}
	}
	return fields, nil
}

func counselFields(state map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	fields := map[string]json.RawMessage{
		"sessionId": json.RawMessage("null"), "recommendations": json.RawMessage("[]"), "reviewedActivity": json.RawMessage("null"), "recommendationTurns": json.RawMessage("[]"), "identity": json.RawMessage("null"), "revision": json.RawMessage("0"),
	}
	if continuityPresent(state["counsel"]) {
		if err := json.Unmarshal(state["counsel"], &fields); err != nil {
			return nil, err
		}
	}
	return fields, nil
}
