package boss

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

var ErrScopedBossViewUnavailable = errors.New("Boss view is unavailable for this scoped caller")

// ProjectScopedView applies the Rust Boss view redactions to a scoped caller. The caller must already be fenced
// against credential and runtime retirement.
func ProjectScopedView(raw json.RawMessage, caller string) (json.RawMessage, error) {
	caller, err := wireuuid.Normalize(caller)
	if err != nil {
		return nil, err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	isSession := func(fields map[string]json.RawMessage) (bool, error) {
		if !continuityPresent(fields["sessionId"]) {
			return false, nil
		}
		id, err := continuityUUID(fields, "sessionId")
		return id == caller, err
	}
	main, err := isSession(state)
	if err != nil {
		return nil, err
	}
	if continuityPresent(state["counsel"]) {
		counsel, err := continuityObject(state["counsel"])
		if err != nil {
			return nil, err
		}
		isCounsel, err := isSession(counsel)
		if err != nil {
			return nil, err
		}
		if isCounsel {
			return nil, ErrScopedBossViewUnavailable
		}
	}
	if !main {
		authorized := false
		var employee map[string]json.RawMessage
		for _, group := range []string{"planning", "employees"} {
			records, err := continuityArray(state, group)
			if err != nil {
				return nil, err
			}
			for _, rawRecord := range records {
				record, err := continuityObject(rawRecord)
				if err != nil {
					return nil, err
				}
				match, err := isSession(record)
				if err != nil {
					return nil, err
				}
				if !match {
					continue
				}
				if group == "planning" {
					authorized = true
					break
				}
				employee = record
				grant, err := bossBoolDefault(record, "bossAuthority")
				if err != nil {
					return nil, err
				}
				expired, err := bossEmployeeExpired(record)
				if err != nil {
					return nil, err
				}
				authorized = grant && !expired
				break
			}
			if authorized {
				break
			}
		}
		if !authorized {
			if employee == nil {
				return nil, ErrScopedBossViewUnavailable
			}
			if err := projectEmployeeView(state, caller, employee); err != nil {
				return nil, err
			}
		}
		state["instructionPins"] = json.RawMessage(`[]`)
	}
	state["counsel"] = json.RawMessage(`{"sessionId":null,"recommendations":[],"reviewedActivity":null,"recommendationTurns":[],"identity":null,"revision":0}`)
	return json.Marshal(state)
}

func projectEmployeeView(state map[string]json.RawMessage, caller string, employee map[string]json.RawMessage) error {
	persona, err := continuityUUID(employee, "personaId")
	if err != nil {
		return err
	}
	visible := make(map[string]bool)
	outcomes := make(map[string]bool)
	for _, group := range []string{"employees", "retiredEmployees"} {
		err = filterViewRecords(state, group, false, func(record map[string]json.RawMessage) (bool, error) {
			id, err := continuityUUID(record, "sessionId")
			if err != nil {
				return false, err
			}
			supervisor, err := continuityUUID(record, "supervisorId")
			if err != nil || (id != caller && supervisor != caller) {
				return false, err
			}
			visible[id] = true
			if group == "employees" && continuityPresent(record["assignment"]) {
				assignment, err := continuityObject(record["assignment"])
				if err != nil {
					return false, err
				}
				outcome, err := continuityUUID(assignment, "outcomeId")
				if err != nil {
					return false, err
				}
				outcomes[outcome] = true
			}
			return true, nil
		})
		if err != nil {
			return err
		}
	}
	if raw := state["employeePromptControls"]; len(raw) > 0 {
		var controls map[string]composerControl
		if err := json.Unmarshal(raw, &controls); err != nil {
			return err
		}
		for id, c := range controls {
			if !visible[id] {
				delete(controls, id)
				continue
			}
			if c.Successor != nil && !visible[*c.Successor] {
				c.Successor = nil
				controls[id] = c
			}
		}
		if len(controls) == 0 {
			delete(state, "employeePromptControls")
		} else {
			state["employeePromptControls"], err = json.Marshal(controls)
			if err != nil {
				return err
			}
		}
	}
	for _, rule := range []struct {
		group, key string
		allowed    map[string]bool
		omitEmpty  bool
	}{
		{"personas", "id", map[string]bool{persona: true}, false},
		{"outbox", "sessionId", visible, true},
		{"waveOutbox", "supervisorId", map[string]bool{caller: true}, true},
		{"outcomes", "id", outcomes, false},
	} {
		err = filterViewRecords(state, rule.group, rule.omitEmpty, func(record map[string]json.RawMessage) (bool, error) {
			id, err := continuityUUID(record, rule.key)
			return rule.allowed[id], err
		})
		if err != nil {
			return err
		}
	}
	err = filterViewRecords(state, "completionReports", true, func(record map[string]json.RawMessage) (bool, error) {
		employee, err := continuityObject(record["employee"])
		if err != nil {
			return false, err
		}
		id, err := continuityUUID(employee, "sessionId")
		return visible[id], err
	})
	if err != nil {
		return err
	}
	err = filterViewRecords(state, "waves", true, func(record map[string]json.RawMessage) (bool, error) {
		supervisor, err := continuityUUID(record, "supervisorId")
		if err != nil || supervisor == caller {
			return supervisor == caller, err
		}
		members, err := continuityArray(record, "members")
		if err != nil {
			return false, err
		}
		for _, raw := range members {
			member, err := continuityObject(raw)
			if err != nil {
				return false, err
			}
			id, err := continuityUUID(member, "sessionId")
			if err != nil || id == caller {
				return id == caller, err
			}
		}
		return false, nil
	})
	if err != nil {
		return err
	}
	for _, key := range []string{"employeePersonaId", "specialistPersonaIds", "personaDefaultNotice", "chains"} {
		delete(state, key)
	}
	state["personaDefaults"] = json.RawMessage(`{"purposesSeeded":false,"boss":{"seenRevision":0},"employee":{"seenRevision":0},"researcher":{"seenRevision":0},"featureDeveloper":{"seenRevision":0},"bugInvestigator":{"seenRevision":0},"verifier":{"seenRevision":0}}`)
	return nil
}

func filterViewRecords(state map[string]json.RawMessage, field string, omitEmpty bool, keep func(map[string]json.RawMessage) (bool, error)) error {
	records, err := continuityArray(state, field)
	if err != nil {
		return err
	}
	retained := make([]json.RawMessage, 0, len(records))
	for _, raw := range records {
		record, err := continuityObject(raw)
		if err != nil {
			return err
		}
		include, err := keep(record)
		if err != nil {
			return err
		}
		if include {
			retained = append(retained, raw)
		}
	}
	if omitEmpty && len(retained) == 0 {
		delete(state, field)
		return nil
	}
	state[field], err = json.Marshal(retained)
	return err
}
