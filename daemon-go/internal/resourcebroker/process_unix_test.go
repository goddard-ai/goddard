//go:build darwin || linux

package resourcebroker

import (
	"bufio"
	"fmt"
	"os"
	"os/exec"
	"os/signal"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestProcessIdentityOracle(t *testing.T) {
	value := os.Getenv("GODDARD_BROKER_IDENTITY_PID")
	if value == "" {
		t.Skip("invoked by Rust compatibility test")
	}
	pid, err := strconv.ParseUint(value, 10, 32)
	if err != nil {
		t.Fatal(err)
	}
	stamp, ok := processStartTime(uint32(pid))
	if !ok {
		t.Fatal("process birth stamp unavailable")
	}
	fmt.Printf("BROKER_STAMP:%d\n", stamp)
}

func TestBrokerProcessHelper(t *testing.T) {
	if os.Getenv("GODDARD_BROKER_PROCESS_HELPER") != "1" {
		return
	}
	signal.Ignore(syscall.SIGTERM)
	fmt.Println("ready")
	for {
		time.Sleep(time.Hour)
	}
}

func TestOrphanReapingFencesProcessIdentity(t *testing.T) {
	cmd := exec.Command(os.Args[0], "-test.run=^TestBrokerProcessHelper$")
	cmd.Env = append(os.Environ(), "GODDARD_BROKER_PROCESS_HELPER=1")
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill() }()
	done := make(chan error, 1)
	go func() { done <- cmd.Wait() }()
	line, err := bufio.NewReader(stdout).ReadString('\n')
	if err != nil || strings.TrimSpace(line) != "ready" {
		t.Fatalf("helper startup: %q %v", line, err)
	}
	pid := uint32(cmd.Process.Pid)
	p := hostProcesses{}
	if !p.groupAlive(pid) || !p.alive(pid) {
		t.Fatal("test process is not alive")
	}
	stamp, ok := processStartTime(pid)
	if !ok {
		t.Skip("test process identity unavailable on this build")
	}
	row := reservation{}
	p.reap(&row, pid, 100)
	if row.ReapSignalledAt != nil || !p.alive(pid) {
		t.Fatal("legacy row signalled")
	}
	wrong := stamp + 1
	row.WorkloadStarted = &wrong
	p.reap(&row, pid, 100)
	if row.ReapSignalledAt != nil || !p.alive(pid) {
		t.Fatal("mismatched identity signalled")
	}
	row.WorkloadStarted = &stamp
	p.reap(&row, pid, 100)
	if row.ReapSignalledAt == nil || *row.ReapSignalledAt != 100 {
		t.Fatal("termination was not recorded")
	}
	p.reap(&row, pid, 101)
	if !p.groupAlive(pid) {
		t.Fatal("group was killed before the grace period")
	}
	p.reap(&row, pid, 102)
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("test group did not exit after escalation")
	}
}
