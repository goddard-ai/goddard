//go:build darwin || linux

package boss

import (
	"encoding/json"
	"testing"
	"time"
)

func TestBossAttention(t *testing.T) {
	for _, key := range []string{"employees", "retiredEmployees"} {
		t.Run(key, func(t *testing.T) {
			gate, db, coordinator, employee, unknown := reportRoster(t)
			ctx := t.Context()
			if key == "retiredEmployees" {
				raw, rev, err := ReadSnapshot(ctx, db)
				if err != nil {
					t.Fatal(err)
				}
				state, err := continuityObject(raw)
				if err != nil {
					t.Fatal(err)
				}
				state[key] = state["employees"]
				state["employees"] = json.RawMessage("[]")
				state["revision"] = json.RawMessage("2")
				raw, err = json.Marshal(state)
				if err != nil {
					t.Fatal(err)
				}
				if _, err = SaveSnapshot(ctx, db, &rev, raw); err != nil {
					t.Fatal(err)
				}
			}
			edit := func(caller, body string) error {
				t.Helper()
				op, err := continuityObject(json.RawMessage(body))
				if err != nil {
					t.Fatal(err)
				}
				_, err = gate.EditRoster(ctx, db, caller, op, nil)
				return err
			}
			const goals = `{"type":"markGoalsViewed"}`
			view := `{"type":"markEmployeeViewed","sessionId":"` + employee + `"}`
			flag := `{"type":"setEmployeeAttention","sessionId":"` + employee + `","needsAttention":`
			_, before, err := ReadSnapshot(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			for _, body := range []string{goals, view, flag + "true}"} {
				if edit(employee, body) == nil {
					t.Fatal("employee edited roster", body)
				}
			}
			for _, body := range []string{flag + "null}", flag + `"true"}`, `{"type":"markEmployeeViewed","sessionId":"` + unknown + `"}`} {
				if edit("", body) == nil {
					t.Fatal("accepted", body)
				}
			}
			_, after, err := ReadSnapshot(ctx, db)
			if err != nil || before != after {
				t.Fatal(before, after, err)
			}
			start := time.Now().Unix()
			if err := edit("", goals); err != nil {
				t.Fatal(err)
			}
			for _, step := range []struct {
				body            string
				flagged, viewed bool
			}{
				{flag + "true}", true, false},
				{view, true, true},
				{flag + "true}", true, false},
				{view, true, true},
				{flag + "false}", false, true},
			} {
				if err := edit(coordinator, step.body); err != nil {
					t.Fatal(err)
				}
				raw, _, err := ReadSnapshot(ctx, db)
				if err != nil {
					t.Fatal(err)
				}
				state, err := continuityObject(raw)
				if err != nil {
					t.Fatal(err)
				}
				if stamp, err := continuityRequired[int64](state, "goalsViewedAt"); err != nil || stamp < start || stamp > time.Now().Unix() {
					t.Fatal(stamp, err)
				}
				rows, err := continuityArray(state, key)
				if err != nil || len(rows) != 1 {
					t.Fatal(err)
				}
				row, err := continuityObject(rows[0])
				if err != nil {
					t.Fatal(err)
				}
				if got, err := continuityRequired[bool](row, "needsAttention"); err != nil || got != step.flagged {
					t.Fatal(step, got, err)
				}
				if step.viewed {
					if stamp, err := continuityRequired[int64](row, "attentionViewedAt"); err != nil || stamp < start || stamp > time.Now().Unix() {
						t.Fatal(step, stamp, err)
					}
				} else if _, present := row["attentionViewedAt"]; present {
					t.Fatal("stale view stamp", step)
				}
			}
		})
	}
}
