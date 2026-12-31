//go:build darwin || linux

package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// A text-only protocol peer. No JavaScript, browser, or desktop is run.
func TestComputerKernelPeer(t *testing.T) {
	if os.Getenv("GODDARD_COMPUTER_USE_SERVER") != "fixture-text-only" {
		return
	}
	if os.Getenv("GODDARD_AGENT_TOKEN") != "" || os.Getenv("GODDARD_COMPUTER_USE_SESSIONS_DIRECTORY") != "" {
		os.Exit(4)
	}
	scanner := bufio.NewScanner(os.Stdin)
	scanner.Buffer(nil, 2<<20)
	count := 0
	for scanner.Scan() {
		var req struct {
			ID, Method string
			Params     struct {
				Name      string
				Arguments struct {
					Code    string
					Timeout uint64 `json:"timeout_ms"`
				}
			}
		}
		if json.Unmarshal(scanner.Bytes(), &req) != nil || req.ID == "" || req.Method != "tools/call" {
			os.Exit(2)
		}
		count++
		if req.Params.Name == "js_reset" {
			count = 0
		} else if req.Params.Name != "js" || req.Params.Arguments.Timeout == 0 {
			os.Exit(3)
		}
		switch req.Params.Arguments.Code {
		case "lost":
			_ = os.WriteFile("attempt", []byte("one"), 0600)
			os.Exit(1)
		case "wait":
			_ = os.WriteFile("started", nil, 0600)
			time.Sleep(20 * time.Second)
		case "wrong":
			req.ID = "other"
		}
		if json.NewEncoder(os.Stdout).Encode(map[string]any{"id": req.ID, "result": count}) != nil {
			os.Exit(5)
		}
	}
	os.Exit(0)
}

func testTextKernel(t *testing.T) *computerKernel {
	t.Helper()
	t.Setenv("GODDARD_AGENT_TOKEN", "fixture")
	t.Setenv("GODDARD_COMPUTER_USE_SESSIONS_DIRECTORY", "shared")
	binary, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	k := newComputerKernel(t.TempDir(), t.TempDir(), "fixture-text-only", binary)
	k.command = func() *exec.Cmd {
		return exec.CommandContext(context.Background(), binary, "-test.run=^TestComputerKernelPeer$")
	}
	t.Cleanup(k.close)
	return k
}

func TestComputerKernelIsolationAndRecovery(t *testing.T) {
	a, b := testTextKernel(t), testTextKernel(t)
	call := func(k *computerKernel, code, want string) {
		t.Helper()
		got, err := k.call(t.Context(), k.current(), &code, nil, nil)
		if err != nil || string(got) != want {
			t.Fatalf("call %s: got %s, %v", code, got, err)
		}
	}
	call(a, "first", "1")
	call(a, "second", "2")
	call(b, "first", "1")
	for _, code := range []string{"wrong", "lost"} {
		if _, err := a.call(t.Context(), a.current(), &code, nil, nil); err == nil {
			t.Fatal("accepted missing or mismatched reply")
		}
		call(a, "fresh", "1")
	}
	if _, err := os.Stat(filepath.Join(a.cwd, "attempt")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(a.directory, "computer-use-disabled"), nil, 0600); err != nil {
		t.Fatal(err)
	}
	code := "disabled"
	if _, err := a.call(t.Context(), a.current(), &code, nil, nil); err == nil {
		t.Fatal("disabled session executed")
	}
}

func TestComputerKernelResetInvalidatesRunAndQueue(t *testing.T) {
	k := testTextKernel(t)
	generation := k.current()
	done := make(chan error, 1)
	go func() { code := "wait"; _, err := k.call(t.Context(), generation, &code, nil, nil); done <- err }()
	deadline := time.Now().Add(5 * time.Second)
	for {
		if _, err := os.Stat(filepath.Join(k.cwd, "started")); err == nil {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("peer did not start")
		}
		time.Sleep(time.Millisecond * 5)
	}
	timeout := uint64(20)
	code := "queued"
	if _, err := k.call(t.Context(), generation, &code, &timeout, nil); err == nil || !strings.Contains(err.Error(), "queue wait") {
		t.Fatal("deadline excluded queue time")
	}
	if v, err := k.call(t.Context(), generation, nil, nil, nil); err != nil || string(v) != "0" {
		t.Fatalf("reset: %s %v", v, err)
	}
	if err := <-done; err == nil || !strings.Contains(err.Error(), "cancelled") {
		t.Fatal("old action survived reset")
	}
	if _, err := k.call(t.Context(), generation, &code, nil, nil); err == nil {
		t.Fatal("stale action accepted")
	}
	if v, err := k.call(t.Context(), k.current(), &code, nil, nil); err != nil || string(v) != "1" {
		t.Fatal("old action leaked into new kernel")
	}
	k.close()
	if _, err := k.call(t.Context(), k.current(), &code, nil, nil); err == nil {
		t.Fatal("closed kernel restarted")
	}
}
