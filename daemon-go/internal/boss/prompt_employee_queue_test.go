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

func TestQueuedEmployeePromptSharesReceiptTransaction(t *testing.T) {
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
	exec(t, db, `CREATE TABLE prompt_receipts(id TEXT PRIMARY KEY)`)
	exec(t, db, `CREATE TABLE sessions(id TEXT PRIMARY KEY, archived_at INTEGER)`)
	project := "10000000-0000-4000-8000-000000000001"
	source := "10000000-0000-4000-8000-000000000002"
	queued := "10000000-0000-4000-8000-000000000003"
	expired := "10000000-0000-4000-8000-000000000004"
	unticketed := "10000000-0000-4000-8000-000000000005"
	malformed := "10000000-0000-4000-8000-000000000006"
	outcome := "10000000-0000-4000-8000-000000000007"
	pin := "10000000-0000-4000-8000-000000000008"
	if _, err := db.Exec(`INSERT INTO sessions(id) VALUES(?)`, source); err != nil {
		t.Fatal(err)
	}
	initial := fmt.Sprintf(`{"identity":{"id":%q},"sessionId":%q,"revision":7,"employees":[{"sessionId":%q,"supervisorId":%q,"state":"queued","ticket":{"pendingPrompts":["first"],"sequence":7}},{"sessionId":%q,"supervisorId":%q,"state":"queued","expired":true,"ticket":{}},{"sessionId":%q,"supervisorId":%q,"state":"queued"},{"sessionId":%q,"supervisorId":%q,"state":"queued","ticket":{"pendingPrompts":[null]}}],"outcomes":[{"id":%q,"state":"completed","completedAt":10,"evidence":"completed work"}],"instructionPins":[{"id":%q,"state":"active","revision":1,"retireOn":{"type":"outcomeCompleted","outcomeId":%q}}]}`, project, source, queued, source, expired, source, unticketed, source, malformed, source, outcome, pin, outcome)
	if _, err := SaveSnapshot(ctx, db, nil, []byte(initial)); err != nil {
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
	authorize := func(_ context.Context, _ *sql.Conn, route PromptRoute) error {
		if route.Kind != PromptRouteControl || !route.Sender.Boss || !route.ResolvedTarget.Employee {
			return errors.New("unexpected route")
		}
		return nil
	}
	check := func(want []string, receipts int) {
		t.Helper()
		raw, storageRevision, err := ReadSnapshot(ctx, db)
		var state struct {
			Revision  uint64 `json:"revision"`
			Employees []struct {
				Ticket struct {
					Pending []string `json:"pendingPrompts"`
				} `json:"ticket"`
			} `json:"employees"`
			Pins []struct {
				State string `json:"state"`
			} `json:"instructionPins"`
		}
		if err != nil || json.Unmarshal(raw, &state) != nil || len(state.Employees) != 4 || fmt.Sprint(state.Employees[0].Ticket.Pending) != fmt.Sprint(want) {
			t.Fatalf("queued prompts: %s, %v", raw, err)
		}
		wantPin := "active"
		if receipts != 0 {
			wantPin = "retired"
		}
		if len(state.Pins) != 1 || state.Pins[0].State != wantPin {
			t.Fatalf("instruction pin did not commit or roll back with prompt: %s", raw)
		}
		wantRevision := uint64(7)
		if receipts != 0 {
			wantRevision++
		}
		if state.Revision != wantRevision {
			t.Fatalf("Boss revision %d, want %d", state.Revision, wantRevision)
		}
		if storageRevision != int64(1+receipts) {
			t.Fatalf("Boss storage revision %d, want %d", storageRevision, 1+receipts)
		}
		var got int
		if err := db.QueryRowContext(ctx, `SELECT count(*) FROM prompt_receipts`).Scan(&got); err != nil || got != receipts {
			t.Fatalf("receipt count %d: %v", got, err)
		}
	}
	for _, commit := range []bool{false, true} {
		if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, `INSERT INTO prompt_receipts VALUES ('request')`); err != nil {
			t.Fatal(err)
		}
		appended, err := lease.AppendQueuedEmployeePromptInTransaction(ctx, conn, source, queued, "follow-up", authorize)
		if err != nil || !appended {
			t.Fatalf("queued append: %v, %v", appended, err)
		}
		command := `ROLLBACK`
		if commit {
			command = `COMMIT`
		}
		if _, err = conn.ExecContext(ctx, command); err != nil {
			t.Fatal(err)
		}
		if commit {
			check([]string{"first", "follow-up"}, 1)
		} else {
			check([]string{"first"}, 0)
		}
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_employee_prompt BEFORE UPDATE ON boss_records WHEN OLD.collection='employees' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO prompt_receipts VALUES ('failed-request')`); err != nil {
		t.Fatal(err)
	}
	if _, err = lease.AppendQueuedEmployeePromptInTransaction(ctx, conn, source, queued, "rejected write", authorize); err == nil {
		t.Fatal("failed employee write was accepted")
	}
	if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER fail_employee_prompt`); err != nil {
		t.Fatal(err)
	}
	check([]string{"first", "follow-up"}, 1)
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	for _, target := range []string{expired, unticketed} {
		if appended, err := lease.AppendQueuedEmployeePromptInTransaction(ctx, conn, source, target, "ignored", authorize); err != nil || appended {
			t.Fatalf("ineligible ticket %s: %v, %v", target, appended, err)
		}
	}
	if _, err := lease.AppendQueuedEmployeePromptInTransaction(ctx, conn, source, malformed, "ignored", authorize); err == nil {
		t.Fatal("malformed queued messages were accepted")
	}
	denied := errors.New("denied")
	if _, err := lease.AppendQueuedEmployeePromptInTransaction(ctx, conn, source, queued, "ignored", func(context.Context, *sql.Conn, PromptRoute) error { return denied }); !errors.Is(err, denied) {
		t.Fatalf("authority denial was ignored: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	check([]string{"first", "follow-up"}, 1)
}
