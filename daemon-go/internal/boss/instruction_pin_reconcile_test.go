package boss

import (
	"encoding/json"
	"os"
	"reflect"
	"strings"
	"testing"
)

func TestReconcileInstructionPinsMatchesRustFixtures(t *testing.T) {
	raw, err := os.ReadFile("../../testdata/boss_instruction_reconcile.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Name     string                     `json:"name"`
		Now      uint64                     `json:"now"`
		Input    map[string]json.RawMessage `json:"input"`
		Expected json.RawMessage            `json:"expectedPins"`
	}
	if err = json.Unmarshal(raw, &cases); err != nil || len(cases) == 0 {
		t.Fatalf("invalid reconciliation fixtures: %v", err)
	}
	for _, tc := range cases {
		t.Run(tc.Name, func(t *testing.T) {
			if err := reconcileInstructionPins(tc.Input, tc.Now); err != nil {
				t.Fatal(err)
			}
			var actual, expected any
			if err := json.Unmarshal(tc.Input["instructionPins"], &actual); err != nil {
				t.Fatal(err)
			}
			if err := json.Unmarshal(tc.Expected, &expected); err != nil {
				t.Fatal(err)
			}
			if !reflect.DeepEqual(actual, expected) {
				t.Fatalf("pins differ from Rust fixture: %s", tc.Input["instructionPins"])
			}
		})
	}
}

func TestReconcileInstructionPinsRequiresCompletedOutcomeEvidence(t *testing.T) {
	const done = "10000000-0000-4000-8000-000000000001"
	const empty = "10000000-0000-4000-8000-000000000002"
	const cancelled = "10000000-0000-4000-8000-000000000003"
	const noTime = "10000000-0000-4000-8000-000000000004"
	evidence := strings.Repeat("é", 501)
	raw, err := json.Marshal(map[string]any{
		"outcomes": []any{
			map[string]any{"id": done, "state": "completed", "completedAt": 8, "evidence": evidence},
			map[string]any{"id": empty, "state": "completed", "completedAt": 8, "evidence": "  "},
			map[string]any{"id": cancelled, "state": "cancelled", "completedAt": 8, "evidence": "proof"},
			map[string]any{"id": noTime, "state": "completed", "evidence": "proof"},
		},
		"instructionPins": []any{
			map[string]any{"state": "active", "revision": 4, "retireOn": map[string]any{"type": "outcomeCompleted", "outcomeId": done}},
			map[string]any{"state": "active", "revision": 2, "retireOn": map[string]any{"type": "outcomeCompleted", "outcomeId": empty}},
			map[string]any{"state": "active", "revision": 3, "retireOn": map[string]any{"type": "outcomeCompleted", "outcomeId": cancelled}},
			map[string]any{"state": "candidate", "revision": 1, "retireOn": map[string]any{"type": "outcomeCompleted", "outcomeId": done}},
			map[string]any{"state": "active", "revision": 1, "retireOn": map[string]any{"type": "outcomeCompleted", "outcomeId": noTime}},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	state, err := continuityObject(raw)
	if err != nil {
		t.Fatal(err)
	}
	if err = reconcileInstructionPins(state, 123); err != nil {
		t.Fatal(err)
	}
	var pins []struct {
		State      string `json:"state"`
		Revision   uint64 `json:"revision"`
		UpdatedAt  uint64 `json:"updatedAt"`
		Resolution *struct {
			At           uint64  `json:"at"`
			Evidence     string  `json:"evidence"`
			SupersededBy *string `json:"supersededBy"`
		} `json:"resolution"`
	}
	if err = json.Unmarshal(state["instructionPins"], &pins); err != nil || len(pins) != 5 {
		t.Fatalf("pins: %s, %v", state["instructionPins"], err)
	}
	first := pins[0]
	wantEvidence := "Linked outcome " + done + " completed; evidence: " + strings.Repeat("é", 500) + " […]"
	if first.State != "retired" || first.Revision != 5 || first.UpdatedAt != 123 || first.Resolution == nil || first.Resolution.At != 123 || first.Resolution.Evidence != wantEvidence || first.Resolution.SupersededBy != nil {
		t.Fatalf("unexpected retirement: %+v", first)
	}
	for _, pin := range pins[1:] {
		if pin.Resolution != nil || pin.State == "retired" {
			t.Fatalf("retired without qualifying evidence: %+v", pin)
		}
	}
	before := string(state["instructionPins"])
	if err = reconcileInstructionPins(state, 456); err != nil || string(state["instructionPins"]) != before {
		t.Fatalf("reconciliation was not idempotent: %v", err)
	}
}
