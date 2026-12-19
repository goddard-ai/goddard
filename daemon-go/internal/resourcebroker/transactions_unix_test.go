//go:build darwin || linux

package resourcebroker

import (
	"bytes"
	"encoding/json"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
)

// Mirror the isolated transactions in waku-base's resource_broker tests.
// Provide inventory explicitly so host devices and the global probe cache
// cannot affect ownership or grant order.
type transactionFixture struct {
	t    *testing.T
	root string
	obs  observation
}

func newTransactions(t *testing.T) *transactionFixture {
	return &transactionFixture{t: t, root: filepath.Join(t.TempDir(), "broker")}
}

func brokerTestID(n int) string { return fmt.Sprintf("00000000-0000-4000-8000-%012d", n) }

func (f *transactionFixture) policy(builds, devices uint32) {
	f.t.Helper()
	if err := os.MkdirAll(f.root, 0700); err != nil {
		f.t.Fatal(err)
	}
	data, err := json.Marshal(resourcePolicy{NativeBuilds: builds, ResidentDevices: devices, DesktopInput: 1})
	if err != nil {
		f.t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(f.root, "policy.json"), data, 0600); err != nil {
		f.t.Fatal(err)
	}
}

func (f *transactionFixture) apply(op brokerOperation) ([]reservation, error) {
	ledger, err := openLedger(f.root)
	if err != nil {
		return nil, err
	}
	rows, err := reconcileLedgerOperation(ledger, f.obs, uint64(time.Now().Unix()), hostProcesses{}, op)
	if closeErr := ledger.close(); closeErr != nil {
		f.t.Fatal(closeErr)
	}
	return rows, err
}

func (f *transactionFixture) run(op brokerOperation) []reservation {
	f.t.Helper()
	rows, err := f.apply(op)
	if err != nil {
		f.t.Fatal(err)
	}
	return rows
}

func (f *transactionFixture) reject(op brokerOperation) {
	f.t.Helper()
	if _, err := f.apply(op); err == nil {
		f.t.Fatalf("unexpected success: %+v", op)
	}
}

func buildRequest(task int, set resourceSet, parent string) brokerOperation {
	return brokerOperation{kind: operationAcquire, task: brokerTestID(task), resources: set, holderPID: uint32(os.Getpid()), waitSeconds: 60, purpose: "simulated test", parent: parent, outcome: &acquireOutcome{}}
}

func (f *transactionFixture) acquire(task int, set resourceSet, granted bool) string {
	f.t.Helper()
	op := buildRequest(task, set, "")
	rows := f.run(op)
	id := op.outcome.ID
	row := findReservation(f.t, rows, id)
	if (row.GrantedAt != nil) != granted {
		f.t.Fatalf("grant for task %d: %+v", task, row)
	}
	return id
}

func findReservation(t *testing.T, rows []reservation, id string) reservation {
	t.Helper()
	for _, r := range rows {
		if r.ID == id {
			return r
		}
	}
	t.Fatalf("missing reservation %s in %+v", id, rows)
	return reservation{}
}

func (f *transactionFixture) release(task int, id string) []reservation {
	f.t.Helper()
	return f.run(brokerOperation{kind: operationRelease, task: brokerTestID(task), id: id})
}

func (f *transactionFixture) status() []reservation {
	f.t.Helper()
	return f.run(brokerOperation{kind: operationStatus, task: brokerTestID(99)})
}

// Model a later read of a ledger written by another daemon or left
// behind when a holder exited. No transactions are in flight here.
func (f *transactionFixture) edit(id string, change func(map[string]any)) {
	f.t.Helper()
	path := filepath.Join(f.root, "state.json")
	data, err := os.ReadFile(path)
	if err != nil {
		f.t.Fatal(err)
	}
	var state struct{ Reservations []map[string]any }
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.UseNumber()
	if err := decoder.Decode(&state); err != nil {
		f.t.Fatal(err)
	}
	for _, row := range state.Reservations {
		if row["id"] != id {
			continue
		}
		change(row)
		var fields map[string]json.RawMessage
		if err := json.Unmarshal(data, &fields); err != nil {
			f.t.Fatal(err)
		}
		fields["reservations"], err = json.Marshal(state.Reservations)
		if err != nil {
			f.t.Fatal(err)
		}
		data, err = json.Marshal(fields)
		if err != nil {
			f.t.Fatal(err)
		}
		if err := os.WriteFile(path, data, 0600); err != nil {
			f.t.Fatal(err)
		}
		return
	}
	f.t.Fatalf("missing row %s", id)
}

