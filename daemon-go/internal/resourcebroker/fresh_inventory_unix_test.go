//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"fmt"
	"reflect"
	"testing"
	"time"
)

func setFixtureOwner(root string, cancelled bool, diagnostics uint64) error {
	ledger, err := openLedger(root)
	if err != nil {
		return err
	}
	defer ledger.close()
	row := fmt.Sprintf(`{"id":"10000000-0000-4000-8000-000000000001","task":"20000000-0000-4000-8000-000000000001","purpose":"fixture","resources":{"exclusive":["ios:device"],"resident_devices":1},"holder_pid":1,"daemon_pid":1,"requested_at":1,"deadline":100,"granted_at":1,"cancelled":%t,"released":false,"duration_seconds":%d,"future":%d}`, cancelled, diagnostics, diagnostics)
	ledger.fields["reservations"] = json.RawMessage("[" + row + "]")
	return ledger.commit()
}

func TestFreshInventoryRetriesAfterOwnershipChanges(t *testing.T) {
	root := t.TempDir()
	if err := setFixtureOwner(root, false, 0); err != nil {
		t.Fatal(err)
	}
	entered, resume := make(chan struct{}), make(chan struct{})
	done := make(chan error, 1)
	calls := 0
	var used observation
	go func() {
		done <- withFreshInventory(root, func() observation {
			calls++
			if calls == 1 {
				close(entered)
				<-resume
				return observation{}
			}
			return observation{Devices: []string{"ios:device"}}
		}, func(_ *lockedLedger, obs observation) error { used = obs; return nil })
	}()
	<-entered
	// This transaction must complete while the probe is suspended.
	if err := setFixtureOwner(root, true, 1); err != nil {
		close(resume)
		t.Fatal(err)
	}
	close(resume)
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("fresh inventory did not finish")
	}
	if calls != 2 || !reflect.DeepEqual(used.Devices, []string{"ios:device"}) {
		t.Fatalf("calls=%d used=%+v", calls, used)
	}
}

func TestFreshInventoryFallsBackWhenOwnersKeepChanging(t *testing.T) {
	root := t.TempDir()
	if err := setFixtureOwner(root, false, 0); err != nil {
		t.Fatal(err)
	}
	calls := 0
	var used observation
	var writeErr error
	err := withFreshInventory(root, func() observation {
		calls++
		writeErr = setFixtureOwner(root, calls%2 == 1, uint64(calls))
		return observation{Devices: []string{"ios:stale"}}
	}, func(_ *lockedLedger, obs observation) error { used = obs; return nil })
	if err != nil || writeErr != nil {
		t.Fatalf("fresh inventory: %v, write: %v", err, writeErr)
	}
	if calls != 2 || !reflect.DeepEqual(used, unprobedObservation()) {
		t.Fatalf("calls=%d used=%+v", calls, used)
	}
}

func TestFreshInventoryIgnoresDiagnosticsAndUnknownFields(t *testing.T) {
	root := t.TempDir()
	if err := setFixtureOwner(root, false, 0); err != nil {
		t.Fatal(err)
	}
	calls := 0
	var writeErr error
	err := withFreshInventory(root, func() observation {
		calls++
		writeErr = setFixtureOwner(root, false, 2)
		return observation{Devices: []string{"ios:device"}}
	}, func(_ *lockedLedger, obs observation) error {
		if !reflect.DeepEqual(obs.Devices, []string{"ios:device"}) {
			return fmt.Errorf("valid observation discarded")
		}
		return nil
	})
	if err != nil || writeErr != nil || calls != 1 {
		t.Fatalf("calls=%d err=%v write=%v", calls, err, writeErr)
	}
}
