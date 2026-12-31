//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestEnqueueEmployeeCommitsTicketAndShellTogether(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_synchronous=FULL")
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
	if _, err = db.Exec(`CREATE TABLE shells(session_id TEXT PRIMARY KEY)`); err != nil {
		t.Fatal(err)
	}
	const session = "20000000-0000-4000-8000-000000000001"
	const supervisor = "20000000-0000-4000-8000-000000000002"
	const outcome = "20000000-0000-4000-8000-000000000003"
	state := json.RawMessage(`{"revision":1,"nextSequence":8,"identity":{"id":"` + supervisor + `","name":"Boss"},"employees":[],"outcomes":[]}`)
	if _, err = SaveSnapshot(ctx, db, nil, state); err != nil {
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
	employee := json.RawMessage(`{"sessionId":"` + session + `","supervisorId":"` + supervisor + `","identity":{"id":"` + session + `","name":"Worker"},"jobTitle":"Work","assignment":{"outcomeId":"` + outcome + `","finishesOutcome":true}}`)
	ticket := json.RawMessage(`{"generation":1,"provider":"codex","model":"fixture","project":"/tmp","prompt":"Start","groupId":"group","outcomeId":"` + outcome + `"}`)
	newOutcome := &NewSummonOutcome{ID: outcome, Outcome: "verified work", SuccessCriteria: "a committed result"}
	cursor := uint64(2)
	updates := SummonUpdates{Outcome: newOutcome, NameCursor: &cursor}
	validate := func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return nil }
	shell := func(ctx context.Context, conn *sql.Conn) error {
		_, err := conn.ExecContext(ctx, `INSERT INTO shells VALUES (?)`, session)
		return err
	}
	rejected := errors.New("shell write failed")
	if _, err = lease.EnqueueEmployee(ctx, conn, employee, ticket, updates, func(ctx context.Context, conn *sql.Conn) error {
		if err := shell(ctx, conn); err != nil {
			return err
		}
		return rejected
	}, validate); !errors.Is(err, rejected) {
		t.Fatalf("failed shell write: %v", err)
	}
	var count int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM shells`).Scan(&count); err != nil || count != 0 {
		t.Fatalf("shell survived rollback: %d %v", count, err)
	}
	storedBefore, _, err := ReadSnapshot(ctx, db)
	if err != nil || strings.Contains(string(storedBefore), outcome) || strings.Contains(string(storedBefore), `"nameCursor":2`) {
		t.Fatalf("failed shell write left an outcome: %v", err)
	}
	record, err := lease.EnqueueEmployee(ctx, conn, employee, ticket, updates, shell, validate)
	if err != nil || !strings.Contains(string(record), `"sequence":9`) || !strings.Contains(string(record), `"state":"queued"`) {
		t.Fatalf("enqueued record=%s err=%v", record, err)
	}
	stored, _, err := ReadSnapshot(ctx, db)
	if err != nil || !strings.Contains(string(stored), `"nameCursor":2`) || !strings.Contains(string(stored), `"finishingAssignment":"`+session+`"`) || !strings.Contains(string(stored), `"members":[{"sessionId":"`+session+`"}]`) {
		t.Fatalf("assignment or wave missing: %s %v", stored, err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM shells`).Scan(&count); err != nil || count != 1 {
		t.Fatalf("committed shell count: %d %v", count, err)
	}
}

func TestAssignmentAdmissionChecksFinisherAndPrerequisite(t *testing.T) {
	const dependent = "20000000-0000-4000-8000-000000000001"
	const parent = "20000000-0000-4000-8000-000000000002"
	records := func(status string, cancelled bool, outcome string) map[string]json.RawMessage {
		t.Helper()
		var state map[string]json.RawMessage
		data, err := json.Marshal(map[string]any{"employees": []any{map[string]any{
			"sessionId": dependent, "state": status, "cancelled": cancelled, "assignment": map[string]string{"outcomeId": outcome},
		}}})
		if err != nil || json.Unmarshal(data, &state) != nil {
			t.Fatal("invalid test roster")
		}
		return state
	}
	outcome := map[string]json.RawMessage{"finishingAssignment": json.RawMessage(`"` + dependent + `"`)}
	dependencies := []json.RawMessage{json.RawMessage(`"` + dependent + `"`)}
	if err := validateAssignmentAdmission(records("working", false, parent), outcome, parent, false, nil); err == nil {
		t.Fatal("new work admitted during a live finishing assignment")
	}
	if err := validateAssignmentAdmission(records("expired", false, parent), outcome, parent, true, dependencies); err != nil {
		t.Fatalf("expired finisher prevented replacement or sibling dependency: %v", err)
	}
	if err := validateAssignmentAdmission(records("expired", true, parent), outcome, parent, true, dependencies); err == nil {
		t.Fatal("cancelled prerequisite was accepted")
	}
	if err := validateAssignmentAdmission(records("expired", false, dependent), outcome, parent, true, dependencies); err == nil {
		t.Fatal("foreign prerequisite was accepted")
	}
	state := records("expired", false, parent)
	state["chains"] = json.RawMessage(`[{"finisherReserved":true,"request":{"outcomeId":"` + parent + `"}}]`)
	if err := validateAssignmentAdmission(state, outcome, parent, true, dependencies); err == nil {
		t.Fatal("summon took a chain-reserved finishing assignment")
	}
}
