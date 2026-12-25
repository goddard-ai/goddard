package boss

import (
	"encoding/json"
	"errors"
	"os"
	"reflect"
	"testing"
)

func TestChainBindingMatchesRust(t *testing.T) {
	raw, err := os.ReadFile("../../testdata/boss_chain_binding.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Name, Session string
		Chains        json.RawMessage `json:"chains"`
		Expected      *struct {
			Stale             bool   `json:"stale"`
			ChainID           string `json:"chainId"`
			ChainStatus       string `json:"chainStatus"`
			AttemptID         string `json:"attemptId"`
			DefinitionVersion uint64 `json:"definitionVersion"`
			DispatchID        string `json:"dispatchId"`
			StepStatus        string `json:"stepStatus"`
			Terminal          bool   `json:"terminal"`
		} `json:"expected"`
	}
	if err = json.Unmarshal(raw, &cases); err != nil || len(cases) == 0 {
		t.Fatalf("fixture: %v", err)
	}
	for _, tc := range cases {
		t.Run(tc.Name, func(t *testing.T) {
			state, err := json.Marshal(map[string]any{"chains": tc.Chains})
			if err != nil {
				t.Fatal(err)
			}
			actual, err := FindChainBinding(state, tc.Session)
			if err != nil {
				t.Fatal(err)
			}
			var expected *ChainBinding
			if tc.Expected != nil {
				expected = &ChainBinding{Stale: tc.Expected.Stale, ChainID: tc.Expected.ChainID, ChainStatus: tc.Expected.ChainStatus, AttemptID: tc.Expected.AttemptID, DefinitionVersion: tc.Expected.DefinitionVersion, DispatchID: tc.Expected.DispatchID, StepStatus: tc.Expected.StepStatus, Terminal: tc.Expected.Terminal}
			}
			if !reflect.DeepEqual(actual, expected) {
				t.Fatalf("binding=%+v want=%+v", actual, expected)
			}
			checked, err := checkQueuedChainBinding(state, tc.Session)
			stopped := expected != nil && (expected.Stale || expected.ChainStatus != "queued" || expected.StepStatus != "queued")
			if stopped != errors.Is(err, ErrChainDispatchStopped) || !reflect.DeepEqual(checked, expected) {
				t.Fatalf("queued check=%+v %v", checked, err)
			}
		})
	}
}

func TestChainBindingRejectsInvalidCurrentStep(t *testing.T) {
	_, err := FindChainBinding(json.RawMessage(`{"chains":[{"currentStep":9,"steps":[]}]}`), "20000000-0000-4000-8000-000000000001")
	if err == nil {
		t.Fatal("out-of-range chain step accepted")
	}
}
