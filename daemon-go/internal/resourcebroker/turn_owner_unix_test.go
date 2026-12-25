//go:build darwin || linux

package resourcebroker

import (
	"os"
	"path/filepath"
	"testing"
	"time"
)

func waitCleanup(t *testing.T, done <-chan error) {
	t.Helper()
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("resource cleanup timed out")
	}
}

func TestTurnOwnerReusesAndReleasesResources(t *testing.T) {
	b, err := New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	owner, err := NewTurnOwner("20000000-0000-4000-8000-000000000001", b)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Start(); err != nil {
		t.Fatal(err)
	}
	acquire := Operation{Action: "acquire", Resources: ResourceSet{NativeBuilds: 1}, Purpose: "build", HolderPID: uint32(os.Getpid()), WaitSeconds: 60}
	first, err := owner.Operate(acquire)
	if err != nil {
		t.Fatal(err)
	}
	if first.RequestID == nil || len(first.Reservations) != 1 || first.Reservations[0].TurnID == nil || first.Reservations[0].GrantedAt == nil {
		t.Fatalf("invalid acquired turn: %+v", first)
	}
	id := *first.RequestID
	if _, err = owner.Operate(Operation{Action: "finish", ID: id, HolderPID: uint32(os.Getpid())}); err != nil {
		t.Fatal(err)
	}
	owner.Park()
	second, err := owner.Operate(acquire)
	if err != nil {
		t.Fatal(err)
	}
	if second.RequestID == nil || *second.RequestID != id || second.Borrowed {
		t.Fatal("parked turn did not reuse its reservation")
	}
	rival := "20000000-0000-4000-8000-000000000002"
	waiting, err := b.Operate(rival, "", acquire)
	if err != nil {
		t.Fatal(err)
	}
	if waiting.RequestID == nil || goGranted(waiting.Reservations, *waiting.RequestID) {
		t.Fatal("rival overcommitted held capacity")
	}
	waitCleanup(t, owner.Settle(true))
	status, err := b.Operate(rival, "", Operation{Action: "lease_status", ID: *waiting.RequestID})
	if err != nil {
		t.Fatal(err)
	}
	if !goGranted(status.Reservations, *waiting.RequestID) {
		t.Fatal("settlement did not release capacity")
	}
	waitCleanup(t, owner.Revoke())
	if _, err = owner.Operate(acquire); err == nil {
		t.Fatal("revoked owner accepted acquisition")
	}
}

