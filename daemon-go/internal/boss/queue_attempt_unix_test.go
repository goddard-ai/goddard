//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"syscall"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestQueuedAdmissionAttemptCoordinatesBrokerAndBoss(t *testing.T) {
	fixture, err := os.ReadFile("../../testdata/boss_queue_admission.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Identity string          `json:"identity"`
		Employee json.RawMessage `json:"employee"`
	}
	if err := json.Unmarshal(fixture, &cases); err != nil || len(cases) == 0 {
		t.Fatalf("invalid fixture: %v", err)
	}
	var employee struct {
		Session string `json:"sessionId"`
		Ticket  struct {
			Generation uint64 `json:"generation"`
		} `json:"ticket"`
	}
	if err := json.Unmarshal(cases[0].Employee, &employee); err != nil {
		t.Fatal(err)
	}
	schema, err := os.ReadFile("../../../db/migrations/0033_clever_nitro.sql")
	if err != nil {
		t.Fatal(err)
	}
	chainFixture, err := os.ReadFile("../../testdata/boss_chain_binding.json")
	if err != nil {
		t.Fatal(err)
	}
	var chainCases []struct {
		Name   string          `json:"name"`
		Chains json.RawMessage `json:"chains"`
	}
	if err = json.Unmarshal(chainFixture, &chainCases); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		name                                     string
		chainCase                                string
		limit                                    uint32
		rejectAt                                 int
		failWrite                                bool
		wantBlocked, wantDispatch, wantUncertain bool
	}{
		{"grant", "", 1, 0, false, false, true, false},
		{"model hold", "", 0, 0, false, true, false, false},
		{"preflight denied", "", 1, 1, false, false, false, false},
		{"revalidation denied", "", 1, 2, false, false, false, true},
		{"durable update fails", "", 1, 0, true, false, false, true},
		{"queued chain", "current queued", 1, 0, false, false, true, false},
		{"queued chain no evidence", "current queued", 1, 0, false, false, true, false},
		{"queued chain invalid evidence", "current queued", 1, 0, false, false, true, false},
		{"closed parent chain", "current queued", 1, 0, false, false, true, true},
		{"stale chain", "older attempt stale", 1, 0, false, false, false, false},
		{"paused chain", "paused current", 1, 0, false, false, false, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx := context.Background()
			root := t.TempDir()
			owner, err := storage.OpenDataDirectoryOwner(root, nil)
			if err != nil {
				t.Fatal(err)
			}
			defer owner.Close()
			db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
			if err != nil {
				t.Fatal(err)
			}
			defer db.Close()
			if _, err = db.Exec(string(schema)); err != nil {
				t.Fatal(err)
			}
			state, err := json.Marshal(map[string]any{
				"revision": 1, "identity": map[string]string{"id": cases[0].Identity}, "employees": []json.RawMessage{cases[0].Employee},
				"resourcePolicy": map[string]any{"modelLimits": []any{map[string]any{"provider": "codex", "model": "fixture", "liveLimit": tc.limit, "hardCap": tc.limit}}, "host": map[string]uint32{"resident_devices": 1, "native_builds": 1, "desktop_input": 1}},
			})
			if err != nil {
				t.Fatal(err)
			}
			if tc.chainCase != "" {
				fields, err := continuityObject(state)
				if err != nil {
					t.Fatal(err)
				}
				found := false
				for _, entry := range chainCases {
					if entry.Name == tc.chainCase {
						fields["chains"] = entry.Chains
						found = true
						break
					}
				}
				if !found {
					t.Fatal("chain fixture missing")
				}
				fields["outcomes"] = json.RawMessage(`[{"id":"10000000-0000-4000-8000-000000000005","outcome":"goal","createdAt":1,"state":"open"}]`)
				if tc.name == "closed parent chain" {
					fields["outcomes"] = json.RawMessage(`[{"id":"10000000-0000-4000-8000-000000000005","outcome":"goal","createdAt":1,"state":"completed"}]`)
				}
				state, err = json.Marshal(fields)
				if err != nil {
					t.Fatal(err)
				}
			}
			if _, err = SaveSnapshot(ctx, db, nil, state); err != nil {
				t.Fatal(err)
			}
			if tc.failWrite {
				if _, err = db.Exec(`CREATE TRIGGER fail_queued_dispatch BEFORE UPDATE ON boss_coordinator BEGIN SELECT RAISE(ABORT, 'fixture failure'); END`); err != nil {
					t.Fatal(err)
				}
			}
			gate, err := NewPromptAuthorityGate(owner)
			if err != nil {
				t.Fatal(err)
			}
			lease, err := gate.TryObserve()
			if err != nil {
				t.Fatal(err)
			}
			defer lease.Close()
			conn, err := db.Conn(ctx)
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			if _, err = conn.ExecContext(ctx, `PRAGMA synchronous=FULL`); err != nil {
				t.Fatal(err)
			}
			brokerRoot := filepath.Join(root, "broker")
			broker, err := resourcebroker.New(brokerRoot)
			if err != nil {
				t.Fatal(err)
			}
			calls := 0
			validate := func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error {
				calls++
				if calls == tc.rejectAt {
					return errors.New("authority changed")
				}
				return nil
			}
			result, err := lease.AttemptQueuedAdmission(ctx, conn, broker, employee.Session, employee.Ticket.Generation, false, validate)
			attemptErr := err
			wantErr := tc.rejectAt != 0 || tc.failWrite || tc.name == "closed parent chain" || (tc.chainCase != "" && !tc.wantDispatch)
			if (err != nil) != wantErr || result.Blocked != tc.wantBlocked || result.Dispatching != tc.wantDispatch || result.ClaimNeedsReconciliation != tc.wantUncertain {
				t.Fatalf("result=%+v err=%v", result, err)
			}
			raw, revision, err := ReadSnapshot(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			var snapshot struct {
				Revision  uint64 `json:"revision"`
				Employees []struct {
					State  string `json:"state"`
					Ticket struct {
						Reservation string `json:"reservation"`
						BlockedBy   []struct {
							Kind string `json:"kind"`
						} `json:"blockedBy"`
					} `json:"ticket"`
				} `json:"employees"`
			}
			if err = json.Unmarshal(raw, &snapshot); err != nil || len(snapshot.Employees) != 1 {
				t.Fatalf("snapshot: %v", err)
			}
			wantRevision := int64(1)
			wantState := "queued"
			if tc.wantBlocked || tc.wantDispatch {
				wantRevision = 2
			}
			if tc.wantDispatch {
				wantState = "dispatching"
			}
			if tc.wantDispatch && tc.chainCase != "" {
				wantRevision = 3
			}
			if revision != wantRevision || snapshot.Revision != uint64(wantRevision) || snapshot.Employees[0].State != wantState {
				t.Fatalf("unexpected snapshot: revision=%d state=%+v", revision, snapshot)
			}
			if tc.wantBlocked && (len(snapshot.Employees[0].Ticket.BlockedBy) != 1 || snapshot.Employees[0].Ticket.BlockedBy[0].Kind != "modelLimit") {
				t.Fatalf("wrong blocker: %+v", snapshot.Employees[0].Ticket)
			}
			if tc.chainCase != "" {
				if result.ChainStarting != (tc.wantDispatch && tc.name != "closed parent chain") {
					t.Fatalf("chain starting=%v", result.ChainStarting)
				}
				if result.Chain == nil {
					t.Fatal("chain binding not returned")
				}
				if tc.name == "closed parent chain" && !errors.Is(attemptErr, ErrChainParentUnavailable) {
					t.Fatalf("wrong parent error: %v", attemptErr)
				}
				if !tc.wantDispatch && !errors.Is(attemptErr, ErrChainDispatchStopped) {
					t.Fatalf("wrong chain error: %v", attemptErr)
				}
			}
			if tc.wantDispatch && snapshot.Employees[0].Ticket.Reservation != result.Request.Reservation {
				t.Fatal("reservation was not recorded")
			}
			if tc.rejectAt == 1 {
				if _, err := os.Stat(filepath.Join(brokerRoot, "state.json")); !errors.Is(err, os.ErrNotExist) {
					t.Fatalf("preflight reached broker: %v", err)
				}
			}
			if tc.wantDispatch || tc.wantUncertain {
				status, err := broker.Operate(employee.Session, "", resourcebroker.Operation{Action: "status"})
				if err != nil {
					t.Fatal(err)
				}
				verified, err := resourcebroker.VerifyAdmissionStatus(status, employee.Session, result.Request.Reservation, result.Request.Operation.Resources, result.Request.Operation.Claim)
				if err != nil || !verified {
					t.Fatalf("claim not retained for recovery: %v %v", verified, err)
				}
			}
			if tc.name == "grant" || tc.name == "queued chain" || tc.name == "queued chain no evidence" || tc.name == "queued chain invalid evidence" {
				if tc.name == "grant" {
					stale, err := lease.ConfirmQueuedLaunch(ctx, conn, employee.Session, employee.Ticket.Generation+1, nil, nil, validate)
					if err != nil || !stale.TeardownRequired || stale.Working || stale.NeedsReconciliation {
						t.Fatalf("stale launch: %+v %v", stale, err)
					}
				}
				var evidence *ChainWorkspaceEvidence
				if tc.name == "queued chain" {
					evidence = &ChainWorkspaceEvidence{Revision: "observed-revision", Workspace: "/actual/workspace"}
				}
				if tc.name == "queued chain invalid evidence" {
					evidence = &ChainWorkspaceEvidence{Revision: "", Workspace: "/actual/workspace"}
				}
				confirmed, err := lease.ConfirmQueuedLaunch(ctx, conn, employee.Session, employee.Ticket.Generation, result.Chain, evidence, validate)
				invalidEvidence := tc.name == "queued chain invalid evidence"
				if (err != nil) != invalidEvidence || !confirmed.Working || confirmed.NeedsReconciliation != invalidEvidence || confirmed.TeardownRequired || confirmed.ChainObserved != (tc.name == "queued chain") || confirmed.ChainObservationPending != (tc.name == "queued chain no evidence") {
					t.Fatalf("launch confirmation: %+v %v", confirmed, err)
				}
				after, rev, err := ReadSnapshot(ctx, db)
				if err != nil {
					t.Fatal(err)
				}
				expectedRev := revision + 1
				if evidence != nil && !invalidEvidence {
					expectedRev++
				}
				if rev != expectedRev {
					t.Fatalf("confirmed revision %d, want %d", rev, expectedRev)
				}
				var confirmedState struct {
					Employees []struct {
						State string `json:"state"`
					} `json:"employees"`
				}
				if err = json.Unmarshal(after, &confirmedState); err != nil || len(confirmedState.Employees) != 1 || confirmedState.Employees[0].State != "working" {
					t.Fatalf("confirmed state: %s %v", after, err)
				}
				if evidence != nil && !invalidEvidence {
					current, err := FindChainBinding(after, employee.Session)
					if err != nil || current == nil || current.ChainStatus != "working" || current.StepStatus != "working" {
						t.Fatalf("chain working: %+v %v", current, err)
					}
				}
			}
			if tc.wantBlocked {
				repeat, err := lease.AttemptQueuedAdmission(ctx, conn, broker, employee.Session, employee.Ticket.Generation, false, validate)
				if err != nil || !repeat.Blocked || repeat.BlockersChanged {
					t.Fatalf("duplicate hold: %+v %v", repeat, err)
				}
				_, again, err := ReadSnapshot(ctx, db)
				if err != nil || again != revision {
					t.Fatalf("duplicate hold rewrote state: %d %v", again, err)
				}
			}
		})
	}
}