func TestBrokerTransactionQueue(t *testing.T) {
	build := resourceSet{NativeBuilds: 1}
	input := resourceSet{DesktopInput: 1}
	both := resourceSet{NativeBuilds: 1, DesktopInput: 1}

	t.Run("concurrent brokers", func(t *testing.T) {
		f := newTransactions(t)
		var ready sync.WaitGroup
		ready.Add(8)
		start := make(chan struct{})
		results := make(chan error, 8)
		for i := 1; i <= 8; i++ {
			go func() {
				b, err := New(f.root)
				ready.Done()
				<-start
				if err == nil {
					_, err = b.Operate(brokerTestID(i), "", Operation{Action: "acquire", Resources: build, HolderPID: uint32(os.Getpid()), WaitSeconds: 60, Purpose: "simulated test"})
				}
				results <- err
			}()
		}
		ready.Wait()
		close(start)
		for range 8 {
			if err := <-results; err != nil {
				t.Error(err)
			}
		}
		rows := f.status()
		if len(rows) != 8 || rows[0].GrantedAt == nil {
			t.Fatalf("unexpected first grant: %+v", rows)
		}
		for _, row := range rows[1:] {
			if row.GrantedAt != nil {
				t.Fatal("multiple builds granted")
			}
		}
		f.run(brokerOperation{kind: operationRelease, task: rows[0].Task, id: rows[0].ID})
		after := f.status()
		if len(after) != 7 || after[0].ID != rows[1].ID || after[0].GrantedAt == nil {
			t.Fatal("release skipped the first waiter")
		}
	})

	t.Run("atomic sets", func(t *testing.T) {
		f := newTransactions(t)
		first := f.acquire(1, build, true)
		second := f.acquire(2, both, false)
		third := f.acquire(3, input, false)
		f.release(1, first)
		rows := f.status()
		if !goGranted(rows, second) || goGranted(rows, third) {
			t.Fatal("atomic waiter lost priority")
		}
	})

	t.Run("cancellation timeout and dead holder", func(t *testing.T) {
		f := newTransactions(t)
		first := f.acquire(1, build, true)
		second := f.acquire(2, build, false)
		third := f.acquire(3, build, false)
		f.reject(brokerOperation{kind: operationCancel, task: brokerTestID(1), id: second})
		f.run(brokerOperation{kind: operationCancel, task: brokerTestID(2), id: second})
		f.edit(third, func(r map[string]any) { r["deadline"] = 0 })
		if rows := f.status(); len(rows) != 1 || !goGranted(rows, first) {
			t.Fatalf("after timeout: %+v", rows)
		}
		fourth := f.acquire(2, build, false)
		f.edit(fourth, func(r map[string]any) { r["holder_pid"] = math.MaxInt32 })
		if rows := f.status(); len(rows) != 1 || !goGranted(rows, first) {
			t.Fatalf("after holder exit: %+v", rows)
		}
	})

	t.Run("policy limits", func(t *testing.T) {
		f := newTransactions(t)
		f.policy(2, 1)
		f.acquire(1, build, true)
		f.acquire(2, build, true)
		f.reject(buildRequest(3, resourceSet{NativeBuilds: 3}, ""))
		f.reject(buildRequest(4, resourceSet{Exclusive: []string{"ios:bad"}}, ""))
	})

	t.Run("borrow subset", func(t *testing.T) {
		f := newTransactions(t)
		first := f.acquire(1, both, true)
		op := buildRequest(1, build, first)
		if rows := f.run(op); len(rows) != 1 || !op.outcome.Borrowed || op.outcome.ID != first {
			t.Fatal("did not borrow original reservation")
		}
		f.reject(buildRequest(1, resourceSet{ResidentDevices: 1, Exclusive: []string{"ios:00000000-0000-0000-0000-000000000001"}}, first))
		f.reject(buildRequest(2, build, first))
		f.reject(buildRequest(1, build, ""))
	})
}

