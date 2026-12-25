//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestReanchorTaskClaimsPreservesOtherOwnersAndScopedTurns(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	const other = "20000000-0000-4000-8000-000000000002"
	const scopedTask = "20000000-0000-4000-8000-000000000003"
	const turn = "30000000-0000-4000-8000-000000000001"
	broker, err := New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	acquire := func(owner, scope string, resources ResourceSet) string {
		t.Helper()
		status, err := broker.Operate(owner, scope, Operation{Action: "acquire", Resources: resources, Purpose: "handoff", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
		if err != nil || status.RequestID == nil {
			t.Fatalf("acquire: %+v %v", status, err)
		}
		return *status.RequestID
	}
	want := acquire(task, "", ResourceSet{NativeBuilds: 1})
	foreign := acquire(other, "", ResourceSet{NativeBuilds: 1})
	scoped := acquire(scopedTask, turn, ResourceSet{DesktopInput: 1})
	if _, err = broker.ReanchorTaskClaims(task, 1); err == nil {
		t.Fatal("invalid anchor accepted")
	}
	anchored, err := broker.ReanchorTaskClaims(task, uint32(os.Getpid()))
	if err != nil || len(anchored) != 1 || anchored[0] != want {
		t.Fatalf("anchored=%v err=%v", anchored, err)
	}
	again, err := broker.ReanchorTaskClaims(task, uint32(os.Getpid()))
	if err != nil || len(again) != 1 || again[0] != want {
		t.Fatalf("retry=%v err=%v", again, err)
	}
	status, err := broker.Operate(task, "", Operation{Action: "lease_status", ID: want})
	if err != nil {
		t.Fatal(err)
	}
	for _, row := range status.Reservations {
		switch row.ID {
		case want:
			if row.OwnerPID == nil || *row.OwnerPID != uint32(os.Getpid()) {
				t.Fatal("task lease not reanchored")
			}
		case foreign, scoped:
			if row.OwnerPID != nil {
				t.Fatalf("unrelated lease reanchored: %s", row.ID)
			}
		}
	}
	if err = broker.CancelPrepared(task, want); err != nil {
		t.Fatal(err)
	}
	if err = broker.CancelPrepared(other, foreign); err != nil {
		t.Fatal(err)
	}
	if err = broker.CancelScope(scopedTask, turn); err != nil {
		t.Fatal(err)
	}
}

type changingAnchorProcess struct{ checks, changeAt int }

func (p *changingAnchorProcess) alive(pid uint32) bool             { return pid == 11 || pid == 22 }
func (p *changingAnchorProcess) groupAlive(uint32) bool            { return false }
func (p *changingAnchorProcess) reap(*reservation, uint32, uint64) {}
func (p *changingAnchorProcess) startTime(pid uint32) (uint64, bool) {
	if pid != 22 {
		return 0, false
	}
	p.checks++
	if p.checks >= p.changeAt {
		return 200, true
	}
	return 100, true
}

func TestReanchorTaskClaimsFencesReusedProcessIdentity(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	const first = "10000000-0000-4000-8000-000000000001"
	const second = "10000000-0000-4000-8000-000000000002"
	for _, tc := range []struct {
		name     string
		changeAt int
		changed  bool
	}{{"before write", 1, false}, {"after first write", 5, true}} {
		t.Run(tc.name, func(t *testing.T) {
			root := t.TempDir()
			row := func(id string) string {
				return `{"id":"` + id + `","task":"` + task + `","purpose":"handoff","resources":{"native_builds":1},"holder_pid":11,"daemon_pid":11,"requested_at":1,"deadline":4102444800,"granted_at":1,"cancelled":false,"released":false}`
			}
			path := filepath.Join(root, "state.json")
			if err := os.WriteFile(path, []byte(`{"reservations":[`+row(first)+`,`+row(second)+`]}`), 0600); err != nil {
				t.Fatal(err)
			}
			broker, err := New(root)
			if err != nil {
				t.Fatal(err)
			}
			ids, err := broker.reanchorTaskClaims(task, AnchorIdentity{PID: 22, Started: 100}, &changingAnchorProcess{changeAt: tc.changeAt})
			if err == nil || !strings.Contains(err.Error(), "identity changed") {
				t.Fatalf("expected identity fence: %v", err)
			}
			if tc.changed && (len(ids) != 1 || ids[0] != first) || !tc.changed && len(ids) != 0 {
				t.Fatalf("uncertain ids: %v", ids)
			}
			data, err := os.ReadFile(path)
			if err != nil {
				t.Fatal(err)
			}
			var ledger struct {
				Reservations []struct {
					ID       string  `json:"id"`
					OwnerPID *uint32 `json:"owner_pid"`
				} `json:"reservations"`
			}
			if err = json.Unmarshal(data, &ledger); err != nil {
				t.Fatal(err)
			}
			if len(ledger.Reservations) != 2 {
				t.Fatalf("reservations: %+v", ledger.Reservations)
			}
			if tc.changed && (ledger.Reservations[0].OwnerPID == nil || *ledger.Reservations[0].OwnerPID != 22) || !tc.changed && ledger.Reservations[0].OwnerPID != nil {
				t.Fatal("unexpected first owner")
			}
			if ledger.Reservations[1].OwnerPID != nil {
				t.Fatal("later reservation was changed after identity loss")
			}
		})
	}
}