func TestQueuedAdmissionAttemptRejectsChangedStateAfterBrokerWait(t *testing.T) {
	t.Run("employee", func(t *testing.T) { testQueuedAdmissionChangedState(t, false) })
	t.Run("chain paused", func(t *testing.T) { testQueuedAdmissionChangedState(t, true) })
}

func testQueuedAdmissionChangedState(t *testing.T, mutateChain bool) {
	fixture, err := os.ReadFile("../../testdata/boss_queue_admission.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Identity string          `json:"identity"`
		Employee json.RawMessage `json:"employee"`
	}
	if err = json.Unmarshal(fixture, &cases); err != nil || len(cases) == 0 {
		t.Fatalf("fixture: %v", err)
	}
	var employee struct {
		Session string `json:"sessionId"`
		Ticket  struct {
			Generation uint64 `json:"generation"`
		} `json:"ticket"`
	}
	if err = json.Unmarshal(cases[0].Employee, &employee); err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	root := t.TempDir()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	schema, err := os.ReadFile("../../../db/migrations/0033_clever_nitro.sql")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(string(schema)); err != nil {
		t.Fatal(err)
	}
	initial, err := json.Marshal(map[string]any{"revision": 1, "identity": map[string]string{"id": cases[0].Identity}, "employees": []json.RawMessage{cases[0].Employee}, "resourcePolicy": map[string]any{"host": map[string]uint32{"resident_devices": 1, "native_builds": 1, "desktop_input": 1}}})
	if err != nil {
		t.Fatal(err)
	}
	if mutateChain {
		fixture, err := os.ReadFile("../../testdata/boss_chain_binding.json")
		if err != nil {
			t.Fatal(err)
		}
		var chainCases []struct {
			Name   string          `json:"name"`
			Chains json.RawMessage `json:"chains"`
		}
		if err = json.Unmarshal(fixture, &chainCases); err != nil {
			t.Fatal(err)
		}
		fields, err := continuityObject(initial)
		if err != nil {
			t.Fatal(err)
		}
		found := false
		for _, entry := range chainCases {
			if entry.Name == "current queued" {
				fields["chains"] = entry.Chains
				found = true
				break
			}
		}
		if !found {
			t.Fatal("queued chain fixture missing")
		}
		initial, err = json.Marshal(fields)
		if err != nil {
			t.Fatal(err)
		}
	}
	if _, err = SaveSnapshot(ctx, db, nil, initial); err != nil {
		t.Fatal(err)
	}
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	lease, err := gate.TryObserve()
	if err != nil {
		t.Fatal(err)
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `PRAGMA synchronous=FULL`); err != nil {
		t.Fatal(err)
	}
	brokerRoot := filepath.Join(root, "broker")
	if err = os.Mkdir(brokerRoot, 0700); err != nil {
		t.Fatal(err)
	}
	lock, err := os.OpenFile(filepath.Join(brokerRoot, "authority.lock"), os.O_CREATE|os.O_RDWR, 0700)
	if err != nil {
		t.Fatal(err)
	}
	defer lock.Close()
	if err = syscall.Flock(int(lock.Fd()), syscall.LOCK_EX); err != nil {
		t.Fatal(err)
	}
	broker, err := resourcebroker.New(brokerRoot)
	if err != nil {
		t.Fatal(err)
	}
	preflight := make(chan struct{}, 1)
	type outcome struct {
		result QueueAdmissionAttempt
		err    error
	}
	done := make(chan outcome, 1)
	go func() {
		result, err := lease.AttemptQueuedAdmission(ctx, conn, broker, employee.Session, employee.Ticket.Generation, false, func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error {
			select {
			case preflight <- struct{}{}:
			default:
			}
			return nil
		})
		done <- outcome{result, err}
	}()
	select {
	case <-preflight:
	case <-time.After(5 * time.Second):
		t.Fatal("preflight did not start")
	}
	// Simulate an uncooperative writer while the broker authority is busy.
	raw, revision, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	state, err := continuityObject(raw)
	if err != nil {
		t.Fatal(err)
	}
	if mutateChain {
		chains, err := continuityArray(state, "chains")
		if err != nil {
			t.Fatal(err)
		}
		chain, err := continuityObject(chains[0])
		if err != nil {
			t.Fatal(err)
		}
		chain["status"] = json.RawMessage(`"paused"`)
		chains[0], err = json.Marshal(chain)
		if err != nil {
			t.Fatal(err)
		}
		state["chains"], err = json.Marshal(chains)
		if err != nil {
			t.Fatal(err)
		}
	} else {
		entries, err := continuityArray(state, "employees")
		if err != nil {
			t.Fatal(err)
		}
		fields, err := continuityObject(entries[0])
		if err != nil {
			t.Fatal(err)
		}
		fields["jobTitle"] = json.RawMessage(`"changed"`)
		entries[0], err = json.Marshal(fields)
		if err != nil {
			t.Fatal(err)
		}
		state["employees"], err = json.Marshal(entries)
		if err != nil {
			t.Fatal(err)
		}
	}
	state["revision"] = json.RawMessage(`2`)
	raw, err = json.Marshal(state)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = SaveSnapshot(ctx, db, &revision, raw); err != nil {
		t.Fatal(err)
	}
	if err = syscall.Flock(int(lock.Fd()), syscall.LOCK_UN); err != nil {
		t.Fatal(err)
	}
	var finished outcome
	select {
	case finished = <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("admission did not finish")
	}
	if finished.err == nil || finished.result.Dispatching || !finished.result.ClaimNeedsReconciliation {
		t.Fatalf("changed ticket admitted: %+v %v", finished.result, finished.err)
	}
	if mutateChain && !errors.Is(finished.err, ErrChainDispatchStopped) {
		t.Fatalf("paused chain error: %v", finished.err)
	}
	status, err := broker.Operate(employee.Session, "", resourcebroker.Operation{Action: "status"})
	if err != nil {
		t.Fatal(err)
	}
	ok, err := resourcebroker.VerifyAdmissionStatus(status, employee.Session, finished.result.Request.Reservation, finished.result.Request.Operation.Resources, finished.result.Request.Operation.Claim)
	if err != nil || !ok {
		t.Fatalf("stale grant lost: %v %v", ok, err)
	}
	after, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	var snapshot struct {
		Employees []struct {
			State string `json:"state"`
		} `json:"employees"`
	}
	if err = json.Unmarshal(after, &snapshot); err != nil || len(snapshot.Employees) != 1 || snapshot.Employees[0].State != "queued" {
		t.Fatalf("changed employee was dispatched: %s %v", after, err)
	}
}