func TestBrokerTransactionAdmission(t *testing.T) {
	build := resourceSet{NativeBuilds: 1}
	input := resourceSet{DesktopInput: 1}
	claim := func(task, id int, set resourceSet, limit uint32, force bool) brokerOperation {
		return brokerOperation{kind: operationAdmission, task: brokerTestID(task), id: brokerTestID(id), purpose: "ticket", resources: set, claim: admissionOwner{Daemon: brokerTestID(100 + id), Provider: "codex", Model: "gpt-5.5", LiveLimit: limit, HardCap: limit, SkipWaitOrder: force}, admissionOutcome: &admissionOutcome{}}
	}
	t.Run("model only", func(t *testing.T) {
		f := newTransactions(t)
		ticket := claim(1, 10, resourceSet{}, math.MaxUint32, false)
		if !goGranted(f.run(ticket), ticket.id) {
			t.Fatal("missing model ticket")
		}
		first := buildRequest(1, build, ticket.id)
		rows := f.run(first)
		id := first.outcome.ID
		if id == ticket.id || first.outcome.Borrowed || !goGranted(rows, id) {
			t.Fatal("model ticket treated as resource parent")
		}
		nested := buildRequest(1, build, id)
		f.run(nested)
		if !nested.outcome.Borrowed || nested.outcome.ID != id {
			t.Fatal("nested reservation did not borrow")
		}
		f.reject(buildRequest(1, input, ticket.id))
		other := claim(2, 11, resourceSet{}, math.MaxUint32, false)
		if !goGranted(f.run(other), other.id) {
			t.Fatal("missing second model ticket")
		}
		f.acquire(2, input, true)
	})
	t.Run("readmission", func(t *testing.T) {
		f := newTransactions(t)
		for _, op := range []brokerOperation{claim(1, 10, build, 1, false), claim(1, 11, build, 1, false), claim(2, 12, build, 1, false)} {
			f.run(op)
			if op.admissionOutcome.Granted != (op.task == brokerTestID(1)) {
				t.Fatalf("unexpected swap result: %+v", op.admissionOutcome)
			}
		}
		f.release(1, brokerTestID(11))
	})
	t.Run("skip wait order", func(t *testing.T) {
		f := newTransactions(t)
		held := f.acquire(1, input, true)
		waiter := f.acquire(2, resourceSet{NativeBuilds: 1, DesktopInput: 1}, false)
		ordinary := claim(3, 10, build, math.MaxUint32, false)
		f.run(ordinary)
		if ordinary.admissionOutcome.Granted || !slices.ContainsFunc(ordinary.admissionOutcome.Blockers, func(b admissionBlocker) bool {
			return b.Kind == "hostResources" && strings.Contains(b.Detail, "earlier resource request")
		}) {
			t.Fatalf("missing FIFO blocker: %+v", ordinary.admissionOutcome)
		}
		forced := claim(4, 11, build, math.MaxUint32, true)
		rows := f.run(forced)
		parked := findReservation(t, rows, waiter)
		if !forced.admissionOutcome.Granted || !goGranted(rows, held) || parked.GrantedAt != nil || parked.Released {
			t.Fatal("forced admission displaced a claim")
		}
	})
	t.Run("future claim fields", func(t *testing.T) {
		f := newTransactions(t)
		op := claim(1, 10, build, 2, false)
		if !goGranted(f.run(op), op.id) {
			t.Fatal("missing claim")
		}
		f.edit(op.id, func(r map[string]any) {
			r["admission"].(map[string]any)["newer_admission_field"] = "ignored by older daemons"
		})
		if got := findReservation(t, f.status(), op.id).Admission; !reflect.DeepEqual(got, &op.claim) {
			t.Fatalf("claim changed on reload: %+v", got)
		}
	})
}

