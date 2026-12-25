//go:build unix

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestQueuedDispatchTransitionMatchesRustAndRollsBack(t *testing.T) {
	fixture, err := os.ReadFile("../../testdata/boss_queue_order.json")
	if err != nil {
		t.Fatal(err)
	}
	var input struct {
		Employees json.RawMessage `json:"employees"`
		Dispatch  struct {
			Session     string `json:"session"`
			Generation  uint64 `json:"generation"`
			Reservation string `json:"reservation"`
		} `json:"dispatch"`
		Retained struct {
			Session     string `json:"session"`
			Generation  uint64 `json:"generation"`
			Reservation string `json:"reservation"`
		} `json:"retainedReservation"`
	}
	if err = json.Unmarshal(fixture, &input); err != nil || input.Dispatch.Session == "" {
		t.Fatalf("invalid queue fixture: %v", err)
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
	if _, err = SaveSnapshot(ctx, db, nil, []byte(fmt.Sprintf(`{"revision":11,"employees":%s}`, input.Employees))); err != nil {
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
	check := func(wantState string, wantRevision, wantStorage int64, wantReservation string, queued bool) {
		t.Helper()
		raw, storageRevision, err := ReadSnapshot(ctx, db)
		if err != nil || storageRevision != wantStorage {
			t.Fatalf("storage revision %d, want %d: %v", storageRevision, wantStorage, err)
		}
		var state struct {
			Revision  int64 `json:"revision"`
			Employees []struct {
				Session             string  `json:"sessionId"`
				State               string  `json:"state"`
				Expired             bool    `json:"expired"`
				WorkspaceTransition bool    `json:"workspaceTransition"`
				QueuedAt            *uint64 `json:"queuedAt"`
				Ticket              struct {
					Reservation string            `json:"reservation"`
					BlockedBy   []json.RawMessage `json:"blockedBy"`
				} `json:"ticket"`
			} `json:"employees"`
		}
		if err = json.Unmarshal(raw, &state); err != nil || state.Revision != wantRevision {
			t.Fatalf("Boss revision %d, want %d: %v", state.Revision, wantRevision, err)
		}
		for _, employee := range state.Employees {
			if employee.Session != input.Dispatch.Session {
				continue
			}
			if employee.State != wantState || employee.Expired || employee.Ticket.Reservation != wantReservation || (employee.QueuedAt != nil) != queued || employee.WorkspaceTransition != queued || (len(employee.Ticket.BlockedBy) > 0) != queued {
				t.Fatalf("unexpected dispatch state: %+v", employee)
			}
			return
		}
		t.Fatal("employee disappeared")
	}
	validate := func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return nil }
	for _, tc := range []struct {
		name       string
		generation uint64
		validation func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error
		wantErr    bool
	}{
		{"stale generation", input.Dispatch.Generation + 1, validate, false},
		{"plan denied", input.Dispatch.Generation, func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return errors.New("denied") }, true},
		{"validation wrote schema", input.Dispatch.Generation, func(ctx context.Context, conn *sql.Conn, _ json.RawMessage, _ json.RawMessage) error {
			_, err := conn.ExecContext(ctx, `CREATE TABLE unexpected_dispatch_effect(value TEXT)`)
			return err
		}, true},
		{"validation wrote data", input.Dispatch.Generation, func(ctx context.Context, conn *sql.Conn, _ json.RawMessage, _ json.RawMessage) error {
			_, err := conn.ExecContext(ctx, `UPDATE boss_coordinator SET data=data WHERE id=1`)
			return err
		}, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
				t.Fatal(err)
			}
			marked, err := lease.MarkQueuedDispatchingInTransaction(ctx, conn, input.Dispatch.Session, tc.generation, &input.Dispatch.Reservation, false, tc.validation)
			if marked || (err != nil) != tc.wantErr {
				t.Fatalf("unexpected transition: %v, %v", marked, err)
			}
			if _, err := conn.ExecContext(ctx, `ROLLBACK`); err != nil {
				t.Fatal(err)
			}
			check("queued", 11, 1, "30000000-0000-4000-8000-000000000001", true)
		})
	}
	for _, commit := range []bool{false, true} {
		if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			t.Fatal(err)
		}
		marked, err := lease.MarkQueuedDispatchingInTransaction(ctx, conn, input.Dispatch.Session, input.Dispatch.Generation, &input.Dispatch.Reservation, false, validate)
		if err != nil || !marked {
			t.Fatalf("dispatch transition: %v, %v", marked, err)
		}
		command := `ROLLBACK`
		if commit {
			command = `COMMIT`
		}
		if _, err = conn.ExecContext(ctx, command); err != nil {
			t.Fatal(err)
		}
		if commit {
			check("dispatching", 12, 2, input.Dispatch.Reservation, false)
		} else {
			check("queued", 11, 1, "30000000-0000-4000-8000-000000000001", true)
		}
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	called := false
	marked, err := lease.MarkQueuedDispatchingInTransaction(ctx, conn, input.Dispatch.Session, input.Dispatch.Generation, &input.Dispatch.Reservation, false, func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error {
		called = true
		return nil
	})
	if err != nil || marked || called {
		t.Fatalf("already dispatching generation was accepted: marked=%v callback=%v, %v", marked, called, err)
	}
	if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	marked, err = lease.MarkQueuedDispatchingInTransaction(ctx, conn, input.Retained.Session, input.Retained.Generation, nil, false, validate)
	if err != nil || !marked {
		t.Fatalf("dispatch with existing reservation: %v, %v", marked, err)
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	raw, storageRevision, err := ReadSnapshot(ctx, db)
	if err != nil || storageRevision != 3 {
		t.Fatalf("retained reservation storage revision: %d, %v", storageRevision, err)
	}
	state, err := continuityObject(raw)
	if err != nil {
		t.Fatal(err)
	}
	employees, err := continuityArray(state, "employees")
	if err != nil {
		t.Fatal(err)
	}
	var retained bool
	for _, rawEmployee := range employees {
		employee, err := continuityObject(rawEmployee)
		if err != nil {
			t.Fatal(err)
		}
		id, err := continuityUUID(employee, "sessionId")
		if err != nil {
			t.Fatal(err)
		}
		if id != input.Retained.Session {
			continue
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			t.Fatal(err)
		}
		reservation, err := continuityRequired[string](ticket, "reservation")
		if err != nil || reservation != input.Retained.Reservation {
			t.Fatalf("existing reservation was not retained: %q, %v", reservation, err)
		}
		retained = true
	}
	if !retained {
		t.Fatal("employee with retained reservation disappeared")
	}

	// A workspace transition can land between admission and launch confirmation.
	for i, rawEmployee := range employees {
		employee, err := continuityObject(rawEmployee)
		if err != nil {
			t.Fatal(err)
		}
		id, err := continuityUUID(employee, "sessionId")
		if err != nil {
			t.Fatal(err)
		}
		if id == input.Dispatch.Session {
			employee["workspaceTransition"] = json.RawMessage(`true`)
			employees[i], err = json.Marshal(employee)
			if err != nil {
				t.Fatal(err)
			}
		}
	}
	state["employees"], err = json.Marshal(employees)
	if err != nil {
		t.Fatal(err)
	}
	state["revision"] = json.RawMessage(`14`)
	raw, err = json.Marshal(state)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = SaveSnapshot(ctx, db, &storageRevision, raw); err != nil {
		t.Fatal(err)
	}
	checkWorking := func(wantState string, wantBossRevision, wantStorageRevision int64) {
		t.Helper()
		raw, rev, err := ReadSnapshot(ctx, db)
		if err != nil || rev != wantStorageRevision {
			t.Fatalf("storage revision %d: %v", rev, err)
		}
		var snapshot struct {
			Revision  int64 `json:"revision"`
			Employees []struct {
				Session   string `json:"sessionId"`
				State     string `json:"state"`
				Workspace bool   `json:"workspaceTransition"`
				Ticket    struct {
					Reservation string `json:"reservation"`
				} `json:"ticket"`
			} `json:"employees"`
		}
		if err = json.Unmarshal(raw, &snapshot); err != nil || snapshot.Revision != wantBossRevision {
			t.Fatalf("Boss revision %d: %v", snapshot.Revision, err)
		}
		for _, employee := range snapshot.Employees {
			if employee.Session == input.Dispatch.Session {
				if employee.State != wantState || !employee.Workspace || employee.Ticket.Reservation != input.Dispatch.Reservation {
					t.Fatalf("unexpected working transition: %+v", employee)
				}
				return
			}
		}
		t.Fatal("employee disappeared")
	}
	for _, tc := range []struct {
		generation         uint64
		commit, wantMarked bool
	}{
		{input.Dispatch.Generation + 1, true, false},
		{input.Dispatch.Generation, false, true},
		{input.Dispatch.Generation, true, true},
		{input.Dispatch.Generation, true, false},
	} {
		if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			t.Fatal(err)
		}
		marked, err := lease.MarkDispatchingWorkingInTransaction(ctx, conn, input.Dispatch.Session, tc.generation, validate)
		if err != nil || marked != tc.wantMarked {
			t.Fatalf("working transition: %v, %v", marked, err)
		}
		command := `ROLLBACK`
		if tc.commit {
			command = `COMMIT`
		}
		if _, err = conn.ExecContext(ctx, command); err != nil {
			t.Fatal(err)
		}
		if tc.generation != input.Dispatch.Generation || !tc.commit {
			checkWorking("dispatching", 14, 4)
		} else {
			checkWorking("working", 15, 5)
		}
	}

	// The real transaction must enforce plan authority after caller validation.
	planFixture, err := os.ReadFile("../../testdata/boss_plan_binding.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Name     string                     `json:"name"`
		State    map[string]json.RawMessage `json:"state"`
		Employee json.RawMessage            `json:"employee"`
	}
	if err := json.Unmarshal(planFixture, &cases); err != nil {
		t.Fatal(err)
	}
	var closed *struct {
		Name     string                     `json:"name"`
		State    map[string]json.RawMessage `json:"state"`
		Employee json.RawMessage            `json:"employee"`
	}
	for i := range cases {
		if cases[i].Name == "closed plan" {
			closed = &cases[i]
			break
		}
	}
	if closed == nil {
		t.Fatal("closed plan fixture missing")
	}
	var selected struct {
		Session string `json:"sessionId"`
		Ticket  struct {
			Generation uint64 `json:"generation"`
		} `json:"ticket"`
	}
	if err := json.Unmarshal(closed.Employee, &selected); err != nil {
		t.Fatal(err)
	}
	closed.State["revision"] = json.RawMessage(`20`)
	closed.State["employees"], err = json.Marshal([]json.RawMessage{closed.Employee})
	if err != nil {
		t.Fatal(err)
	}
	raw, err = json.Marshal(closed.State)
	if err != nil {
		t.Fatal(err)
	}
	storageRevision = 5
	if _, err = SaveSnapshot(ctx, db, &storageRevision, raw); err != nil {
		t.Fatal(err)
	}
	for _, revival := range []bool{false, true} {
		if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			t.Fatal(err)
		}
		marked, err := lease.MarkQueuedDispatchingInTransaction(ctx, conn, selected.Session, selected.Ticket.Generation, nil, revival, validate)
		if revival {
			if err != nil || !marked {
				t.Fatalf("revival rejected: %v, %v", marked, err)
			}
		} else {
			var failure *PlanBindingError
			if marked || !errors.As(err, &failure) || failure.Kind != "lifecycle" {
				t.Fatalf("closed plan accepted: %v, %v", marked, err)
			}
		}
		if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
			t.Fatal(err)
		}
	}
	readinessFixture, err := os.ReadFile("../../testdata/boss_assignment_ready.json")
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
	if err := json.Unmarshal(readinessFixture, &readiness); err != nil {
		t.Fatal(err)
	}
	var waiting *struct {
		Name     string                     `json:"name"`
		Employee map[string]json.RawMessage `json:"employee"`
		Outcomes json.RawMessage            `json:"outcomes"`
	}
	for i := range readiness.Cases {
		if readiness.Cases[i].Name == "missing prerequisite" {
			waiting = &readiness.Cases[i]
			break
		}
	}
	if waiting == nil {
		t.Fatal("missing prerequisite fixture not found")
	}
	for key, value := range waiting.Employee {
		readiness.Template[key] = value
	}
	pending, err := json.Marshal(readiness.Template)
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(pending, &selected); err != nil {
		t.Fatal(err)
	}
	pendingState, err := json.Marshal(map[string]any{"revision": 21, "employees": []json.RawMessage{pending}, "outcomes": waiting.Outcomes})
	if err != nil {
		t.Fatal(err)
	}
	storageRevision = 6
	if _, err = SaveSnapshot(ctx, db, &storageRevision, pendingState); err != nil {
		t.Fatal(err)
	}
	for _, revival := range []bool{false, true} {
		if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			t.Fatal(err)
		}
		marked, err := lease.MarkQueuedDispatchingInTransaction(ctx, conn, selected.Session, selected.Ticket.Generation, nil, revival, validate)
		if revival {
			if err != nil || !marked {
				t.Fatalf("prerequisite revival rejected: %v, %v", marked, err)
			}
		} else {
			var wait *AssignmentWaitError
			if marked || !errors.As(err, &wait) || wait.Finisher {
				t.Fatalf("unmet prerequisite accepted: %v, %v", marked, err)
			}
		}
		if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
			t.Fatal(err)
		}
	}

}
