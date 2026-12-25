//go:build unix

package storage

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestDataDirectoryLockOwnership(t *testing.T) {
	root := t.TempDir()
	first, err := lockDataDirectory(root, nil, time.Second, time.Millisecond)
	if err != nil {
		t.Fatal(err)
	}
	defer first.Close()
	data, err := os.ReadFile(filepath.Join(root, "daemon.lock"))
	if err != nil || string(data) != fmt.Sprint(os.Getpid()) {
		t.Fatalf("owner file: %q %v", data, err)
	}
	if _, err := lockDataDirectory(root, nil, 30*time.Millisecond, 5*time.Millisecond); err == nil || !strings.Contains(err.Error(), "another Goddard daemon already owns") {
		t.Fatalf("second lock: %v", err)
	}
	if err := first.Close(); err != nil {
		t.Fatal(err)
	}
	next, err := lockDataDirectory(root, nil, time.Second, time.Millisecond)
	if err != nil {
		t.Fatal(err)
	}
	next.Close()
}

// The same file lock must exclude both implementations during a rolling handoff.
func TestRustDaemonSharesDataDirectoryLock(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to the Rust daemon executable")
	}
	root := t.TempDir()
	owner, err := OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	release, err := owner.TryBossAuthority()
	if err != nil {
		t.Fatal(err)
	}
	if err := owner.Close(); !errors.Is(err, ErrDirectoryOwnerBusy) {
		release()
		t.Fatalf("directory lock closed while Boss authority was leased: %v", err)
	}
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=lock-test-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	stderr, err := cmd.StderrPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	waiting := make(chan bool, 1)
	go func() {
		scanner := bufio.NewScanner(stderr)
		for scanner.Scan() {
			if strings.Contains(scanner.Text(), "waiting for Goddard daemon") {
				waiting <- true
				return
			}
		}
		waiting <- false
	}()
	select {
	case ok := <-waiting:
		if !ok {
			t.Fatal("Rust daemon exited without waiting for lock")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("Rust daemon did not report lock contention")
	}
	release()
	if err := owner.Close(); err != nil {
		t.Fatal(err)
	}
	ready := make(chan error, 1)
	go func() {
		var value struct {
			Address string `json:"address"`
		}
		err := json.NewDecoder(stdout).Decode(&value)
		if err == nil && value.Address == "" {
			err = fmt.Errorf("missing readiness address")
		}
		ready <- err
	}()
	select {
	case err := <-ready:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon did not become ready after lock release")
	}
	if _, err := lockDataDirectory(root, nil, 50*time.Millisecond, 5*time.Millisecond); err == nil {
		t.Fatal("Go acquired lock held by Rust daemon")
	}
}
