//go:build darwin || linux

package resourcebroker

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestReconcilePolicyIsDurableAndLeavesDamagedFilesIntact(t *testing.T) {
	root := t.TempDir()
	broker, err := New(root)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := broker.Policy(); err != nil || got != (ResourcePolicy{ResidentDevices: 1, NativeBuilds: 1, DesktopInput: 1}) {
		t.Fatalf("default policy: %+v %v", got, err)
	}
	desired := ResourcePolicy{ResidentDevices: 2, NativeBuilds: 3, DesktopInput: 1}
	changed, err := broker.ReconcilePolicy(desired)
	if err != nil || !changed {
		t.Fatalf("reconcile: %v %v", changed, err)
	}
	if got, err := broker.Policy(); err != nil || got != desired {
		t.Fatalf("written policy: %+v %v", got, err)
	}
	path := filepath.Join(root, "policy.json")
	formatted := []byte(`{"resident_devices": 2, "native_builds": 3, "desktop_input": 1}`)
	if err = os.WriteFile(path, formatted, 0600); err != nil {
		t.Fatal(err)
	}
	changed, err = broker.ReconcilePolicy(desired)
	if err != nil || changed {
		t.Fatalf("unchanged policy: %v %v", changed, err)
	}
	if data, err := os.ReadFile(path); err != nil || string(data) != string(formatted) {
		t.Fatalf("unchanged policy rewritten: %s %v", data, err)
	}
	// A failed temporary-file write leaves the committed policy untouched.
	if err = os.Mkdir(filepath.Join(root, "policy.next"), 0700); err != nil {
		t.Fatal(err)
	}
	if changed, err = broker.ReconcilePolicy(ResourcePolicy{NativeBuilds: 9}); err == nil || changed {
		t.Fatalf("failed write accepted: %v %v", changed, err)
	}
	if data, err := os.ReadFile(path); err != nil || string(data) != string(formatted) {
		t.Fatalf("failed write changed policy: %s %v", data, err)
	}
	if err = os.Remove(filepath.Join(root, "policy.next")); err != nil {
		t.Fatal(err)
	}
	damaged := []byte(`{"native_builds": 4}`)
	if err = os.WriteFile(path, damaged, 0600); err != nil {
		t.Fatal(err)
	}
	if changed, err = broker.ReconcilePolicy(desired); err == nil || changed {
		t.Fatalf("damaged policy accepted: %v %v", changed, err)
	}
	if data, err := os.ReadFile(path); err != nil || string(data) != string(damaged) {
		t.Fatalf("damaged policy changed: %s %v", data, err)
	}
	if err = os.WriteFile(filepath.Join(root, "state.json"), []byte(`broken`), 0600); err != nil {
		t.Fatal(err)
	}
	if err = broker.SetPolicy(desired); err != nil {
		t.Fatal(err)
	}
	if got, err := broker.Policy(); err != nil || got != desired {
		t.Fatalf("policy depends on ledger: %+v %v", got, err)
	}
	if data, err := os.ReadFile(filepath.Join(root, "state.json")); err != nil || string(data) != "broken" {
		t.Fatalf("policy modified ledger: %s %v", data, err)
	}
}

func TestPolicyReconciliationSharesAuthorityLock(t *testing.T) {
	root := t.TempDir()
	broker, err := New(root)
	if err != nil {
		t.Fatal(err)
	}
	lock, err := lockFile(root, "authority.lock")
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { _, err := broker.ReconcilePolicy(ResourcePolicy{NativeBuilds: 2}); done <- err }()
	select {
	case err := <-done:
		lock.Close()
		t.Fatalf("passed locked authority: %v", err)
	case <-time.After(50 * time.Millisecond):
	}
	if err = lock.Close(); err != nil {
		t.Fatal(err)
	}
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("policy reconciliation did not resume")
	}
}

func TestRustBrokerReadsGoReconciledPolicy(t *testing.T) {
	root := filepath.Join(t.TempDir(), "broker")
	broker, err := New(root)
	if err != nil {
		t.Fatal(err)
	}
	want := ResourcePolicy{ResidentDevices: 2, NativeBuilds: 3, DesktopInput: 4}
	if changed, err := broker.ReconcilePolicy(want); err != nil || !changed {
		t.Fatalf("reconcile: %v %v", changed, err)
	}
	oracle := startRustBroker(t, root)
	status := oracle.call(t, "20000000-0000-4000-8000-000000000001", map[string]any{"action": "status"})
	var observed struct {
		Policy ResourcePolicy `json:"policy"`
	}
	if err = json.Unmarshal(status.raw, &observed); err != nil || observed.Policy != want {
		t.Fatalf("Rust policy: %+v %v", observed.Policy, err)
	}
}
