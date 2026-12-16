//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

type acquireProcesses struct{ fixtureProcesses }

func (acquireProcesses) alive(pid uint32) bool {
	return pid == 11 || pid == 22 || pid == uint32(os.Getpid())
}

func TestAcquireCompatibility(t *testing.T) {
	var cases []struct {
		Name      string            `json:"name"`
		Rows      []json.RawMessage `json:"rows"`
		Task      string            `json:"task"`
		Resources resourceSet       `json:"resources"`
		Parent    *string           `json:"parent"`
		TurnID    *string           `json:"turn_id"`
		Holder    uint32            `json:"holder_pid"`
		Wait      uint32            `json:"wait_seconds"`
		Purpose   string            `json:"purpose"`
		OK        bool              `json:"ok"`
		Count     int               `json:"expect_count"`
		Borrowed  bool              `json:"expect_borrowed"`
		Reused    bool              `json:"expect_reused"`
	}
	data, err := os.ReadFile("testdata/acquire.json")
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
			raw, err := json.Marshal(map[string]any{"reservations": c.Rows})
			if err != nil {
				t.Fatal(err)
			}
			if err = os.WriteFile(path, raw, 0600); err != nil {
				t.Fatal(err)
			}
			ledger, err := openLedger(root)
			if err != nil {
				t.Fatal(err)
			}
			parent, turn := "", ""
			if c.Parent != nil {
				parent = *c.Parent
			}
			if c.TurnID != nil {
				turn = *c.TurnID
			}
			outcome := acquireOutcome{}
			rows, opErr := reconcileLedgerOperation(ledger, observation{}, 100, acquireProcesses{}, brokerOperation{kind: operationAcquire, task: c.Task, resources: c.Resources, parent: parent, turnID: turn, holderPID: c.Holder, waitSeconds: c.Wait, purpose: c.Purpose, outcome: &outcome})
			if err = ledger.close(); err != nil {
				t.Fatal(err)
			}
			if (opErr == nil) != c.OK {
				t.Fatalf("operation error: %v", opErr)
			}
			if !c.OK {
				after, err := os.ReadFile(path)
				if err != nil || string(after) != string(raw) || outcome.ID != "" {
					t.Fatal("failed acquisition changed state or returned an ID")
				}
				return
			}
			if len(rows) != c.Count || outcome.Borrowed != c.Borrowed || outcome.ID == "" || (outcome.ID == "10000000-0000-4000-8000-000000000001") != c.Reused {
				t.Fatalf("rows=%+v outcome=%+v", rows, outcome)
			}
			reopened, err := openLedger(root)
			if err != nil {
				t.Fatal(err)
			}
			defer reopened.close()
			var persisted []json.RawMessage
			if err = json.Unmarshal(reopened.fields["reservations"], &persisted); err != nil || len(persisted) != c.Count {
				t.Fatal("acquisition was not persisted")
			}
		})
	}
}

func TestAcquireDoesNotReturnAuthorityAfterFailedCommit(t *testing.T) {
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
	outcome := acquireOutcome{}
	_, err = reconcileLedgerOperation(ledger, observation{}, 100, acquireProcesses{}, brokerOperation{
		kind: operationAcquire, task: "20000000-0000-4000-8000-000000000001",
		resources: resourceSet{NativeBuilds: 1}, holderPID: 11, waitSeconds: 60,
		purpose: "build", outcome: &outcome,
	})
	if err == nil || outcome.ID != "" {
		t.Fatal("failed commit returned reservation authority")
	}
	if err = ledger.close(); err != nil {
		t.Fatal(err)
	}
	after, err := os.ReadFile(path)
	if err != nil || string(after) != string(initial) {
		t.Fatal("failed acquisition changed the ledger")
	}
}
