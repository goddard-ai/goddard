//go:build darwin || linux

package resourcebroker

import (
	"bufio"
	"context"
	"fmt"
	"io"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"
)

// Each workload has its own process group. Wait even on an assertion failure
// so neither the child nor its process group survives the test.
func brokerWorkload(t *testing.T, ignoreTerm bool) *exec.Cmd {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	cmd := exec.CommandContext(ctx, "/bin/sleep", "30")
	if ignoreTerm {
		cmd = exec.CommandContext(ctx, os.Args[0], "-test.run=^TestBrokerProcessHelper$")
		cmd.Env = append(os.Environ(), "GODDARD_BROKER_PROCESS_HELPER=1")
	}
	// A timeout must not count as a successful broker escalation.
	cmd.Cancel = func() error {
		if ctx.Err() == context.DeadlineExceeded {
			t.Error("timed out waiting for broker workload")
		}
		return cmd.Process.Kill()
	}
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	t.Cleanup(func() {
		cancel()
		if cmd.Process != nil && cmd.ProcessState == nil {
			_ = cmd.Wait()
		}
	})
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	if ignoreTerm {
		line, err := bufio.NewReader(stdout).ReadString('\n')
		if err != nil || strings.TrimSpace(line) != "ready" {
			t.Fatalf("workload startup: %q %v", line, err)
		}
	}
	return cmd
}

func expectExitSignal(t *testing.T, cmd *exec.Cmd, signal syscall.Signal) {
	t.Helper()
	err := cmd.Wait()
	if cmd.ProcessState == nil || cmd.ProcessState.Sys().(syscall.WaitStatus).Signal() != signal {
		t.Fatalf("expected %s, got %v", signal, err)
	}
}

func stopBrokerWorkload(t *testing.T, cmd *exec.Cmd) {
	t.Helper()
	if err := cmd.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	expectExitSignal(t, cmd, syscall.SIGKILL)
}

func (f *transactionFixture) attach(id string, cmd *exec.Cmd) reservation {
	f.t.Helper()
	rows := f.run(brokerOperation{kind: operationAttach, task: brokerTestID(1), id: id, workloadPID: uint32(cmd.Process.Pid)})
	row := findReservation(f.t, rows, id)
	if row.WorkloadPID == nil || *row.WorkloadPID != uint32(cmd.Process.Pid) {
		f.t.Fatal("workload was not attached")
	}
	return row
}

func TestBrokerWorkloadRelease(t *testing.T) {
	for name, set := range map[string]resourceSet{
		"build": {NativeBuilds: 1},
		"VM":    {Exclusive: []string{"linux:gtk-proof-vm"}, ResidentDevices: 1, NativeBuilds: 1},
	} {
		t.Run(name, func(t *testing.T) {
			f := newTransactions(t)
			first := f.acquire(1, set, true)
			cmd := brokerWorkload(t, false)
			f.attach(first, cmd)
			f.release(1, first)
			second := f.acquire(2, set, false)
			row := findReservation(t, f.status(), first)
			if row.ReapSignalledAt != nil || !row.Released {
				t.Fatalf("invalid live release: %+v", row)
			}
			stopBrokerWorkload(t, cmd)
			if !goGranted(f.status(), second) {
				t.Fatal("capacity did not transfer after exit")
			}
		})
	}
}

func TestBrokerWorkloadRestart(t *testing.T) {
	f := newTransactions(t)
	set := resourceSet{NativeBuilds: 1}
	first := f.acquire(1, set, true)
	cmd := brokerWorkload(t, true)
	f.attach(first, cmd)
	f.edit(first, func(row map[string]any) {
		row["daemon_pid"], row["holder_pid"], row["deadline"] = math.MaxInt32, math.MaxInt32, 0
	})
	restarted, err := New(f.root)
	if err != nil {
		t.Fatal(err)
	}
	s, err := restarted.Operate(brokerTestID(2), "", Operation{Action: "acquire", Resources: set, HolderPID: uint32(os.Getpid()), WaitSeconds: 60, Purpose: "after restart"})
	if err != nil {
		t.Fatal(err)
	}
	if s.RequestID == nil || !findReservation(t, s.Reservations, first).Cancelled || findReservation(t, s.Reservations, *s.RequestID).GrantedAt != nil {
		t.Fatalf("lost live workload during restart: %+v", s)
	}
	stopBrokerWorkload(t, cmd)
	if !goGranted(f.status(), *s.RequestID) {
		t.Fatal("waiter did not advance after exit")
	}
}

