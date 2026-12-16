//go:build darwin || linux

package resourcebroker

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"sync"
	"testing"
	"time"
)

type rustBroker struct {
	cmd    *exec.Cmd
	in     io.WriteCloser
	dec    *json.Decoder
	err    bytes.Buffer
	cancel context.CancelFunc
	closed bool
}

type rustStatus struct {
	raw               json.RawMessage
	RequestID         *string            `json:"request_id"`
	AdmissionBlockers []admissionBlocker `json:"admission_blockers"`
	Reservations      []struct {
		ID        string  `json:"id"`
		GrantedAt *uint64 `json:"granted_at"`
	} `json:"reservations"`
}

func startRustBroker(t *testing.T, root string) *rustBroker {
	t.Helper()
	binary := os.Getenv("GODDARD_RESOURCE_BROKER_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_RESOURCE_BROKER_ORACLE to the Rust broker oracle")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	b := &rustBroker{cancel: cancel}
	b.cmd = exec.CommandContext(ctx, binary, root)
	b.cmd.Stderr = &b.err
	var err error
	b.in, err = b.cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := b.cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	b.dec = json.NewDecoder(stdout)
	if err = b.cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if !b.closed {
			_ = b.in.Close()
			_ = b.cmd.Wait()
			b.closed = true
		}
		b.cancel()
	})
	return b
}
func (b *rustBroker) call(t *testing.T, task string, operation any) rustStatus {
	t.Helper()
	if err := json.NewEncoder(b.in).Encode(map[string]any{"task": task, "operation": operation}); err != nil {
		t.Fatal(err)
	}
	var response struct {
		OK     bool            `json:"ok"`
		Error  string          `json:"error"`
		Status json.RawMessage `json:"status"`
	}
	if err := b.dec.Decode(&response); err != nil {
		t.Fatalf("Rust broker response: %v", err)
	}
	if !response.OK {
		t.Fatalf("Rust broker rejected operation: %s", response.Error)
	}
	var status rustStatus
	if err := json.Unmarshal(response.Status, &status); err != nil {
		t.Fatalf("invalid Rust status: %v", err)
	}
	status.raw = append(json.RawMessage(nil), response.Status...)
	return status
}
func (b *rustBroker) stop(t *testing.T) {
	t.Helper()
	if err := b.in.Close(); err != nil {
		t.Fatal(err)
	}
	if err := b.cmd.Wait(); err != nil {
		t.Fatalf("Rust broker exit: %v: %s", err, b.err.String())
	}
	b.closed = true
}
func rustGranted(s rustStatus, id string) bool {
	for _, r := range s.Reservations {
		if r.ID == id && r.GrantedAt != nil {
			return true
		}
	}
	return false
}
func goBrokerOp(t *testing.T, root string, op brokerOperation) []reservation {
	t.Helper()
	ledger, err := openLedger(root)
	if err != nil {
		t.Fatal(err)
	}
	rows, err := reconcileLedgerOperation(ledger, unprobedObservation(), uint64(time.Now().Unix()), hostProcesses{}, op)
	if err != nil {
		ledger.close()
		t.Fatal(err)
	}
	if err = ledger.close(); err != nil {
		t.Fatal(err)
	}
	return rows
}
func goGranted(rows []reservation, id string) bool {
	for _, r := range rows {
		if r.ID == id && r.GrantedAt != nil {
			return true
		}
	}
	return false
}
func rustAcquire(t *testing.T, b *rustBroker, task string) (rustStatus, string) {
	t.Helper()
	s := b.call(t, task, map[string]any{"action": "acquire", "resources": map[string]any{"native_builds": 1}, "purpose": "interop", "holder_pid": os.Getpid(), "wait_seconds": 60})
	if s.RequestID == nil {
		t.Fatal("Rust acquisition returned no ID")
	}
	return s, *s.RequestID
}
func goAcquire(t *testing.T, root, task string) ([]reservation, string) {
	t.Helper()
	result := acquireOutcome{}
	rows := goBrokerOp(t, root, brokerOperation{kind: operationAcquire, task: task, resources: resourceSet{NativeBuilds: 1}, purpose: "interop", holderPID: uint32(os.Getpid()), waitSeconds: 60, outcome: &result})
	if result.ID == "" {
		t.Fatal("Go acquisition returned no ID")
	}
	return rows, result.ID
}

