//go:build unix

package runtimeipc

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"
)

func TestAgentAskPublicationLockFencesAndCancels(t *testing.T) {
	root := t.TempDir()
	first := &SharedController{root: root}
	second := &SharedController{root: root}
	held, err := first.LockAgentAskPublication(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	if lock, err := second.LockAgentAskPublication(ctx); !errors.Is(err, context.DeadlineExceeded) {
		if lock != nil {
			_ = lock.Close()
		}
		t.Fatalf("contended lock: %v", err)
	}
	if err = held.Close(); err != nil {
		t.Fatal(err)
	}
	acquired, err := second.LockAgentAskPublication(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if err = acquired.Close(); err != nil {
		t.Fatal(err)
	}
	lockPath := filepath.Join(root, "agent-ask-publication.lock")
	if err = os.Remove(lockPath); err != nil {
		t.Fatal(err)
	}
	target := filepath.Join(root, "target")
	if err = os.WriteFile(target, nil, 0600); err != nil {
		t.Fatal(err)
	}
	if err = os.Symlink(target, lockPath); err != nil {
		t.Fatal(err)
	}
	if lock, err := first.LockAgentAskPublication(context.Background()); err == nil {
		if lock != nil {
			_ = lock.Close()
		}
		t.Fatal("symlink lock accepted")
	}
}

func TestAgentAskPublicationLockChild(t *testing.T) {
	root := os.Getenv("GODDARD_ASK_LOCK_CHILD")
	if root == "" {
		return
	}
	fmt.Println("started")
	lock, err := (&SharedController{root: root}).LockAgentAskPublication(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer lock.Close()
	fmt.Println("locked")
	_, _ = io.Copy(io.Discard, os.Stdin)
}

func TestAgentAskPublicationLockAcrossProcesses(t *testing.T) {
	root := t.TempDir()
	lock, err := (&SharedController{root: root}).LockAgentAskPublication(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer lock.Close()
	cmd := exec.Command(os.Args[0], "-test.run=^TestAgentAskPublicationLockChild$")
	cmd.Env = append(os.Environ(), "GODDARD_ASK_LOCK_CHILD="+root)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	lines := make(chan string, 2)
	go func() {
		scanner := bufio.NewScanner(stdout)
		for scanner.Scan() {
			lines <- scanner.Text()
		}
		close(lines)
	}()
	select {
	case line := <-lines:
		if line != "started" {
			t.Fatalf("child startup: %q", line)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("child did not start")
	}
	select {
	case line := <-lines:
		t.Fatalf("child passed a held gate: %q", line)
	case <-time.After(100 * time.Millisecond):
	}
	if err = lock.Close(); err != nil {
		t.Fatal(err)
	}
	select {
	case line := <-lines:
		if line != "locked" {
			t.Fatalf("child lock: %q", line)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("child did not acquire released gate")
	}
	_ = stdin.Close()
	if err = cmd.Wait(); err != nil {
		t.Fatal(err)
	}
}
