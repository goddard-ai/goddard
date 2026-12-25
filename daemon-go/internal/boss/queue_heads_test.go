//go:build unix

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestQueuedHeadsMatchRustAndObserveTransaction(t *testing.T) {
	fixture, err := os.ReadFile("../../testdata/boss_queue_order.json")
	if err != nil {
		t.Fatal(err)
	}
	var input struct {
		Employees json.RawMessage    `json:"employees"`
		Expected  []string           `json:"expected"`
		Positions map[string]*uint64 `json:"positions"`
	}
	if err = json.Unmarshal(fixture, &input); err != nil || len(input.Expected) == 0 {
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
	state := fmt.Sprintf(`{"revision":1,"employees":%s}`, input.Employees)
	if _, err = SaveSnapshot(ctx, db, nil, []byte(state)); err != nil {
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
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	heads, err := lease.QueuedHeadsInTransaction(ctx, conn)
	if err != nil {
		t.Fatal(err)
	}
	ids := make([]string, 0, len(heads))
	for _, head := range heads {
		ids = append(ids, head.SessionID)
	}
	if !reflect.DeepEqual(ids, input.Expected) {
		t.Fatalf("queue order %v, want %v", ids, input.Expected)
	}
	if heads[6].HasTicket || heads[6].Sequence != 0 {
		t.Fatal("ticketless queued record did not retain Rust ordering")
	}
	for session, expected := range input.Positions {
		position, err := lease.QueuePositionInTransaction(ctx, conn, session)
		if err != nil || (position == nil) != (expected == nil) || (position != nil && *position != *expected) {
			t.Fatalf("queue position for %s: %v, want %v: %v", session, position, expected, err)
		}
	}
	if _, err = conn.ExecContext(ctx, `UPDATE boss_records SET data=json_set(data,'$.cancelled',json('true')) WHERE collection='employees' AND json_extract(data,'$.sessionId')=?`, input.Expected[0]); err != nil {
		t.Fatal(err)
	}
	cancelled, err := lease.QueuedHeadsInTransaction(ctx, conn)
	if err != nil || len(cancelled) != len(heads)-1 || cancelled[0].SessionID != input.Expected[1] {
		t.Fatalf("cancelled head still reserves its queue position: %+v, %v", cancelled, err)
	}
	position, err := lease.QueuePositionInTransaction(ctx, conn, input.Expected[0])
	if err != nil || position != nil {
		t.Fatalf("cancelled session still has queue position %v: %v", position, err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE boss_records SET data=json_set(data,'$.state','working') WHERE collection='employees' AND json_extract(data,'$.sessionId')=?`, input.Expected[0]); err != nil {
		t.Fatal(err)
	}
	updated, err := lease.QueuedHeadsInTransaction(ctx, conn)
	if err != nil || len(updated) != len(heads)-1 || updated[0].SessionID != input.Expected[1] {
		t.Fatalf("queue did not observe same-transaction lifecycle change: %+v, %v", updated, err)
	}
}

func TestQueuedHeadsRejectMalformedOrderingFields(t *testing.T) {
	const id = `"10000000-0000-4000-8000-000000000001"`
	for _, fields := range []string{
		`"state":"queued","ticket":{"sequence":-1,"generation":1}`,
		`"state":"queued","ticket":{"sequence":1,"generation":1,"priority":1.5}`,
		`"state":"queued","ticket":{"sequence":1,"generation":1,"forceStart":null}`,
		`"state":"queued","ticket":{"sequence":1,"generation":-1}`,
		`"state":"queued","expired":null`,
	} {
		raw := json.RawMessage(`{"employees":[{"sessionId":` + id + `,"supervisorId":` + id + `,` + fields + `}]}`)
		if _, err := QueuedEmployeeCandidates(raw); err == nil {
			t.Fatalf("accepted malformed ordering fields: %s", fields)
		}
	}
}
