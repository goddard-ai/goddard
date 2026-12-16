//go:build darwin || linux

package resourcebroker

import (
	"os"
	"path/filepath"
	"testing"
)

func TestPreparedAcquisitionRecoveryDoesNotCancelBorrowedOrForeignReservations(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	const other = "20000000-0000-4000-8000-000000000002"
	b, err := New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	parent, err := b.Operate(task, "", Operation{Action: "acquire", Resources: ResourceSet{NativeBuilds: 1}, Purpose: "parent", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || parent.RequestID == nil {
		t.Fatalf("parent: %+v %v", parent, err)
	}
	candidate, err := NewReservationID()
	if err != nil {
		t.Fatal(err)
	}
	borrowed, err := b.Operate(task, "", Operation{Action: "acquire", ID: candidate, Parent: *parent.RequestID, Resources: ResourceSet{NativeBuilds: 1}, Purpose: "child", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || !borrowed.Borrowed || borrowed.RequestID == nil || *borrowed.RequestID != *parent.RequestID {
		t.Fatalf("borrow: %+v %v", borrowed, err)
	}
	if err = b.CancelPrepared(task, candidate); err != nil {
		t.Fatal(err)
	}
	status, err := b.Operate(task, "", Operation{Action: "lease_status", ID: *parent.RequestID})
	if err != nil || !goGranted(status.Reservations, *parent.RequestID) {
		t.Fatalf("borrowed parent cancelled: %+v %v", status, err)
	}
	if err = b.CancelPrepared(other, *parent.RequestID); err == nil {
		t.Fatal("foreign cleanup accepted")
	}
	if _, err = b.Operate(other, "", Operation{Action: "acquire", ID: *parent.RequestID, Resources: ResourceSet{NativeBuilds: 1}, Purpose: "collision", HolderPID: uint32(os.Getpid()), WaitSeconds: 60}); err == nil {
		t.Fatal("duplicate prepared identity accepted")
	}
	if err = b.CancelPrepared(task, *parent.RequestID); err != nil {
		t.Fatal(err)
	}
	if err = b.CancelPrepared(task, *parent.RequestID); err != nil {
		t.Fatalf("cleanup retry: %v", err)
	}

	prepared, err := NewReservationID()
	if err != nil {
		t.Fatal(err)
	}
	created, err := b.Operate(other, "", Operation{Action: "acquire", ID: prepared, Resources: ResourceSet{NativeBuilds: 1}, Purpose: "recovery", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || created.RequestID == nil || *created.RequestID != prepared {
		t.Fatalf("prepared acquisition: %+v %v", created, err)
	}
	if err = b.CancelPrepared(other, prepared); err != nil {
		t.Fatal(err)
	}
	if err = b.CancelPrepared(other, prepared); err != nil {
		t.Fatalf("recovered cleanup retry: %v", err)
	}
}