func TestBrokerWorkloadUnfenced(t *testing.T) {
	f := newTransactions(t)
	set := resourceSet{NativeBuilds: 1}
	first := f.acquire(1, set, true)
	cmd := brokerWorkload(t, false)
	f.attach(first, cmd)
	f.edit(first, func(row map[string]any) {
		row["holder_pid"], row["workload_started"] = math.MaxInt32, 1
	})
	second := f.acquire(2, set, false)
	for _, legacy := range []bool{false, true} {
		if legacy {
			f.edit(first, func(row map[string]any) { delete(row, "workload_started") })
		}
		rows := f.status()
		if findReservation(t, rows, first).ReapSignalledAt != nil || goGranted(rows, second) {
			t.Fatalf("identity fence lost, legacy=%v", legacy)
		}
	}
	stopBrokerWorkload(t, cmd)
}

func TestBrokerOrphanSignals(t *testing.T) {
	for _, ignore := range []bool{false, true} {
		t.Run(fmt.Sprintf("ignoreTerm=%v", ignore), func(t *testing.T) {
			f := newTransactions(t)
			set := resourceSet{NativeBuilds: 1}
			first := f.acquire(1, set, true)
			cmd := brokerWorkload(t, ignore)
			if f.attach(first, cmd).WorkloadStarted == nil {
				t.Skip("process birth stamp unavailable on this build")
			}
			f.edit(first, func(row map[string]any) { row["holder_pid"] = math.MaxInt32 })
			next := buildRequest(2, set, "")
			rows := f.run(next)
			row := findReservation(t, rows, first)
			if !row.Cancelled || row.ReapSignalledAt == nil || findReservation(t, rows, next.outcome.ID).GrantedAt != nil {
				t.Fatalf("unexpected orphan state: %+v", rows)
			}
			if ignore {
				if !(hostProcesses{}).groupAlive(uint32(cmd.Process.Pid)) {
					t.Fatal("orphan exited before grace")
				}
				f.edit(first, func(row map[string]any) { row["reap_signalled_at"] = 0 })
				f.status()
				expectExitSignal(t, cmd, syscall.SIGKILL)
			} else {
				expectExitSignal(t, cmd, syscall.SIGTERM)
			}
			if !goGranted(f.status(), next.outcome.ID) {
				t.Fatal("orphan exit did not release capacity")
			}
		})
	}
}

func TestBrokerLeaseOwnership(t *testing.T) {
	build := resourceSet{NativeBuilds: 1}
	reanchor := func(task int, id string, pid int) brokerOperation {
		return brokerOperation{kind: operationReanchor, task: brokerTestID(task), id: id, ownerPID: uint32(pid)}
	}
	daemonExited := func(row map[string]any) { row["daemon_pid"] = math.MaxInt32 }
	t.Run("surviving owner", func(t *testing.T) {
		f := newTransactions(t)
		id := f.acquire(1, build, true)
		owner := brokerWorkload(t, false)
		f.run(reanchor(1, id, owner.Process.Pid))
		f.edit(id, daemonExited)
		row := findReservation(t, f.status(), id)
		if row.OwnerPID == nil || *row.OwnerPID != uint32(owner.Process.Pid) || row.GrantedAt == nil || row.Cancelled || row.Released {
			t.Fatalf("owner lost claim: %+v", row)
		}
		stopBrokerWorkload(t, owner)
		if len(f.status()) != 0 {
			t.Fatal("claim outlived owner")
		}
	})
	t.Run("agent holder", func(t *testing.T) {
		f := newTransactions(t)
		held := f.acquire(1, build, true)
		agent := brokerWorkload(t, false)
		op := buildRequest(2, build, "")
		op.holderPID = uint32(agent.Process.Pid)
		f.run(op)
		id := op.outcome.ID
		f.run(reanchor(1, held, os.Getpid()))
		f.run(reanchor(2, id, os.Getpid()))
		f.edit(held, daemonExited)
		f.edit(id, daemonExited)
		rows := f.status()
		if findReservation(t, rows, held).Cancelled || findReservation(t, rows, id).Cancelled {
			t.Fatal("live claim cancelled")
		}
		stopBrokerWorkload(t, agent)
		if rows := f.status(); len(rows) != 1 || rows[0].ID != held || rows[0].Cancelled {
			t.Fatalf("unexpected rows after agent exit: %+v", rows)
		}
	})
	t.Run("invalid owners", func(t *testing.T) {
		f := newTransactions(t)
		id := f.acquire(1, build, true)
		f.reject(reanchor(1, id, math.MaxInt32))
		f.reject(reanchor(2, id, os.Getpid()))
		f.run(brokerOperation{kind: operationCancel, task: brokerTestID(1), id: id})
		f.reject(reanchor(1, id, os.Getpid()))
	})
}

