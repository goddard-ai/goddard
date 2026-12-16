//go:build darwin || linux

package resourcebroker

import (
	"os"
	"path/filepath"
	"testing"
)

func TestCancelScopeIsRetryableAndDoesNotCancelAnotherTurn(t *testing.T) {
	b, err := New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	const task = "20000000-0000-4000-8000-000000000001"
	const first = "30000000-0000-4000-8000-000000000001"
	const second = "30000000-0000-4000-8000-000000000002"
	op := Operation{Action: "acquire", Resources: ResourceSet{NativeBuilds: 1}, Purpose: "test", HolderPID: uint32(os.Getpid()), WaitSeconds: 60}
	a, err := b.Operate(task, first, op)
	if err != nil {
		t.Fatal(err)
	}
	if a.RequestID == nil || !goGranted(a.Reservations, *a.RequestID) {
		t.Fatal("first turn did not acquire")
	}
	z, err := b.Operate(task, second, op)
	if err != nil {
		t.Fatal(err)
	}
	if z.RequestID == nil || goGranted(z.Reservations, *z.RequestID) {
		t.Fatal("second turn did not wait")
	}
	if err = b.CancelScope(task, first); err != nil {
		t.Fatal(err)
	}
	if err = b.CancelScope(task, first); err != nil {
		t.Fatal(err)
	}
	status, err := b.Operate(task, "", Operation{Action: "lease_status", ID: *z.RequestID})
	if err != nil {
		t.Fatal(err)
	}
	if !goGranted(status.Reservations, *z.RequestID) {
		t.Fatal("cancelling the old turn cancelled or blocked the new turn")
	}
	if err = b.CancelScope(task, second); err != nil {
		t.Fatal(err)
	}
}
