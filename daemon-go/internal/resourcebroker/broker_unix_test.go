//go:build darwin || linux

package resourcebroker

import (
	"os"
	"path/filepath"
	"testing"
)

func TestBrokerOperatesWithFreshInventoryAndRetainsClaims(t *testing.T) {
	root := filepath.Join(t.TempDir(), "broker")
	b, err := New(root)
	if err != nil {
		t.Fatal(err)
	}
	calls := 0
	b.observe = func() observation { calls++; return observation{} }
	const task = "20000000-0000-4000-8000-000000000001"
	status, err := b.Operate(task, "", Operation{Action: "acquire", Resources: ResourceSet{Exclusive: []string{"ios:aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"}, ResidentDevices: 1}, HolderPID: uint32(os.Getpid()), WaitSeconds: 60, Purpose: "test"})
	if err != nil {
		t.Fatal(err)
	}
	if calls != 1 || status.RequestID == nil || len(status.Reservations) != 1 || status.Reservations[0].GrantedAt == nil {
		t.Fatalf("acquire: %+v, probes=%d", status, calls)
	}
	id := *status.RequestID
	status, err = b.Operate(task, "", Operation{Action: "release", ID: id})
	if err != nil {
		t.Fatal(err)
	}
	if len(status.Reservations) != 1 || !status.Reservations[0].Released || calls != 1 {
		t.Fatalf("release must retain unprobed device: %+v", status)
	}
	// A later successful observation can prove that the device is gone.
	sharedObservationCache.mu.Lock()
	sharedObservationCache.at = sharedObservationCache.at.Add(-2 * observationTTL)
	sharedObservationCache.mu.Unlock()
	status, err = b.Operate(task, "", Operation{Action: "status"})
	if err != nil {
		t.Fatal(err)
	}
	if len(status.Reservations) != 0 || calls != 2 {
		t.Fatalf("stopped device not retired: %+v, probes=%d", status, calls)
	}
}

func TestBrokerRejectsUnscopedOrMalformedOperations(t *testing.T) {
	if _, err := New(""); err == nil {
		t.Fatal("empty authority root accepted")
	}
	b, err := New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	for _, input := range []struct {
		task string
		op   Operation
	}{
		{"invalid", Operation{Action: "status"}},
		{"20000000-0000-4000-8000-000000000001", Operation{Action: "lease_status"}},
		{"20000000-0000-4000-8000-000000000001", Operation{Action: "unknown"}},
	} {
		if _, err := b.Operate(input.task, "", input.op); err == nil {
			t.Fatalf("accepted %+v", input)
		}
	}
	if _, err = os.Stat(b.root); !os.IsNotExist(err) {
		t.Fatal("invalid operation touched the ledger")
	}
}
