//go:build unix

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestAdmissionBlockersMatchRustAndTransaction(t *testing.T) {
	fixture, err := os.ReadFile("../../testdata/boss_queue_blocked.json")
	if err != nil {
		t.Fatal(err)
	}
	var input struct {
		Template map[string]json.RawMessage `json:"template"`
		Cases    []struct {
			Name     string                     `json:"name"`
			Employee map[string]json.RawMessage `json:"employee"`
			Blockers json.RawMessage            `json:"blockers"`
			Expected json.RawMessage            `json:"expected"`
			Changed  bool                       `json:"changed"`
		} `json:"cases"`
	}
	if err := json.Unmarshal(fixture, &input); err != nil || len(input.Cases) == 0 {
		t.Fatalf("invalid fixture: %v", err)
	}
	schema, err := os.ReadFile("../../../db/migrations/0033_clever_nitro.sql")
	if err != nil {
		t.Fatal(err)
	}
	for _, tc := range input.Cases {
		t.Run(tc.Name, func(t *testing.T) {
			employee := make(map[string]json.RawMessage)
			for k, v := range input.Template {
				employee[k] = v
			}
			for k, v := range tc.Employee {
				if k != "ticketPatch" {
					employee[k] = v
					continue
				}
				ticket, err := continuityObject(employee["ticket"])
				if err != nil {
					t.Fatal(err)
				}
				patch, err := continuityObject(v)
				if err != nil {
					t.Fatal(err)
				}
				for key, value := range patch {
					ticket[key] = value
				}
				employee["ticket"], err = json.Marshal(ticket)
				if err != nil {
					t.Fatal(err)
				}
			}
			session, err := continuityUUID(employee, "sessionId")
			if err != nil {
				t.Fatal(err)
			}
			roster := []any{}
			if tc.Employee != nil {
				roster = append(roster, employee)
			}
			initial, err := json.Marshal(map[string]any{"revision": 1, "employees": roster})
			if err != nil {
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
			if _, err = db.Exec(string(schema)); err != nil {
				t.Fatal(err)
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
			validate := func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return nil }
			if tc.Name == "queued hold" {
				if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
					t.Fatal(err)
				}
				changed, err := lease.RecordAdmissionBlockedInTransaction(ctx, conn, session, tc.Blockers, func(ctx context.Context, conn *sql.Conn, _, _ json.RawMessage) error {
					_, err := conn.ExecContext(ctx, `UPDATE boss_coordinator SET data=data WHERE id=1`)
					return err
				})
				if err == nil || changed {
					t.Fatalf("mutating validator accepted: %v %v", changed, err)
				}
				if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
					t.Fatal(err)
				}
			}
			for _, commit := range []bool{false, true} {
				if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
					t.Fatal(err)
				}
				changed, err := lease.RecordAdmissionBlockedInTransaction(ctx, conn, session, tc.Blockers, validate)
				if err != nil || changed != tc.Changed {
					t.Fatalf("changed=%v: %v", changed, err)
				}
				command := `ROLLBACK`
				if commit {
					command = `COMMIT`
				}
				if _, err = conn.ExecContext(ctx, command); err != nil {
					t.Fatal(err)
				}
				snapshot, revision, err := ReadSnapshot(ctx, db)
				if err != nil {
					t.Fatal(err)
				}
				wantRevision := int64(1)
				if commit && tc.Changed {
					wantRevision = 2
				}
				if revision != wantRevision {
					t.Fatalf("storage revision %d, want %d", revision, wantRevision)
				}
				if !commit {
					continue
				}
				var state struct {
					Revision  uint64 `json:"revision"`
					Employees []struct {
						Ticket *struct {
							BlockedBy []json.RawMessage `json:"blockedBy"`
						} `json:"ticket"`
					} `json:"employees"`
				}
				if err := json.Unmarshal(snapshot, &state); err != nil || state.Revision != uint64(wantRevision) {
					t.Fatalf("Boss revision=%d: %v", state.Revision, err)
				}
				var actual any
				if len(state.Employees) > 0 && state.Employees[0].Ticket != nil {
					values := state.Employees[0].Ticket.BlockedBy
					if values == nil {
						values = []json.RawMessage{}
					}
					encoded, err := json.Marshal(values)
					if err != nil {
						t.Fatal(err)
					}
					if err := json.Unmarshal(encoded, &actual); err != nil {
						t.Fatal(err)
					}
				}
				var expected any
				if err := json.Unmarshal(tc.Expected, &expected); err != nil {
					t.Fatal(err)
				}
				if !reflect.DeepEqual(actual, expected) {
					t.Fatalf("actual=%s expected=%s", mustJSON(actual), tc.Expected)
				}

			}
		})
	}
}

func mustJSON(value any) []byte { data, _ := json.Marshal(value); return data }

func TestAdmissionBlockerNoOpReconcilesPinsOnlyWhenRustWould(t *testing.T) {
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
	const session = "20000000-0000-4000-8000-000000000001"
	const outcome = "10000000-0000-4000-8000-000000000001"
	state, err := json.Marshal(map[string]any{
		"revision":        1,
		"employees":       []any{map[string]any{"sessionId": session, "state": "working", "ticket": map[string]any{}}},
		"outcomes":        []any{map[string]any{"id": outcome, "state": "completed", "completedAt": 1, "evidence": "proof"}},
		"instructionPins": []any{map[string]any{"state": "active", "revision": 1, "retireOn": map[string]any{"type": "outcomeCompleted", "outcomeId": outcome}}},
	})
	if err != nil {
		t.Fatal(err)
	}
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
	if _, err = conn.ExecContext(ctx, `PRAGMA synchronous=FULL`); err != nil {
		t.Fatal(err)
	}
	validate := func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return nil }
	for _, tc := range []struct {
		blockers string
		changed  bool
		revision int64
		pin      string
	}{
		{`[]`, false, 1, "active"},
		{`[{"kind":"hostResources","detail":"busy"}]`, true, 2, "retired"},
	} {
		if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			t.Fatal(err)
		}
		changed, err := lease.RecordAdmissionBlockedInTransaction(ctx, conn, session, json.RawMessage(tc.blockers), validate)
		if err != nil || changed != tc.changed {
			t.Fatalf("changed=%v: %v", changed, err)
		}
		if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
			t.Fatal(err)
		}
		raw, revision, err := ReadSnapshot(ctx, db)
		if err != nil || revision != tc.revision {
			t.Fatalf("revision=%d: %v", revision, err)
		}
		var snapshot struct {
			Pins []struct {
				State string `json:"state"`
			} `json:"instructionPins"`
		}
		if err = json.Unmarshal(raw, &snapshot); err != nil || len(snapshot.Pins) != 1 || snapshot.Pins[0].State != tc.pin {
			t.Fatalf("unexpected pins: %s %v", raw, err)
		}
	}
}