func TestTurnOwnerRestoresCommittedScope(t *testing.T) {
	b, err := New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	owner, err := NewTurnOwner("20000000-0000-4000-8000-000000000001", b)
	if err != nil {
		t.Fatal(err)
	}
	const turn = "30000000-0000-4000-8000-000000000001"
	if err = owner.StartScope(turn); err != nil {
		t.Fatal(err)
	}
	if err = owner.StartScope(turn); err != nil {
		t.Fatal(err)
	}
	if err = owner.StartScope("30000000-0000-4000-8000-000000000002"); err == nil {
		t.Fatal("overlapping turn was accepted")
	}
	status, err := owner.Operate(Operation{Action: "acquire", Resources: ResourceSet{NativeBuilds: 1}, Purpose: "test", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || len(status.Reservations) != 1 || status.Reservations[0].TurnID == nil || *status.Reservations[0].TurnID != turn {
		t.Fatalf("wrong durable scope: %+v %v", status, err)
	}
	waitCleanup(t, owner.Settle(false))
	if err = owner.StartScope(turn); err != nil {
		t.Fatal(err)
	}
	if _, err = owner.Operate(Operation{Action: "acquire"}); err == nil {
		t.Fatal("cancelled turn reopened")
	}
	waitCleanup(t, owner.Settle(true))
	waitCleanup(t, owner.Revoke())
}

func TestTurnOwnerCancelsAcquisitionThatFinishesAfterSettlement(t *testing.T) {
	b, err := New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	entered, resume := make(chan struct{}), make(chan struct{})
	b.observe = func() observation { close(entered); <-resume; return observation{} }
	owner, err := NewTurnOwner("20000000-0000-4000-8000-000000000001", b)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Start(); err != nil {
		t.Fatal(err)
	}
	out := make(chan error, 1)
	go func() {
		_, err := owner.Operate(Operation{Action: "acquire", Resources: ResourceSet{Exclusive: []string{"device:test"}}, Purpose: "test", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
		out <- err
	}()
	<-entered
	waitCleanup(t, owner.Settle(false))
	close(resume)
	select {
	case err := <-out:
		if err == nil {
			t.Fatal("settled turn returned late authority")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("acquisition did not finish")
	}
	if _, err = owner.Operate(Operation{Action: "acquire"}); err == nil {
		t.Fatal("cancelled open turn accepted another acquisition")
	}
	waitCleanup(t, owner.Settle(true))
	if err = owner.Start(); err != nil {
		t.Fatal(err)
	}
	// The late reservation was cancelled, so a new turn can claim the same lock.
	b.observe = func() observation { return observation{} }
	status, err := owner.Operate(Operation{Action: "acquire", Resources: ResourceSet{Exclusive: []string{"device:test"}}, Purpose: "new", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil {
		t.Fatal(err)
	}
	if status.RequestID == nil || !goGranted(status.Reservations, *status.RequestID) {
		t.Fatal("late reservation retained capacity")
	}
	waitCleanup(t, owner.Revoke())
}

func TestTurnOwnerRevocationFencesInFlightAcquisition(t *testing.T) {
	b, err := New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	entered, resume := make(chan struct{}), make(chan struct{})
	b.observe = func() observation { close(entered); <-resume; return observation{} }
	owner, err := NewTurnOwner("20000000-0000-4000-8000-000000000001", b)
	if err != nil {
		t.Fatal(err)
	}
	result := make(chan error, 1)
	go func() {
		_, err := owner.Operate(Operation{Action: "acquire", Resources: ResourceSet{Exclusive: []string{"device:test"}}, Purpose: "test", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
		result <- err
	}()
	<-entered
	waitCleanup(t, owner.Revoke())
	close(resume)
	select {
	case err := <-result:
		if err == nil {
			t.Fatal("revoked credential received late authority")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("acquisition did not finish")
	}
	b.observe = func() observation { return observation{} }
	rival, err := b.Operate("20000000-0000-4000-8000-000000000002", "", Operation{Action: "acquire", Resources: ResourceSet{Exclusive: []string{"device:test"}}, Purpose: "rival", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil {
		t.Fatal(err)
	}
	if rival.RequestID == nil || !goGranted(rival.Reservations, *rival.RequestID) {
		t.Fatal("revoked acquisition retained capacity")
	}
}

func TestAnchorGrantedRequiresBoundLiveProcessIdentity(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	broker, err := New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	owner, err := NewTurnOwner(task, broker)
	if err != nil {
		t.Fatal(err)
	}
	pid := uint32(os.Getpid())
	status, err := broker.Operate(task, "", Operation{Action: "acquire", Resources: ResourceSet{NativeBuilds: 1}, Purpose: "identity fence", HolderPID: pid, WaitSeconds: 60})
	if err != nil || status.RequestID == nil {
		t.Fatalf("acquire: %+v %v", status, err)
	}
	owner.AnchorGranted(status, pid)
	check := func(anchored bool) {
		t.Helper()
		current, err := broker.Operate(task, "", Operation{Action: "lease_status", ID: *status.RequestID})
		if err != nil || len(current.Reservations) != 1 {
			t.Fatalf("status: %+v %v", current, err)
		}
		got := current.Reservations[0].OwnerPID
		if anchored && (got == nil || *got != pid) || !anchored && got != nil {
			t.Fatalf("owner: %v", got)
		}
	}
	check(false)
	if err = owner.BindAnchor(pid); err != nil {
		t.Fatal(err)
	}
	owner.mu.Lock()
	owner.anchor.Started++
	owner.mu.Unlock()
	owner.AnchorGranted(status, pid)
	check(false)
	owner.mu.Lock()
	owner.anchor.Started--
	owner.mu.Unlock()
	owner.AnchorGranted(status, pid)
	check(true)
	if err = broker.CancelPrepared(task, *status.RequestID); err != nil {
		t.Fatal(err)
	}
}