func TestRustGoBrokerTransactionsShareAuthority(t *testing.T) {
	const a = "20000000-0000-4000-8000-000000000001"
	const b = "20000000-0000-4000-8000-000000000002"
	for _, rustFirst := range []bool{true, false} {
		t.Run(fmt.Sprintf("rust_first_%v", rustFirst), func(t *testing.T) {
			root := filepath.Join(t.TempDir(), "broker")
			oracle := startRustBroker(t, root)
			if rustFirst {
				first, rustID := rustAcquire(t, oracle, a)
				if !rustGranted(first, rustID) {
					t.Fatal("Rust initial reservation not granted")
				}
				waiting, goID := goAcquire(t, root, b)
				if goGranted(waiting, goID) {
					t.Fatal("Go overcommitted Rust capacity")
				}
				oracle.call(t, a, map[string]any{"action": "release", "id": rustID})
				rows := goBrokerOp(t, root, brokerOperation{kind: operationLeaseStatus, task: b, id: goID})
				if !goGranted(rows, goID) {
					t.Fatal("Go did not grant after Rust release")
				}
			} else {
				first, goID := goAcquire(t, root, a)
				if !goGranted(first, goID) {
					t.Fatal("Go initial reservation not granted")
				}
				waiting, rustID := rustAcquire(t, oracle, b)
				if rustGranted(waiting, rustID) {
					t.Fatal("Rust overcommitted Go capacity")
				}
				goBrokerOp(t, root, brokerOperation{kind: operationRelease, task: a, id: goID})
				status := oracle.call(t, b, map[string]any{"action": "lease_status", "id": rustID})
				if !rustGranted(status, rustID) {
					t.Fatal("Rust did not grant after Go release")
				}
			}
		})
	}
}

func TestGoReanchorsRustReservationAcrossOracleExit(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	root := filepath.Join(t.TempDir(), "broker")
	oracle := startRustBroker(t, root)
	status, id := rustAcquire(t, oracle, task)
	if !rustGranted(status, id) {
		t.Fatal("Rust reservation not granted")
	}
	goBrokerOp(t, root, brokerOperation{kind: operationReanchor, task: task, id: id, ownerPID: uint32(os.Getpid())})
	oracle.stop(t)
	rows := goBrokerOp(t, root, brokerOperation{kind: operationLeaseStatus, task: task, id: id})
	if !goGranted(rows, id) {
		t.Fatal("reservation was lost when Rust daemon exited")
	}
}

func TestGoBrokerStatusMatchesRustWire(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	root := filepath.Join(t.TempDir(), "broker")
	oracle := startRustBroker(t, root)
	_, id := rustAcquire(t, oracle, task)
	broker, err := New(root)
	if err != nil {
		t.Fatal(err)
	}
	goStatus, err := broker.Operate(task, "", Operation{Action: "lease_status", ID: id})
	if err != nil {
		t.Fatal(err)
	}
	rustStatus := oracle.call(t, task, map[string]any{"action": "lease_status", "id": id})
	goJSON, err := json.Marshal(goStatus)
	if err != nil {
		t.Fatal(err)
	}
	var left, right map[string]any
	if json.Unmarshal(goJSON, &left) != nil || json.Unmarshal(rustStatus.raw, &right) != nil {
		t.Fatal("invalid status JSON")
	}
	// Elapsed time can tick between two independent transactions.
	for _, status := range []map[string]any{left, right} {
		for _, item := range status["reservations"].([]any) {
			item.(map[string]any)["duration_seconds"] = float64(0)
		}
	}
	if !reflect.DeepEqual(left, right) {
		t.Fatalf("status differs\nGo: %s\nRust: %s", goJSON, rustStatus.raw)
	}
}

