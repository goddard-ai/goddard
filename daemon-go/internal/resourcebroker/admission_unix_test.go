//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"testing"
)

func TestAdmissionCompatibility(t *testing.T) {
	var cases []struct {
		Name      string             `json:"name"`
		Rows      []json.RawMessage  `json:"rows"`
		Task      string             `json:"task"`
		ID        string             `json:"id"`
		Resources resourceSet        `json:"resources"`
		Claim     admissionOwner     `json:"claim"`
		Purpose   string             `json:"purpose"`
		OK        bool               `json:"ok"`
		Granted   bool               `json:"granted"`
		Blockers  []admissionBlocker `json:"blockers"`
		Count     int                `json:"count"`
	}
	data, err := os.ReadFile("testdata/admission.json")
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			root := t.TempDir()
			path := filepath.Join(root, "state.json")
			original, err := json.Marshal(map[string]any{"reservations": c.Rows})
			if err != nil {
				t.Fatal(err)
			}
			if err = os.WriteFile(path, original, 0600); err != nil {
				t.Fatal(err)
			}
			ledger, err := openLedger(root)
			if err != nil {
				t.Fatal(err)
			}
			outcome := admissionOutcome{}
			rows, opErr := reconcileLedgerOperation(ledger, observation{}, 100, acquireProcesses{}, brokerOperation{kind: operationAdmission, task: c.Task, id: c.ID, resources: c.Resources, claim: c.Claim, purpose: c.Purpose, admissionOutcome: &outcome})
			if err = ledger.close(); err != nil {
				t.Fatal(err)
			}
			if (opErr == nil) != c.OK {
				t.Fatalf("operation error: %v", opErr)
			}
			if !c.OK {
				after, err := os.ReadFile(path)
				if err != nil || string(after) != string(original) || outcome.ID != "" {
					t.Fatal("failed admission changed state or returned authority")
				}
				return
			}
			if outcome.ID != c.ID || outcome.Granted != c.Granted || len(rows) != c.Count || len(outcome.Blockers) != len(c.Blockers) || (len(c.Blockers) > 0 && !reflect.DeepEqual(outcome.Blockers, c.Blockers)) {
				t.Fatalf("rows=%d outcome=%+v want=%+v", len(rows), outcome, c)
			}
			reopened, err := openLedger(root)
			if err != nil {
				t.Fatal(err)
			}
			defer reopened.close()
			var persisted []reservation
			if err = json.Unmarshal(reopened.fields["reservations"], &persisted); err != nil || len(persisted) != c.Count {
				t.Fatal("admission state not persisted")
			}
			granted := func(row reservation) bool {
				return row.ID == c.ID && row.GrantedAt != nil
			}
			if slices.ContainsFunc(rows, granted) != c.Granted || slices.ContainsFunc(persisted, granted) != c.Granted {
				t.Fatalf("admission %s: want granted=%v in returned and persisted reservations", c.ID, c.Granted)
			}
		})
	}
}

func TestAdmissionDoesNotReturnAuthorityAfterFailedCommit(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "state.json")
	initial := []byte(`{"reservations":[]}`)
	if err := os.WriteFile(path, initial, 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(filepath.Join(root, "state.next"), 0700); err != nil {
		t.Fatal(err)
	}
	ledger, err := openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	outcome := admissionOutcome{}
	_, err = reconcileLedgerOperation(ledger, observation{}, 100, acquireProcesses{}, brokerOperation{
		kind: operationAdmission, task: "20000000-0000-4000-8000-000000000001", id: "10000000-0000-4000-8000-000000000001",
		claim:   admissionOwner{Daemon: "30000000-0000-4000-8000-000000000001", Provider: "codex", Model: "m", LiveLimit: 1, HardCap: 1},
		purpose: "admit", admissionOutcome: &outcome,
	})
	if err == nil || outcome.ID != "" || outcome.Granted {
		t.Fatal("failed commit returned admission authority")
	}
	if err = ledger.close(); err != nil {
		t.Fatal(err)
	}
	after, err := os.ReadFile(path)
	if err != nil || string(after) != string(initial) {
		t.Fatal("failed admission changed the ledger")
	}
}
