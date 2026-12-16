//go:build darwin || linux

package resourcebroker

import (
	"bufio"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestLedgerPreservesUnknownFieldsAndRejectsDamage(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "state.json")
	original := `{"reservations":[{"id":"10000000-0000-4000-8000-000000000001","task":"20000000-0000-4000-8000-000000000001","purpose":"old","resources":{},"holder_pid":1,"daemon_pid":1,"requested_at":1,"deadline":100,"cancelled":false,"released":false,"future":{"x":42}}],"futureTop":{"value":123}}`
	if err := os.WriteFile(path, []byte(original), 0600); err != nil {
		t.Fatal(err)
	}
	l, err := openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	if err = l.commit(); err != nil {
		t.Fatal(err)
	}
	if err = l.close(); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var got, want any
	if json.Unmarshal(data, &got) != nil || json.Unmarshal([]byte(original), &want) != nil {
		t.Fatal("invalid JSON")
	}
	gb, _ := json.Marshal(got)
	wb, _ := json.Marshal(want)
	if string(gb) != string(wb) {
		t.Fatalf("unknown data changed: %s", data)
	}
	// A failure before rename must leave the prior committed ledger intact.
	if err = os.Mkdir(filepath.Join(root, "state.next"), 0700); err != nil {
		t.Fatal(err)
	}
	l, err = openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	l.fields["futureTop"] = json.RawMessage(`{"value":456}`)
	if err = l.commit(); err == nil {
		t.Fatal("commit unexpectedly succeeded")
	}
	if err = l.close(); err != nil {
		t.Fatal(err)
	}
	after, err := os.ReadFile(path)
	if err != nil || string(after) != string(data) {
		t.Fatal("failed commit changed the ledger")
	}
	if err = os.WriteFile(path, []byte(`{"reservations":`), 0600); err != nil {
		t.Fatal(err)
	}
	if l, err = openLedger(root); err == nil {
		l.close()
		t.Fatal("corrupt ledger accepted")
	}
	data, err = os.ReadFile(path)
	if err != nil || string(data) != `{"reservations":` {
		t.Fatal("corrupt ledger was changed")
	}
}

func TestLedgerPolicyFailsClosed(t *testing.T) {
	root := t.TempDir()
	l, err := openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	if l.policy != (resourcePolicy{ResidentDevices: 1, NativeBuilds: 1, DesktopInput: 1}) {
		t.Fatalf("wrong default policy: %+v", l.policy)
	}
	if err = l.close(); err != nil {
		t.Fatal(err)
	}
	policyPath := filepath.Join(root, "policy.json")
	invalid := []byte(`{"resident_devices":1,"native_builds":1}`)
	if err = os.WriteFile(policyPath, invalid, 0600); err != nil {
		t.Fatal(err)
	}
	if l, err = openLedger(root); err == nil {
		l.close()
		t.Fatal("incomplete policy accepted")
	}
	after, err := os.ReadFile(policyPath)
	if err != nil || string(after) != string(invalid) {
		t.Fatal("invalid policy was changed")
	}
	if err = os.Remove(policyPath); err != nil {
		t.Fatal(err)
	}
	l, err = openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	if err = l.close(); err != nil {
		t.Fatal(err)
	}
}

func TestRustAuthorityLockCompatibility(t *testing.T) {
	rustc, err := exec.LookPath("rustc")
	if err != nil {
		t.Skip("rustc required for cross-language lock test")
	}
	binary := filepath.Join(t.TempDir(), "lock-probe")
	cmd := exec.Command(rustc, "--edition=2024", "testdata/lock_probe.rs", "-o", binary)
	if output, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("compile lock probe: %v: %s", err, output)
	}
	root := t.TempDir()
	l, err := openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(root, "authority.lock")
	out, err := exec.Command(binary, path, "try").Output()
	if err != nil || strings.TrimSpace(string(out)) != "blocked" {
		t.Fatalf("Rust did not observe Go lock: %q %v", out, err)
	}
	if err = l.close(); err != nil {
		t.Fatal(err)
	}
	cmd = exec.Command(binary, path, "hold")
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	line, err := bufio.NewReader(stdout).ReadString('\n')
	if err != nil || strings.TrimSpace(line) != "locked" {
		t.Fatalf("Rust lock: %q %v", line, err)
	}
	type result struct {
		ledger *lockedLedger
		err    error
	}
	acquired := make(chan result, 1)
	go func() { ledger, err := openLedger(root); acquired <- result{ledger, err} }()
	select {
	case r := <-acquired:
		if r.ledger != nil {
			r.ledger.close()
		}
		t.Fatalf("Go did not wait for Rust lock: %v", r.err)
	case <-time.After(150 * time.Millisecond):
	}
	if _, err = stdin.Write([]byte{1}); err != nil {
		t.Fatal(err)
	}
	select {
	case r := <-acquired:
		if r.err != nil {
			t.Fatal(r.err)
		}
		if err = r.ledger.close(); err != nil {
			t.Fatal(err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("Go did not acquire released Rust lock")
	}
}