func TestRustGoConcurrentAcquisitionsDoNotOvercommit(t *testing.T) {
	const a = "20000000-0000-4000-8000-000000000001"
	const b = "20000000-0000-4000-8000-000000000002"
	root := filepath.Join(t.TempDir(), "broker")
	oracle := startRustBroker(t, root)
	start := make(chan struct{})
	var wg sync.WaitGroup
	var rustStatus rustStatus
	var rustID, goID string
	var goRows []reservation
	wg.Add(2)
	go func() { defer wg.Done(); <-start; rustStatus, rustID = rustAcquire(t, oracle, a) }()
	go func() { defer wg.Done(); <-start; goRows, goID = goAcquire(t, root, b) }()
	close(start)
	wg.Wait()
	if t.Failed() {
		return
	}
	if rustGranted(rustStatus, rustID) == goGranted(goRows, goID) {
		t.Fatalf("expected one grant, Rust=%v Go=%v", rustGranted(rustStatus, rustID), goGranted(goRows, goID))
	}
}

func TestRustGoAdmissionSharesModelCapacity(t *testing.T) {
	const a = "20000000-0000-4000-8000-000000000001"
	const b = "20000000-0000-4000-8000-000000000002"
	const aid = "10000000-0000-4000-8000-000000000001"
	const bid = "10000000-0000-4000-8000-000000000002"
	const daemon = "30000000-0000-4000-8000-000000000001"
	for _, rustFirst := range []bool{true, false} {
		t.Run(fmt.Sprintf("rust_first_%v", rustFirst), func(t *testing.T) {
			root := filepath.Join(t.TempDir(), "broker")
			oracle := startRustBroker(t, root)
			claim := admissionOwner{Daemon: daemon, Provider: "codex", Model: "m", LiveLimit: 1, HardCap: 1}
			rustAdmission := func(task, id string) rustStatus {
				return oracle.call(t, task, map[string]any{"action": "admission", "id": id, "resources": map[string]any{}, "purpose": "interop", "claim": claim})
			}
			goAdmission := func(task, id string) admissionOutcome {
				out := admissionOutcome{}
				goBrokerOp(t, root, brokerOperation{kind: operationAdmission, task: task, id: id, purpose: "interop", claim: claim, admissionOutcome: &out})
				return out
			}
			if rustFirst {
				if !rustGranted(rustAdmission(a, aid), aid) {
					t.Fatal("Rust ticket not granted")
				}
				denied := goAdmission(b, bid)
				if denied.Granted || len(denied.Blockers) != 1 || denied.Blockers[0].Kind != "modelLimit" {
					t.Fatalf("Go failed to enforce Rust model claim: %+v", denied)
				}
				oracle.call(t, a, map[string]any{"action": "release", "id": aid})
				if !goAdmission(b, bid).Granted {
					t.Fatal("Go ticket did not grant after Rust release")
				}
			} else {
				if !goAdmission(a, aid).Granted {
					t.Fatal("Go ticket not granted")
				}
				denied := rustAdmission(b, bid)
				if rustGranted(denied, bid) || len(denied.AdmissionBlockers) != 1 || denied.AdmissionBlockers[0].Kind != "modelLimit" {
					t.Fatal("Rust ignored Go model claim")
				}
				goBrokerOp(t, root, brokerOperation{kind: operationRelease, task: a, id: aid})
				if !rustGranted(rustAdmission(b, bid), bid) {
					t.Fatal("Rust ticket did not grant after Go release")
				}
			}
		})
	}
}

