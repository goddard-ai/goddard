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
	"testing"
	"time"
)

func TestBrokerInventoryTransactions(t *testing.T) {
	ios := resourceSet{Exclusive: []string{"ios:00000000-0000-0000-0000-000000000001"}, ResidentDevices: 1}
	android := resourceSet{Exclusive: []string{"android:Pixel_Test"}, ResidentDevices: 1}

	t.Run("ownership changes during probe", func(t *testing.T) {
		f := newTransactions(t)
		device := f.acquire(1, ios, true)
		build := f.acquire(2, resourceSet{NativeBuilds: 1}, true)
		b, err := New(f.root)
		if err != nil {
			t.Fatal(err)
		}
		calls := 0
		var pending <-chan error
		b.observe = func() observation {
			calls++
			if calls > 1 {
				return observation{Devices: ios.Exclusive}
			}
			// Hold the first sample until both control operations have finished.
			// They must not need a lock held by the probe.
			done := make(chan error, 1)
			go func() {
				lease, err := b.Operate(brokerTestID(2), "", Operation{Action: "lease_status", ID: build})
				if err == nil && !goGranted(lease.Reservations, build) {
					err = fmt.Errorf("lost build lease")
				}
				if err == nil {
					cancelled, e := b.Operate(brokerTestID(1), "", Operation{Action: "cancel", ID: device})
					err = e
					if err == nil && !slices.ContainsFunc(cancelled.Reservations, func(r reservation) bool { return r.ID == device && r.Cancelled }) {
						err = fmt.Errorf("lost cancelled device")
					}
				}
				done <- err
			}()
			select {
			case err := <-done:
				if err != nil {
					t.Error(err)
				}
			case <-time.After(2 * time.Second):
				pending = done
			}
			return observation{}
		}
		s, err := b.Operate(brokerTestID(3), "", Operation{Action: "acquire", Resources: ios, Purpose: "waiter", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
		if err != nil {
			t.Fatal(err)
		}
		if pending != nil {
			t.Fatalf("control requests blocked behind device probe: %v", <-pending)
		}
		if calls != 2 || s.RequestID == nil || findReservation(t, s.Reservations, *s.RequestID).GrantedAt != nil || !findReservation(t, s.Reservations, device).Cancelled {
			t.Fatalf("stale inventory accepted after %d probes: %+v", calls, s)
		}
	})

	t.Run("diagnostics versus grants", func(t *testing.T) {
		f := newTransactions(t)
		f.obs = observation{Devices: ios.Exclusive}
		id := f.acquire(1, ios, false)
		f.edit(id, func(row map[string]any) {
			row["duration_seconds"] = uint64(math.MaxUint64)
			delete(row, "waiting_on")
		})
		read := func() []byte {
			data, err := os.ReadFile(filepath.Join(f.root, "state.json"))
			if err != nil {
				t.Fatal(err)
			}
			return data
		}
		before := read()
		status := brokerOperation{kind: operationStatus, task: brokerTestID(1), id: id}
		pending := findReservation(t, f.run(status), id)
		if pending.GrantedAt != nil || pending.DurationSeconds == math.MaxUint64 || pending.WaitingOn == nil || !bytes.Equal(before, read()) {
			t.Fatal("status did not refresh diagnostics in memory only")
		}
		f.obs = observation{}
		rows := f.run(status)
		if !goGranted(rows, id) {
			t.Fatal("slot did not become available")
		}
		var persisted struct{ Reservations []reservation }
		if err := json.Unmarshal(read(), &persisted); err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(rows, persisted.Reservations) {
			t.Fatalf("persisted rows differ: %+v vs %+v", rows, persisted.Reservations)
		}
	})

	t.Run("one probe class failed", func(t *testing.T) {
		for _, tc := range []struct {
			stopped, unknown resourceSet
			blind            string
		}{{ios, android, "android:"}, {android, ios, "ios:"}} {
			f := newTransactions(t)
			f.policy(1, 2)
			stopped := f.acquire(1, tc.stopped, true)
			unknown := f.acquire(2, tc.unknown, true)
			f.obs = unprobedObservation()
			f.release(1, stopped)
			f.release(2, unknown)
			f.obs = observation{Blind: []string{tc.blind}, Errors: []string{"one device inventory unavailable"}}
			next := f.acquire(3, tc.stopped, true)
			rows := f.status()
			if len(rows) != 2 || !goGranted(rows, next) || !findReservation(t, rows, unknown).Released {
				t.Fatalf("wrong retention for %s: %+v", tc.blind, rows)
			}
			f.obs = observation{}
			if rows := f.status(); len(rows) != 1 || rows[0].ID != next {
				t.Fatalf("recovery left stale rows: %+v", rows)
			}
		}
	})

	t.Run("admission preserves head capacity", func(t *testing.T) {
		f := newTransactions(t)
		f.policy(3, 1)
		f.obs = observation{Devices: ios.Exclusive}
		mixed := ios
		mixed.NativeBuilds = 1
		head := f.acquire(1, mixed, false)
		b, err := New(f.root)
		if err != nil {
			t.Fatal(err)
		}
		admit := func(task int, count uint32) Status {
			t.Helper()
			op := Operation{Action: "admission", ID: brokerTestID(task + 10), Resources: resourceSet{NativeBuilds: count}, Purpose: "spare capacity", Claim: admissionOwner{Daemon: brokerTestID(task + 20), Provider: "codex", Model: "test", LiveLimit: 1, HardCap: 1}}
			s, err := b.Operate(brokerTestID(task), "", op)
			if err != nil {
				t.Fatal(err)
			}
			return s
		}
		spare := admit(2, 2)
		if !goGranted(spare.Reservations, brokerTestID(12)) || goGranted(spare.Reservations, head) {
			t.Fatal("spare capacity was not used correctly")
		}
		last := admit(3, 1)
		if goGranted(last.Reservations, brokerTestID(13)) || !slices.ContainsFunc(last.AdmissionBlockers, func(b AdmissionBlocker) bool {
			return b.Kind == "hostResources" && strings.Contains(b.Detail, "earlier resource request")
		}) {
			t.Fatalf("missing FIFO protection: %+v", last)
		}
		f.obs = observation{}
		if !goGranted(f.status(), head) {
			t.Fatal("head lost its reserved slot")
		}
	})

	t.Run("external head yields slot", func(t *testing.T) {
		f := newTransactions(t)
		taken := "ios:00000000-0000-0000-0000-000000000042"
		f.obs = observation{Devices: []string{taken}}
		head := f.acquire(1, resourceSet{ResidentDevices: 1, Exclusive: []string{taken}}, false)
		f.acquire(2, resourceSet{ResidentDevices: 1, Exclusive: []string{"ios:00000000-0000-0000-0000-000000000099"}}, true)
		reason := findReservation(t, f.status(), head).WaitingOn
		if reason == nil || *reason != "device "+taken+" is running outside Goddard" {
			t.Fatalf("unexpected external-device reason: %v", reason)
		}
	})

	t.Run("pool and exclusive wait reasons", func(t *testing.T) {
		f := newTransactions(t)
		f.policy(3, 2)
		const key = "ios:91D40099-A056-497D-A572-ADDDFD6A8F23"
		first := f.acquire(1, resourceSet{Exclusive: []string{"android:octane-tuneful-conch"}, ResidentDevices: 1, NativeBuilds: 1}, true)
		cmd := brokerWorkload(t, false)
		f.attach(first, cmd)
		sim := resourceSet{Exclusive: []string{key}, ResidentDevices: 1}
		second := f.acquire(2, sim, true)
		f.obs = observation{Devices: sim.Exclusive}
		f.release(1, first)
		f.release(2, second)
		check := func(id, want string) {
			t.Helper()
			row := findReservation(t, f.status(), id)
			if row.WaitingOn == nil {
				t.Fatalf("no reason for %s", id)
			}
			if *row.WaitingOn != want {
				t.Fatalf("got %q, expected %q", *row.WaitingOn, want)
			}
		}
		retainer := fmt.Sprintf("task %s (released; device %s retained)", brokerTestID(2), key)
		pool := fmt.Sprintf("resident devices 2/2 held by task %s (released; workload process group %d still running), %s", brokerTestID(1), cmd.Process.Pid, retainer)
		for _, name := range []string{"android:905d3a9e", "linux:webkitgtk"} {
			id := f.acquire(3, resourceSet{Exclusive: []string{name}, ResidentDevices: 1}, false)
			check(id, pool)
			f.run(brokerOperation{kind: operationCancel, task: brokerTestID(3), id: id})
		}
		phone := f.acquire(3, resourceSet{Exclusive: []string{"device:905d3a9e"}}, true)
		f.release(3, phone)
		check(f.acquire(2, sim, false), "device "+key+" held by "+retainer)
		stopBrokerWorkload(t, cmd)
	})
}