// Each subprocess starts from a different project directory. Its stdin
// keeps the holder alive until the parent has observed all four reservations.
func TestBrokerProjectProcesses(t *testing.T) {
	if task := os.Getenv("GODDARD_BROKER_PROJECT_WORKER"); task != "" {
		cwd, err := os.Getwd()
		if err != nil {
			t.Fatal(err)
		}
		b, err := New(os.Getenv("GODDARD_BROKER_PROJECT_ROOT"))
		if err != nil {
			t.Fatal(err)
		}
		_, err = b.Operate(task, "", Operation{Action: "acquire", Resources: ResourceSet{NativeBuilds: 1}, Purpose: "project " + cwd, HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
		if err != nil {
			t.Fatal(err)
		}
		fmt.Println("ready")
		if _, err := bufio.NewReader(os.Stdin).ReadString('\n'); err != nil {
			t.Fatal(err)
		}
		return
	}
	f := newTransactions(t)
	type worker struct {
		cmd *exec.Cmd
		in  io.WriteCloser
		out io.Reader
	}
	var workers []worker
	for i := 1; i <= 4; i++ {
		dir := filepath.Join(t.TempDir(), fmt.Sprintf("project-%d", i))
		if err := os.Mkdir(dir, 0700); err != nil {
			t.Fatal(err)
		}
		ctx, cancel := context.WithTimeout(t.Context(), 20*time.Second)
		cmd := exec.CommandContext(ctx, os.Args[0], "-test.run=^TestBrokerProjectProcesses$")
		cmd.Dir = dir
		cmd.Env = append(os.Environ(), "GODDARD_BROKER_PROJECT_WORKER="+brokerTestID(i), "GODDARD_BROKER_PROJECT_ROOT="+f.root)
		t.Cleanup(func() {
			cancel()
			if cmd.Process != nil && cmd.ProcessState == nil {
				_ = cmd.Wait()
			}
		})
		in, err := cmd.StdinPipe()
		if err != nil {
			t.Fatal(err)
		}
		out, err := cmd.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		workers = append(workers, worker{cmd, in, out})
	}
	for _, w := range workers {
		if line, err := bufio.NewReader(w.out).ReadString('\n'); err != nil || strings.TrimSpace(line) != "ready" {
			t.Fatalf("worker startup: %q %v", line, err)
		}
	}
	rows := f.status()
	granted := 0
	projects := map[string]bool{}
	for _, row := range rows {
		if row.GrantedAt != nil {
			granted++
		}
		projects[row.Purpose] = true
	}
	if len(rows) != 4 || granted != 1 || len(projects) != 4 {
		t.Fatalf("unexpected concurrent reservations: %+v", rows)
	}
	for _, w := range workers {
		if _, err := fmt.Fprintln(w.in, "done"); err != nil {
			t.Fatal(err)
		}
		if err := w.in.Close(); err != nil {
			t.Fatal(err)
		}
	}
	for _, w := range workers {
		if err := w.cmd.Wait(); err != nil {
			t.Fatal(err)
		}
	}
	if rows := f.status(); len(rows) != 0 {
		t.Fatalf("rows survived worker exit: %+v", rows)
	}
}

func TestClearLockFencesWorkloadAndPreservesHandoff(t *testing.T) {
	f := newTransactions(t)
	broker, err := New(f.root)
	if err != nil {
		t.Fatal(err)
	}
	broker.observe = func() observation { t.Fatal("clear must not probe device inventory"); return observation{} }
	set := resourceSet{NativeBuilds: 1}
	first := f.acquire(1, set, true)
	if _, err = broker.ClearLock(first); err == nil {
		t.Fatal("cleared unattached reservation")
	}
	cmd := brokerWorkload(t, false)
	attached := f.attach(first, cmd)
	if attached.WorkloadStarted == nil {
		t.Fatal("no workload identity")
	}
	stamp := *attached.WorkloadStarted
	second := f.acquire(2, set, false)
	if _, err = broker.ClearLock(second); err == nil {
		t.Fatal("cleared queued reservation")
	}
	f.edit(first, func(row map[string]any) { row["workload_started"] = stamp + 1 })
	if _, err = broker.ClearLock(first); err == nil {
		t.Fatal("accepted stale workload identity")
	}
	f.edit(first, func(row map[string]any) { row["workload_started"] = stamp })
	status, err := broker.ClearLock(first)
	if err != nil {
		t.Fatal(err)
	}
	row := findReservation(t, status.Reservations, first)
	if !row.Cancelled || !row.Released || status.RequestID == nil || *status.RequestID != first || goGranted(status.Reservations, second) {
		t.Fatal("premature capacity handoff or missing cancellation")
	}
	if err := cmd.Process.Signal(syscall.Signal(0)); err != nil {
		t.Fatal("clear terminated workload directly")
	}
	stopBrokerWorkload(t, cmd)
	status, err = broker.ClearLock(first)
	if err != nil || !goGranted(status.Reservations, second) {
		t.Fatalf("no handoff after exit: %v", err)
	}
}