func TestRustGoAdmissionWireIgnoresUnknownCaseVariants(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	const id = "10000000-0000-4000-8000-000000000001"
	const daemon = "30000000-0000-4000-8000-000000000001"
	raw := json.RawMessage(`{"action":"admission","id":"` + id + `","resources":{},"purpose":"interop","claim":{"daemon":"` + daemon + `","Daemon":"ffffffff-ffff-4fff-8fff-ffffffffffff","provider":"codex","model":"m","live_limit":1,"hard_cap":2,"Live_Limit":99,"ALLOW_BURST":true}}`)
	op, err := DecodeOperation(raw)
	if err != nil {
		t.Fatal(err)
	}
	oracle := startRustBroker(t, filepath.Join(t.TempDir(), "broker"))
	status := oracle.call(t, task, raw)
	var result struct {
		Reservations []struct {
			ID        string          `json:"id"`
			Admission *admissionOwner `json:"admission"`
		} `json:"reservations"`
	}
	if err := json.Unmarshal(status.raw, &result); err != nil {
		t.Fatal(err)
	}
	for _, reservation := range result.Reservations {
		if reservation.ID == id && reservation.Admission != nil {
			if *reservation.Admission != op.Claim {
				t.Fatalf("Rust claim %+v differs from Go %+v", *reservation.Admission, op.Claim)
			}
			return
		}
	}
	t.Fatalf("Rust did not return the admission claim: %s", status.raw)
}

func TestRustRecognizesPreparedGoAcquisition(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	root := filepath.Join(t.TempDir(), "broker")
	oracle := startRustBroker(t, root)
	broker, err := New(root)
	if err != nil {
		t.Fatal(err)
	}
	id, err := NewReservationID()
	if err != nil {
		t.Fatal(err)
	}
	status, err := broker.Operate(task, "", Operation{Action: "acquire", ID: id, Resources: ResourceSet{NativeBuilds: 1}, Purpose: "interop", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || status.RequestID == nil || *status.RequestID != id {
		t.Fatalf("Go acquire: %+v %v", status, err)
	}
	rust := oracle.call(t, task, map[string]any{"action": "lease_status", "id": id})
	if !rustGranted(rust, id) {
		t.Fatalf("Rust could not read Go reservation: %s", rust.raw)
	}
	if err = broker.CancelPrepared(task, id); err != nil {
		t.Fatal(err)
	}
	if err = broker.CancelPrepared(task, id); err != nil {
		t.Fatal(err)
	}
}

func TestRustReadsGoReanchoredClaim(t *testing.T) {
	const task = "20000000-0000-4000-8000-000000000001"
	root := filepath.Join(t.TempDir(), "broker")
	oracle := startRustBroker(t, root)
	broker, err := New(root)
	if err != nil {
		t.Fatal(err)
	}
	status, err := broker.Operate(task, "", Operation{Action: "acquire", Resources: ResourceSet{NativeBuilds: 1}, Purpose: "interop", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || status.RequestID == nil {
		t.Fatalf("Go acquire: %+v %v", status, err)
	}
	ids, err := broker.ReanchorTaskClaims(task, uint32(os.Getpid()))
	if err != nil || len(ids) != 1 || ids[0] != *status.RequestID {
		t.Fatalf("reanchor: %v %v", ids, err)
	}
	rust := oracle.call(t, task, map[string]any{"action": "lease_status", "id": ids[0]})
	var decoded struct {
		Reservations []struct {
			ID       string  `json:"id"`
			OwnerPID *uint32 `json:"owner_pid"`
		} `json:"reservations"`
	}
	if err = json.Unmarshal(rust.raw, &decoded); err != nil {
		t.Fatal(err)
	}
	if len(decoded.Reservations) != 1 || decoded.Reservations[0].ID != ids[0] || decoded.Reservations[0].OwnerPID == nil || *decoded.Reservations[0].OwnerPID != uint32(os.Getpid()) {
		t.Fatalf("Rust did not observe anchored owner: %s", rust.raw)
	}
	if err = broker.CancelPrepared(task, ids[0]); err != nil {
		t.Fatal(err)
	}
}
