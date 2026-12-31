//go:build darwin || linux

package boss

import (
	"encoding/json"
	"testing"
)

func TestBossDeletePersona(t *testing.T) {
	const id = `"20000000-0000-4000-8000-000000000001"`
	op := planFields{"personaId": json.RawMessage(id)}
	for _, protect := range []string{
		`"personaId":` + id,
		`"employeePersonaId":` + id,
		`"specialistPersonaIds":{"researcher":` + id + `}`,
		`"employees":[{"personaId":` + id + `}]`,
		`"retiredEmployees":[{"personaId":` + id + `}]`,
		`"retiredEmployees":[{}]`,
		`"employees":[]`,
	} {
		state, err := continuityObject(json.RawMessage(`{"personas":[{"id":` + id + `}],` + protect + `}`))
		if err != nil {
			t.Fatal(err)
		}
		before := string(state["personas"])
		err = deletePersona(state, op)
		if protect == `"employees":[]` {
			if err != nil || string(state["personas"]) != "[]" {
				t.Fatal(err)
			}
			if err = deletePersona(state, op); err == nil {
				t.Fatal("missing persona accepted")
			}
		} else if err == nil || string(state["personas"]) != before {
			t.Fatal(protect, err)
		}
	}
}
