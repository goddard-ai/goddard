//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

type handoffProcesses map[uint32]bool

func (p handoffProcesses) alive(pid uint32) bool           { return p[pid] }
func (handoffProcesses) groupAlive(uint32) bool            { return false }
func (handoffProcesses) startTime(uint32) (uint64, bool)   { return 0, false }
func (handoffProcesses) reap(*reservation, uint32, uint64) {}

func TestReanchoredReservationSurvivesDaemonReplacement(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "state.json")
	const task = "20000000-0000-4000-8000-000000000001"
	const id = "10000000-0000-4000-8000-000000000001"
	initial := `{"reservations":[{"id":"` + id + `","task":"` + task + `","purpose":"handoff","resources":{"native_builds":1},"holder_pid":11,"daemon_pid":11,"requested_at":1,"deadline":999,"granted_at":1,"cancelled":false,"released":false}]}`
	if err := os.WriteFile(path, []byte(initial), 0600); err != nil {
		t.Fatal(err)
	}
	processes := handoffProcesses{11: true, 22: true}
	run := func(op brokerOperation) []reservation {
		ledger, err := openLedger(root)
		if err != nil {
			t.Fatal(err)
		}
		rows, err := reconcileLedgerOperation(ledger, observation{}, 100, processes, op)
		if err != nil {
			ledger.close()
			t.Fatal(err)
		}
		if err = ledger.close(); err != nil {
			t.Fatal(err)
		}
		return rows
	}
	rows := run(brokerOperation{kind: operationReanchor, task: task, id: id, ownerPID: 22})
	if len(rows) != 1 || rows[0].OwnerPID == nil || *rows[0].OwnerPID != 22 {
		t.Fatal("handoff was not recorded")
	}
	processes[11] = false
	rows = run(brokerOperation{kind: operationStatus, task: task})
	if len(rows) != 1 || rows[0].Cancelled {
		t.Fatal("daemon exit released a surviving owner's reservation")
	}
	processes[22] = false
	rows = run(brokerOperation{kind: operationStatus, task: task})
	if len(rows) != 0 {
		t.Fatal("reservation survived its owner")
	}
}

func TestOperationsCompatibility(t *testing.T) {
	var cases []struct {
		Name           string          `json:"name"`
		Kind           string          `json:"kind"`
		Task           string          `json:"task"`
		ID             string          `json:"id"`
		Owner          uint32          `json:"owner_pid"`
		Row            json.RawMessage `json:"row"`
		OK             bool            `json:"ok"`
		ExpectOwner    *uint32         `json:"expect_owner"`
		Cancelled      bool            `json:"cancelled"`
		Released       bool            `json:"released"`
		TurnID         *string         `json:"turn_id"`
		WorkloadPID    uint32          `json:"workload_pid"`
		HolderPID      uint32          `json:"holder_pid"`
		ExpectWorkload *uint32         `json:"expect_workload"`
		ExpectHolder   uint32          `json:"expect_holder"`
	}
	data, err := os.ReadFile("testdata/operations.json")
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	kinds := map[string]operationKind{"status": operationStatus, "lease_status": operationLeaseStatus, "reanchor": operationReanchor, "release": operationRelease, "cancel": operationCancel, "attach": operationAttach, "finish": operationFinish}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			root := t.TempDir()
			path := filepath.Join(root, "state.json")
			original := append(append([]byte(`{"reservations":[`), c.Row...), []byte(`]}`)...)
			if err := os.WriteFile(path, original, 0600); err != nil {
				t.Fatal(err)
			}
			ledger, err := openLedger(root)
			if err != nil {
				t.Fatal(err)
			}
			turn := ""
			if c.TurnID != nil {
				turn = *c.TurnID
			}
			rows, opErr := reconcileLedgerOperation(ledger, observation{}, 100, fixtureProcesses{}, brokerOperation{kind: kinds[c.Kind], task: c.Task, id: c.ID, ownerPID: c.Owner, turnID: turn, workloadPID: c.WorkloadPID, holderPID: c.HolderPID})
			if err = ledger.close(); err != nil {
				t.Fatal(err)
			}
			if (opErr == nil) != c.OK {
				t.Fatalf("operation error: %v", opErr)
			}
			if !c.OK {
				after, err := os.ReadFile(path)
				if err != nil || string(after) != string(original) {
					t.Fatal("rejected operation changed ledger")
				}
				return
			}
			if len(rows) != 1 || rows[0].Cancelled != c.Cancelled || rows[0].Released != c.Released || (rows[0].OwnerPID == nil) != (c.ExpectOwner == nil) || (c.ExpectOwner != nil && *rows[0].OwnerPID != *c.ExpectOwner) {
				t.Fatalf("wrong result: %+v", rows)
			}
			if rows[0].HolderPID != c.ExpectHolder || (rows[0].WorkloadPID == nil) != (c.ExpectWorkload == nil) || (c.ExpectWorkload != nil && *rows[0].WorkloadPID != *c.ExpectWorkload) {
				t.Fatalf("wrong workload result: %+v", rows[0])
			}
			reopened, err := openLedger(root)
			if err != nil {
				t.Fatal(err)
			}
			defer reopened.close()
			var persisted []struct {
				Owner     *uint32 `json:"owner_pid"`
				Cancelled bool    `json:"cancelled"`
				Released  bool    `json:"released"`
				Holder    uint32  `json:"holder_pid"`
				Workload  *uint32 `json:"workload_pid"`
				Started   *uint64 `json:"workload_started"`
			}
			if err = json.Unmarshal(reopened.fields["reservations"], &persisted); err != nil || len(persisted) != 1 {
				t.Fatal("invalid persisted rows")
			}
			if persisted[0].Cancelled != c.Cancelled || persisted[0].Released != c.Released || (persisted[0].Owner == nil) != (c.ExpectOwner == nil) || (c.ExpectOwner != nil && *persisted[0].Owner != *c.ExpectOwner) {
				t.Fatalf("wrong persisted result: %+v", persisted)
			}
			if persisted[0].Holder != c.ExpectHolder || (persisted[0].Workload == nil) != (c.ExpectWorkload == nil) || (c.ExpectWorkload != nil && (*persisted[0].Workload != *c.ExpectWorkload || persisted[0].Started == nil || *persisted[0].Started != 1234)) {
				t.Fatalf("wrong persisted workload: %+v", persisted[0])
			}
		})
	}
}