func TestBrokerTransactionInventory(t *testing.T) {
	build := resourceSet{NativeBuilds: 1}
	ios := resourceSet{Exclusive: []string{"ios:00000000-0000-0000-0000-000000000001"}, ResidentDevices: 1}
	android := resourceSet{Exclusive: []string{"android:Pixel_Test"}, ResidentDevices: 1}
	vm := resourceSet{Exclusive: []string{"linux:gtk-proof-vm"}, ResidentDevices: 1, NativeBuilds: 1}
	failed := observation{Blind: []string{"ios:", "android:"}, Errors: []string{"probe failed"}}
	t.Run("lease without inventory", func(t *testing.T) {
		f := newTransactions(t)
		b, err := New(f.root)
		if err != nil {
			t.Fatal(err)
		}
		probes := 0
		b.observe = func() observation { probes++; return observation{} }
		run := func(op Operation) Status {
			t.Helper()
			status, err := b.Operate(brokerTestID(1), "", op)
			if err != nil {
				t.Fatal(err)
			}
			if probes != 0 || !slices.Equal(status.ObservationErrors, []string{"device inventory not probed"}) {
				t.Fatalf("unexpected inventory for %s: %+v", op.Action, status)
			}
			return status
		}
		first := run(Operation{Action: "acquire", Resources: build, Purpose: "build", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
		lease := Operation{Action: "lease_status", ID: *first.RequestID}
		status := run(lease)
		if !status.LeaseStatusSupported || !goGranted(status.Reservations, lease.ID) {
			t.Fatal("lease missing")
		}
		if _, err := b.Operate(brokerTestID(2), "", lease); err == nil {
			t.Fatal("foreign lease lookup allowed")
		}
		run(Operation{Action: "release", ID: lease.ID})
		status, err = b.Operate(brokerTestID(1), "", Operation{Action: "status"})
		if err != nil || slices.Contains(status.ObservationErrors, "device inventory not probed") {
			t.Fatalf("status skipped inventory: %+v %v", status, err)
		}
	})

	t.Run("unprobed admissions", func(t *testing.T) {
		for _, resources := range []resourceSet{{}, build} {
			f := newTransactions(t)
			f.policy(1, 2)
			retained := f.acquire(1, ios, true)
			f.obs = unprobedObservation()
			f.release(1, retained)
			f.obs = observation{Devices: []string{ios.Exclusive[0], android.Exclusive[0]}}
			waiter := f.acquire(2, android, false)
			b, err := New(f.root)
			if err != nil {
				t.Fatal(err)
			}
			b.observe = func() observation { t.Fatal("unexpected probe"); return observation{} }
			id := brokerTestID(10)
			s, err := b.Operate(brokerTestID(3), "", Operation{Action: "admission", ID: id, Resources: resources, Purpose: "device-free admission", Claim: admissionOwner{Daemon: brokerTestID(11), Provider: "codex", Model: "test", LiveLimit: 1, HardCap: 1}})
			if err != nil {
				t.Fatal(err)
			}
			if !goGranted(s.Reservations, id) || goGranted(s.Reservations, waiter) || !findReservation(t, s.Reservations, retained).Released {
				t.Fatal("unprobed admission changed device ownership")
			}
			f.obs = observation{}
			rows := f.status()
			if !goGranted(rows, waiter) || slices.ContainsFunc(rows, func(row reservation) bool { return row.ID == retained }) {
				t.Fatal("stopped devices were not reconciled")
			}
		}
	})

	t.Run("cancelled device", func(t *testing.T) {
		f := newTransactions(t)
		mixed := ios
		mixed.NativeBuilds = 1
		first := f.acquire(1, mixed, true)
		f.edit(first, func(r map[string]any) { r["holder_pid"] = math.MaxInt32 })
		f.obs = observation{Devices: ios.Exclusive}
		f.acquire(1, build, true)
		r := findReservation(t, f.status(), first)
		if !r.Cancelled || !reflect.DeepEqual(r.Resources, ios) {
			t.Fatalf("incorrect retained resources: %+v", r)
		}
		f.acquire(2, ios, false)
	})

	t.Run("spare capacity", func(t *testing.T) {
		f := newTransactions(t)
		f.policy(3, 1)
		f.obs = observation{Devices: ios.Exclusive}
		mixed := ios
		mixed.NativeBuilds = 1
		device := f.acquire(1, mixed, false)
		native := f.acquire(2, resourceSet{NativeBuilds: 2}, true)
		if goGranted(f.status(), device) {
			t.Fatal("granted an external device")
		}
		later := f.acquire(3, build, false)
		f.obs = observation{}
		rows := f.status()
		if !goGranted(rows, device) || goGranted(rows, later) {
			t.Fatal("lost FIFO priority")
		}
		f.release(2, native)
		if !goGranted(f.status(), later) {
			t.Fatal("later build did not progress")
		}
	})

	t.Run("retained versus external", func(t *testing.T) {
		f := newTransactions(t)
		first := f.acquire(1, ios, true)
		f.obs = observation{Devices: ios.Exclusive}
		f.release(1, first)
		second := f.acquire(2, android, false)
		if len(externalDevices(f.status(), f.obs)) != 0 {
			t.Fatal("retained device was treated as external")
		}
		f.obs = observation{}
		if !goGranted(f.status(), second) {
			t.Fatal("resident slot not released")
		}
		external := newTransactions(t)
		external.obs = observation{Devices: ios.Exclusive}
		external.acquire(1, android, true)
		if !slices.Equal(externalDevices(external.status(), external.obs), ios.Exclusive) {
			t.Fatal("external device missing")
		}
		external.acquire(2, build, true)
		same := newTransactions(t)
		same.obs = external.obs
		same.acquire(1, ios, false)
	})

	t.Run("VM ownership", func(t *testing.T) {
		f := newTransactions(t)
		f.policy(1, 2)
		first := f.acquire(1, vm, true)
		f.acquire(2, resourceSet{Exclusive: []string{"linux:other-vm"}, ResidentDevices: 1}, true)
		same := f.acquire(3, vm, false)
		f.reject(brokerOperation{kind: operationRelease, task: brokerTestID(3), id: first})
		f.release(1, first)
		if !goGranted(f.status(), same) {
			t.Fatal("same VM did not transfer")
		}
	})

	t.Run("VM and mobile share pool", func(t *testing.T) {
		f := newTransactions(t)
		first := f.acquire(1, vm, true)
		mobile := f.acquire(2, ios, false)
		f.release(1, first)
		if !goGranted(f.status(), mobile) {
			t.Fatal("mobile did not inherit resident slot")
		}
	})

	t.Run("VM observations", func(t *testing.T) {
		for _, set := range []resourceSet{ios, vm} {
			f := newTransactions(t)
			first := f.acquire(1, set, true)
			f.obs = failed
			f.release(1, first)
			f.acquire(2, set, set.Exclusive[0] == vm.Exclusive[0])
		}
		f := newTransactions(t)
		first := f.acquire(1, vm, true)
		f.obs = observation{Devices: vm.Exclusive}
		f.release(1, first)
		next := f.acquire(2, vm, false)
		f.obs = observation{}
		if !goGranted(f.status(), next) {
			t.Fatal("VM remained held after disappearing")
		}
		external := newTransactions(t)
		external.obs = observation{Devices: vm.Exclusive}
		external.acquire(1, vm, false)
		if !slices.Equal(externalDevices(external.status(), external.obs), vm.Exclusive) {
			t.Fatal("external VM missing")
		}
	})

	t.Run("VM validation", func(t *testing.T) {
		f := newTransactions(t)
		for i, set := range []resourceSet{
			{Exclusive: []string{"linux:"}, ResidentDevices: 1},
			{Exclusive: vm.Exclusive},
			{ResidentDevices: 1},
			{Exclusive: []string{"linux:gtk-proof-vm", "linux:other-vm"}, ResidentDevices: 2},
		} {
			f.reject(buildRequest(i+1, set, ""))
		}
		f.acquire(5, vm, true)
	})

	t.Run("invalid policy and ledger", func(t *testing.T) {
		f := newTransactions(t)
		f.obs = failed
		f.acquire(1, build, true)
		f.acquire(2, ios, false)
		f.obs = observation{}
		for _, name := range []string{"policy.json", "state.json"} {
			path := filepath.Join(f.root, name)
			if err := os.WriteFile(path, []byte("broken"), 0600); err != nil {
				t.Fatal(err)
			}
			f.reject(brokerOperation{kind: operationStatus, task: brokerTestID(1)})
			if data, err := os.ReadFile(path); err != nil || string(data) != "broken" {
				t.Fatalf("%s overwritten: %v", name, err)
			}
			if name == "policy.json" {
				if err := os.Remove(path); err != nil {
					t.Fatal(err)
				}
			}
		}
	})

	t.Run("idle device retains only residency", func(t *testing.T) {
		f := newTransactions(t)
		mixed := ios
		mixed.NativeBuilds, mixed.DesktopInput = 1, 1
		first := f.acquire(1, mixed, true)
		f.obs = observation{Devices: ios.Exclusive}
		f.release(1, first)
		f.acquire(2, resourceSet{NativeBuilds: 1, DesktopInput: 1}, true)
		if r := findReservation(t, f.status(), first); !reflect.DeepEqual(r.Resources, ios) {
			t.Fatalf("idle device retained other resources: %+v", r)
		}
	})
}
