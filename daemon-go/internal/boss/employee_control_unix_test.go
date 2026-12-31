//go:build darwin || linux

package boss

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestEmployeePurposeAuthority(t *testing.T) {
	gate, db, coordinator, employee, other := reportRoster(t)
	ctx := t.Context()
	for _, caller := range []string{employee, other} {
		if err := gate.SetEmployeePurpose(ctx, db, caller, employee, "building"); err == nil {
			t.Fatal("unauthorized purpose edit")
		}
	}
	if err := gate.SetEmployeePurpose(ctx, db, coordinator, employee, "unknown"); err == nil {
		t.Fatal("invalid purpose")
	}
	if err := gate.SetEmployeePurpose(ctx, db, coordinator, employee, "building"); err != nil {
		t.Fatal(err)
	}
	raw, revision, err := ReadSnapshot(ctx, db)
	if err != nil || !strings.Contains(string(raw), `"purpose":"building"`) {
		t.Fatal("missing purpose", err)
	}
	retired := strings.Replace(string(raw), `"employees":`, `"retiredEmployees":`, 1)
	if _, err = SaveSnapshot(ctx, db, &revision, json.RawMessage(retired)); err != nil {
		t.Fatal(err)
	}
	if err = gate.SetEmployeePurpose(ctx, db, "", employee, "helping"); err != nil {
		t.Fatal(err)
	}
	raw, _, err = ReadSnapshot(ctx, db)
	var state struct {
		RetiredEmployees []struct {
			Purpose string
			Ticket  struct{ Generation int }
		}
	}
	if err != nil || json.Unmarshal(raw, &state) != nil || len(state.RetiredEmployees) != 1 || state.RetiredEmployees[0].Purpose != "helping" || state.RetiredEmployees[0].Ticket.Generation != 1 {
		t.Fatal("retired employee edit changed assignment", err)
	}
}
