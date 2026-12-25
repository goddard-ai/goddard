package boss

import (
	"context"
	"fmt"
	"testing"
)

func TestPromptRolesUseCurrentTransactionAndDistinguishRetiredEmployees(t *testing.T) {
	ctx := context.Background()
	db := testDB(t)
	ids := []string{
		"10000000-0000-4000-8000-000000000001",
		"10000000-0000-4000-8000-000000000002",
		"10000000-0000-4000-8000-000000000003",
		"10000000-0000-4000-8000-000000000004",
		"10000000-0000-4000-8000-000000000005",
		"10000000-0000-4000-8000-000000000006",
	}
	raw := fmt.Sprintf(`{"sessionId":%q,"counsel":{"sessionId":%q,"recommendations":[]},"planning":[{"sessionId":%q}],"employees":[{"sessionId":%q}],"retiredEmployees":[{"sessionId":%q}]}`, ids[0], ids[1], ids[2], ids[3], ids[4])
	if _, err := SaveSnapshot(ctx, db, nil, []byte(raw)); err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	defer conn.ExecContext(ctx, `ROLLBACK`)
	want := []PromptRole{{Boss: true}, {Counsel: true}, {Planning: true}, {Employee: true}, {RetiredEmployee: true}, {}}
	for i, id := range ids {
		got, other, err := ReadPromptRolesInTransaction(ctx, conn, id, ids[5])
		if err != nil || got != want[i] || other != (PromptRole{}) {
			t.Fatalf("role %d: %+v, %+v: %v", i, got, other, err)
		}
		if got.Managed() != (i < 4) || got.BossPrincipal() != (i == 0 || i == 2) || got.EmployeeIncludingRetired() != (i == 3 || i == 4) {
			t.Fatalf("role semantics %d: %+v", i, got)
		}
	}
	// An employee added in this transaction must be visible before admission.
	if _, err = conn.ExecContext(ctx, `INSERT INTO boss_records (collection,parent_id,id,position,data) VALUES ('employees','','"new"',1,?)`, fmt.Sprintf(`{"sessionId":%q}`, ids[5])); err != nil {
		t.Fatal(err)
	}
	role, _, err := ReadPromptRolesInTransaction(ctx, conn, ids[5], ids[5])
	if err != nil || !role.Employee {
		t.Fatalf("uncommitted employee was missed: %+v: %v", role, err)
	}
}

func TestPromptRolesRejectUnavailableOrMalformedAuthority(t *testing.T) {
	ctx := context.Background()
	db := testDB(t)
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	defer conn.ExecContext(ctx, `ROLLBACK`)
	id := "10000000-0000-4000-8000-000000000001"
	if _, _, err = ReadPromptRolesInTransaction(ctx, conn, id, id); err == nil {
		t.Fatal("missing state accepted")
	}
	for _, raw := range []string{`{}`, `{"employees":null}`, `{"employees":[{}]}`, `{"employees":[],"counsel":null}`, `{"employees":[],"sessionId":"bad"}`} {
		if _, err = conn.ExecContext(ctx, `INSERT OR REPLACE INTO boss_coordinator VALUES (1,1,1,?)`, raw); err != nil {
			t.Fatal(err)
		}
		if _, _, err = ReadPromptRolesInTransaction(ctx, conn, id, id); err == nil {
			t.Fatalf("malformed state accepted: %s", raw)
		}
	}
}
