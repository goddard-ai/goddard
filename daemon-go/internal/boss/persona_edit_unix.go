//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
)

// Keep the Markdown on disk, as the Rust service does. Only the unreferenced
// custom record leaves the roster.
func deletePersona(state, op planFields) error {
	id, err := continuityUUID(op, "personaId")
	if err != nil {
		return err
	}
	protected := errors.New("shipped persona defaults cannot be deleted; edit or reset the default instead")
	for _, key := range []string{"personaId", "employeePersonaId"} {
		if !continuityPresent(state[key]) {
			continue
		}
		assigned, err := continuityUUID(state, key)
		if err != nil {
			return err
		}
		if assigned == id {
			return protected
		}
	}
	if continuityPresent(state["specialistPersonaIds"]) {
		specialists, err := continuityObject(state["specialistPersonaIds"])
		if err != nil {
			return err
		}
		for role := range specialists {
			assigned, err := continuityUUID(specialists, role)
			if err != nil {
				return err
			}
			if assigned == id {
				return protected
			}
		}
	}
	for _, key := range []string{"employees", "retiredEmployees"} {
		employees, err := continuityArray(state, key)
		if err != nil {
			return err
		}
		for _, raw := range employees {
			employee, err := continuityObject(raw)
			if err != nil {
				return err
			}
			assigned, err := continuityUUID(employee, "personaId")
			if err != nil {
				return err
			}
			if assigned == id {
				return errors.New("persona is referenced by a current or retired employee; keep it to preserve assignment history")
			}
		}
	}
	personas, err := continuityArray(state, "personas")
	if err != nil {
		return err
	}
	for i, raw := range personas {
		persona, err := continuityObject(raw)
		if err != nil {
			return err
		}
		current, err := continuityUUID(persona, "id")
		if err != nil {
			return err
		}
		if current == id {
			state["personas"], err = json.Marshal(append(personas[:i], personas[i+1:]...))
			return err
		}
	}
	return errors.New("persona not found")
}
