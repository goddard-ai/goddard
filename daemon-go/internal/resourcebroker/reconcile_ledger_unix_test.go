//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestLedgerReconciliationPreservesReservationEvidence(t *testing.T) {
	root := t.TempDir()
	initial := `{"future_top":{"version":2},"reservations":[
	 {"id":"10000000-0000-4000-8000-000000000001","task":"20000000-0000-4000-8000-000000000001","purpose":"device","resources":{"exclusive":["ios:device"],"resident_devices":1,"native_builds":1,"desktop_input":1},"holder_pid":11,"daemon_pid":11,"requested_at":1,"deadline":999,"granted_at":10,"cancelled":false,"released":true,"future_row":{"keep":true}},
	 {"id":"10000000-0000-4000-8000-000000000002","task":"20000000-0000-4000-8000-000000000002","purpose":"expired","resources":{"native_builds":1},"holder_pid":11,"daemon_pid":11,"requested_at":1,"deadline":20,"granted_at":null,"cancelled":false,"released":false},
	 {"id":"10000000-0000-4000-8000-000000000003","task":"20000000-0000-4000-8000-000000000003","purpose":"waiting","resources":{"native_builds":1},"holder_pid":11,"daemon_pid":11,"requested_at":1,"deadline":999,"granted_at":null,"cancelled":false,"released":false,"waiting_on":"old","future_row":{"keep":3}}
	]}`
	path := filepath.Join(root, "state.json")
	if err := os.WriteFile(path, []byte(initial), 0600); err != nil {
		t.Fatal(err)
	}
	ledger, err := openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = reconcileLedger(ledger, observation{Devices: []string{"ios:device"}}, 100, fixtureProcesses{}); err != nil {
		t.Fatal(err)
	}
	if err = ledger.close(); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var got struct {
		FutureTop    map[string]int `json:"future_top"`
		Reservations []struct {
			ID        string         `json:"id"`
			Resources resourceSet    `json:"resources"`
			GrantedAt *uint64        `json:"granted_at"`
			WaitingOn *string        `json:"waiting_on"`
			Future    map[string]any `json:"future_row"`
		} `json:"reservations"`
	}
	if err = json.Unmarshal(data, &got); err != nil {
		t.Fatal(err)
	}
	if got.FutureTop["version"] != 2 || len(got.Reservations) != 2 {
		t.Fatalf("unexpected ledger: %s", data)
	}
	device, waiter := got.Reservations[0], got.Reservations[1]
	if device.Resources.ResidentDevices != 1 || device.Resources.NativeBuilds != 0 || device.Resources.DesktopInput != 0 || device.Future["keep"] != true {
		t.Fatalf("device evidence changed: %+v", device)
	}
	if waiter.ID != "10000000-0000-4000-8000-000000000003" || waiter.GrantedAt == nil || *waiter.GrantedAt != 100 || waiter.WaitingOn != nil || waiter.Future["keep"] != float64(3) {
		t.Fatalf("waiter not granted with evidence intact: %+v", waiter)
	}
	// The resulting ledger must also pass the Go reader on the next turn.
	ledger, err = openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	if err = ledger.close(); err != nil {
		t.Fatal(err)
	}
}

func TestUnchangedReconciliationDoesNotRewriteLedger(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "state.json")
	initial := []byte("{\n  \"reservations\": [], \"future\": 7\n}")
	if err := os.WriteFile(path, initial, 0600); err != nil {
		t.Fatal(err)
	}
	ledger, err := openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = reconcileLedger(ledger, observation{}, 100, fixtureProcesses{}); err != nil {
		t.Fatal(err)
	}
	if err = ledger.close(); err != nil {
		t.Fatal(err)
	}
	after, err := os.ReadFile(path)
	if err != nil || string(after) != string(initial) {
		t.Fatal("unchanged ledger was rewritten")
	}
}

func TestUnchangedLedgerReturnsFreshWaitReason(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "state.json")
	initial := []byte(`{"reservations":[
	 {"id":"10000000-0000-4000-8000-000000000001","task":"20000000-0000-4000-8000-000000000001","purpose":"held","resources":{"native_builds":1},"holder_pid":11,"daemon_pid":11,"requested_at":1,"deadline":999,"granted_at":10,"cancelled":false,"released":false},
	 {"id":"10000000-0000-4000-8000-000000000002","task":"20000000-0000-4000-8000-000000000002","purpose":"wait","resources":{"native_builds":1},"holder_pid":11,"daemon_pid":11,"requested_at":1,"deadline":999,"granted_at":null,"cancelled":false,"released":false,"waiting_on":"old"}
	]}`)
	if err := os.WriteFile(path, initial, 0600); err != nil {
		t.Fatal(err)
	}
	ledger, err := openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	rows, err := reconcileLedger(ledger, observation{}, 100, fixtureProcesses{})
	if err != nil {
		t.Fatal(err)
	}
	if err = ledger.close(); err != nil {
		t.Fatal(err)
	}
	want := "native builds 1/1 held by task 20000000-0000-4000-8000-000000000001"
	if len(rows) != 2 || rows[1].WaitingOn == nil || *rows[1].WaitingOn != want || rows[1].DurationSeconds != 99 {
		t.Fatalf("stale diagnostic: %+v", rows)
	}
	after, err := os.ReadFile(path)
	if err != nil || string(after) != string(initial) {
		t.Fatal("diagnostic-only update rewrote the ledger")
	}
}