func TestQueuedAdmissionPreflightPersistsPlanAndReadinessHolds(t *testing.T) {
	plansRaw, err := os.ReadFile("../../testdata/boss_plan_binding.json")
	if err != nil {
		t.Fatal(err)
	}
	var plans []struct {
		Name     string                     `json:"name"`
		State    map[string]json.RawMessage `json:"state"`
		Employee json.RawMessage            `json:"employee"`
	}
	if err = json.Unmarshal(plansRaw, &plans); err != nil {
		t.Fatal(err)
	}
	readyRaw, err := os.ReadFile("../../testdata/boss_assignment_ready.json")
	if err != nil {
		t.Fatal(err)
	}
	var readiness struct {
		Template map[string]json.RawMessage `json:"template"`
		Cases    []struct {
			Name     string                     `json:"name"`
			Employee map[string]json.RawMessage `json:"employee"`
			Outcomes json.RawMessage            `json:"outcomes"`
		} `json:"cases"`
	}
	if err = json.Unmarshal(readyRaw, &readiness); err != nil {
		t.Fatal(err)
	}
	var states []struct {
		name, kind string
		state      map[string]json.RawMessage
		employee   json.RawMessage
	}
	for _, v := range plans {
		if v.Name == "closed plan" {
			states = append(states, struct {
				name, kind string
				state      map[string]json.RawMessage
				employee   json.RawMessage
			}{"closed plan", "plan", v.State, v.Employee})
		}
	}
	for _, v := range readiness.Cases {
		if v.Name == "missing prerequisite" {
			for k, val := range v.Employee {
				readiness.Template[k] = val
			}
			raw, err := json.Marshal(readiness.Template)
			if err != nil {
				t.Fatal(err)
			}
			states = append(states, struct {
				name, kind string
				state      map[string]json.RawMessage
				employee   json.RawMessage
			}{"missing prerequisite", "outcomeWait", map[string]json.RawMessage{"identity": json.RawMessage(`{"id":"10000000-0000-4000-8000-000000000001"}`), "outcomes": v.Outcomes}, raw})
		}
	}
	if len(states) != 2 {
		t.Fatal("preflight fixtures missing")
	}
	schema, err := os.ReadFile("../../../db/migrations/0033_clever_nitro.sql")
	if err != nil {
		t.Fatal(err)
	}
	for _, tc := range states {
		t.Run(tc.name, func(t *testing.T) {
			ctx := context.Background()
			root := t.TempDir()
			owner, err := storage.OpenDataDirectoryOwner(root, nil)
			if err != nil {
				t.Fatal(err)
			}
			defer owner.Close()
			db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
			if err != nil {
				t.Fatal(err)
			}
			defer db.Close()
			if _, err = db.Exec(string(schema)); err != nil {
				t.Fatal(err)
			}
			tc.state["revision"] = json.RawMessage(`1`)
			tc.state["employees"], err = json.Marshal([]json.RawMessage{tc.employee})
			if err != nil {
				t.Fatal(err)
			}
			initial, err := json.Marshal(tc.state)
			if err != nil {
				t.Fatal(err)
			}
			if _, err = SaveSnapshot(ctx, db, nil, initial); err != nil {
				t.Fatal(err)
			}
			var employee struct {
				Session string `json:"sessionId"`
				Ticket  struct {
					Generation uint64 `json:"generation"`
				} `json:"ticket"`
			}
			if err = json.Unmarshal(tc.employee, &employee); err != nil {
				t.Fatal(err)
			}
			gate, err := NewPromptAuthorityGate(owner)
			if err != nil {
				t.Fatal(err)
			}
			lease, err := gate.TryObserve()
			if err != nil {
				t.Fatal(err)
			}
			defer lease.Close()
			conn, err := db.Conn(ctx)
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			if _, err = conn.ExecContext(ctx, `PRAGMA synchronous=FULL`); err != nil {
				t.Fatal(err)
			}
			brokerRoot := filepath.Join(root, "broker")
			broker, err := resourcebroker.New(brokerRoot)
			if err != nil {
				t.Fatal(err)
			}
			validate := func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return nil }
			result, err := lease.AttemptQueuedAdmission(ctx, conn, broker, employee.Session, employee.Ticket.Generation, false, validate)
			if err != nil || !result.Blocked || !result.BlockersChanged || result.Dispatching || result.ClaimNeedsReconciliation {
				t.Fatalf("preflight result: %+v %v", result, err)
			}
			raw, revision, err := ReadSnapshot(ctx, db)
			if err != nil || revision != 2 {
				t.Fatalf("revision=%d %v", revision, err)
			}
			var snapshot struct {
				Employees []struct {
					Ticket struct {
						BlockedBy []struct {
							Kind string `json:"kind"`
						} `json:"blockedBy"`
					} `json:"ticket"`
				} `json:"employees"`
			}
			if err = json.Unmarshal(raw, &snapshot); err != nil || len(snapshot.Employees) != 1 || len(snapshot.Employees[0].Ticket.BlockedBy) != 1 || snapshot.Employees[0].Ticket.BlockedBy[0].Kind != tc.kind {
				t.Fatalf("wrong blocker: %s %v", raw, err)
			}
			if _, err = os.Stat(filepath.Join(brokerRoot, "state.json")); !errors.Is(err, os.ErrNotExist) {
				t.Fatalf("blocked work reached broker: %v", err)
			}
		})
	}
}
