//go:build unix

package boss

import (
	"context"
	"database/sql"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestQueuedEmployeePromptEnforcesDurableControl(t *testing.T) {
	const project = "10000000-0000-4000-8000-000000000001"
	const boss = "10000000-0000-4000-8000-000000000002"
	const planning = "10000000-0000-4000-8000-000000000003"
	const supervisor = "10000000-0000-4000-8000-000000000004"
	const outsider = "10000000-0000-4000-8000-000000000005"
	const employee = "10000000-0000-4000-8000-000000000006"
	const retired = "10000000-0000-4000-8000-000000000007"
	for _, tc := range []struct {
		name, sender, supervisor string
		archived, allow          bool
	}{
		{"Boss controls another supervisor's employee", boss, supervisor, false, true},
		{"planning principal controls employee", planning, supervisor, false, true},
		{"ordinary supervisor controls employee", supervisor, supervisor, false, true},
		{"unrelated sender is denied", outsider, supervisor, false, false},
		{"archived Boss coordinator is denied", boss, supervisor, true, false},
		{"employee sender is denied", employee, employee, false, false},
		{"retired sender is denied", retired, retired, false, false},
		{"malformed supervisor is denied", boss, "invalid", false, false},
		{"missing Boss revision is denied", boss, supervisor, false, false},
		{"negative Boss revision is denied", boss, supervisor, false, false},
		{"Boss revision saturates", boss, supervisor, false, true},
		{"cancelled Boss ticket is denied", boss, supervisor, false, false},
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
			schema, err := os.ReadFile("../../../db/migrations/0033_clever_nitro.sql")
			if err != nil {
				t.Fatal(err)
			}
			if _, err = db.Exec(string(schema)); err != nil {
				t.Fatal(err)
			}
			exec(t, db, `CREATE TABLE sessions(id TEXT PRIMARY KEY, project_id TEXT NOT NULL, boss_managed INTEGER NOT NULL, archived_at INTEGER)`)
			var archived any
			if tc.archived {
				archived = 1
			}
			if _, err = db.Exec(`INSERT INTO sessions VALUES (?,?,0,?),(?,?,0,NULL)`, boss, project, archived, planning, project); err != nil {
				t.Fatal(err)
			}
			revision := `"revision":1,`
			switch tc.name {
			case "missing Boss revision is denied":
				revision = ""
			case "negative Boss revision is denied":
				revision = `"revision":-1,`
			case "Boss revision saturates":
				revision = `"revision":18446744073709551615,`
			}
			cancellation := ""
			if tc.name == "cancelled Boss ticket is denied" {
				cancellation = `"cancelled":true,`
			}
			state := fmt.Sprintf(`{"identity":{"id":%q},"sessionId":%q,%s"planning":[{"sessionId":%q}],"employees":[{"sessionId":%q,"supervisorId":%q,"state":"queued",%s"ticket":{"pendingPrompts":[]}}],"retiredEmployees":[{"sessionId":%q}]}`, project, boss, revision, planning, employee, tc.supervisor, cancellation, retired)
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
			if _, err = conn.ExecContext(ctx, `PRAGMA synchronous=FULL`); err != nil {
				t.Fatal(err)
			}
			if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
				t.Fatal(err)
			}
			defer conn.ExecContext(context.Background(), `ROLLBACK`)
			called := false
			appended, err := lease.AppendQueuedEmployeePromptInTransaction(ctx, conn, tc.sender, employee, "follow-up", func(context.Context, *sql.Conn, PromptRoute) error {
				called = true
				return nil
			})
			if tc.allow {
				if err != nil || !appended || !called {
					t.Fatalf("authorized prompt rejected: appended=%v callback=%v, %v", appended, called, err)
				}
				if tc.name == "Boss revision saturates" {
					raw, _, err := ReadSnapshotInTransaction(ctx, conn)
					if err != nil || !strings.Contains(string(raw), `"revision":18446744073709551615`) {
						t.Fatalf("Boss revision did not saturate: %s, %v", raw, err)
					}
				}
			} else if err == nil || appended || called {
				t.Fatalf("unauthorized prompt accepted: appended=%v callback=%v, %v", appended, called, err)
			}
		})
	}
}
