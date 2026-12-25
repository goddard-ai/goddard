//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestChainStartingMatchesRustAndTransaction(t *testing.T) {
	testChainExecutionMatchesRust(t, "starting")
}
func TestChainWorkingMatchesRustAndTransaction(t *testing.T) {
	testChainExecutionMatchesRust(t, "working")
}

func testChainExecutionMatchesRust(t *testing.T, mode string) {
	raw, err := os.ReadFile("../../testdata/boss_chain_" + mode + ".json")
	if err != nil {
		t.Fatal(err)
	}
	var fixture struct {
		Employee json.RawMessage `json:"employee"`
		Cases    []struct {
			Name, Expected, EventID string
			Revision, Workspace     string
			Chain, Outcome          json.RawMessage
			Version                 uint64
		} `json:"cases"`
	}
	if err = json.Unmarshal(raw, &fixture); err != nil || len(fixture.Cases) == 0 {
		t.Fatalf("fixture: %v", err)
	}
	var employee struct {
		Session string `json:"sessionId"`
		Ticket  struct {
			Generation uint64 `json:"generation"`
		} `json:"ticket"`
	}
	if err = json.Unmarshal(fixture.Employee, &employee); err != nil {
		t.Fatal(err)
	}
	schema, err := os.ReadFile("../../../db/migrations/0033_clever_nitro.sql")
	if err != nil {
		t.Fatal(err)
	}
	for _, tc := range fixture.Cases {
		t.Run(tc.Name, func(t *testing.T) {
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
			initial, err := json.Marshal(map[string]any{"revision": 10, "employees": []json.RawMessage{fixture.Employee}, "chains": []json.RawMessage{tc.Chain}, "outcomes": []json.RawMessage{tc.Outcome}})
			if err != nil {
				t.Fatal(err)
			}
			if _, err = SaveSnapshot(ctx, db, nil, initial); err != nil {
				t.Fatal(err)
			}
			binding, err := FindChainBinding(initial, employee.Session)
			if err != nil || binding == nil {
				t.Fatalf("binding: %+v %v", binding, err)
			}
			binding.DefinitionVersion = tc.Version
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
			observe := func() (ChainStartingObservation, error) {
				if mode == "working" {
					return lease.ObserveChainWorkingInTransaction(ctx, conn, employee.Session, employee.Ticket.Generation, *binding, tc.Revision, tc.Workspace, validate)
				}
				return lease.ObserveChainStartingInTransaction(ctx, conn, employee.Session, employee.Ticket.Generation, *binding, validate)
			}
			for _, commit := range []bool{false, true} {
				if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
					t.Fatal(err)
				}
				result, err := observe()
				if (err != nil) != (tc.Expected == "error") {
					t.Fatalf("result=%+v err=%v", result, err)
				}
				if err == nil {
					if result.Replayed != (tc.Expected == "replayed") || result.ParentUnavailable != (tc.Expected == "parent unavailable") || result.Changed != (tc.Expected == mode || tc.Expected == "parent unavailable") {
						t.Fatalf("unexpected result: %+v", result)
					}
				}
				command := `ROLLBACK`
				if commit && err == nil {
					command = `COMMIT`
				}
				if _, e := conn.ExecContext(ctx, command); e != nil {
					t.Fatal(e)
				}
				snapshot, rev, e := ReadSnapshot(ctx, db)
				if e != nil {
					t.Fatal(e)
				}
				changed := commit && (tc.Expected == mode || tc.Expected == "parent unavailable")
				wantRev := int64(1)
				if changed {
					wantRev = 2
				}
				if rev != wantRev {
					t.Fatalf("revision=%d want=%d", rev, wantRev)
				}
				if !changed {
					continue
				}
				var state struct {
					Revision uint64 `json:"revision"`
					Chains   []struct {
						Revision  uint64  `json:"revision"`
						Status    string  `json:"status"`
						Reason    *string `json:"reason"`
						Attention *struct {
							ID     string `json:"id"`
							Reason string `json:"reason"`
						} `json:"attention"`
						History []struct {
							EventID  string `json:"eventId"`
							Event    string `json:"event"`
							Step     uint64 `json:"step"`
							Revision uint64 `json:"revision"`
						} `json:"history"`
						Steps []struct {
							Status   string `json:"status"`
							Attempts []struct {
								Status           string  `json:"status"`
								StartingRevision *string `json:"startingRevision"`
								Workspace        *string `json:"workspace"`
							} `json:"attempts"`
						} `json:"steps"`
					} `json:"chains"`
					Outcomes []struct {
						LastActivityAt uint64 `json:"lastActivityAt"`
					} `json:"outcomes"`
				}
				if err = json.Unmarshal(snapshot, &state); err != nil || state.Revision != 11 || len(state.Chains) != 1 {
					t.Fatalf("snapshot: %s %v", snapshot, err)
				}
				chain := state.Chains[0]
				if chain.Revision != 2 || len(chain.History) != 1 || chain.History[0].EventID != tc.EventID || chain.History[0].Event != tc.Expected || chain.History[0].Revision != 2 {
					t.Fatalf("history: %+v", chain)
				}
				if tc.Expected == mode {
					if chain.Status != mode || chain.Steps[0].Status != mode || chain.Steps[0].Attempts[0].Status != mode || state.Outcomes[0].LastActivityAt == 0 {
						t.Fatalf("starting state: %+v", chain)
					}
					if mode == "working" {
						attempt := chain.Steps[0].Attempts[0]
						if attempt.StartingRevision == nil || *attempt.StartingRevision != tc.Revision || attempt.Workspace == nil || *attempt.Workspace != tc.Workspace {
							t.Fatalf("workspace evidence: %+v", attempt)
						}
					}
					if _, e = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); e != nil {
						t.Fatal(e)
					}
					replay, e := observe()
					if e != nil || !replay.Replayed || replay.Changed {
						t.Fatalf("replay=%+v %v", replay, e)
					}
					if _, e = conn.ExecContext(ctx, `COMMIT`); e != nil {
						t.Fatal(e)
					}
					_, again, e := ReadSnapshot(ctx, db)
					if e != nil || again != rev {
						t.Fatalf("replay changed revision: %d %v", again, e)
					}
				} else if chain.Status != "paused" || chain.Reason == nil || *chain.Reason != "chain outcome missing or closed" || chain.Attention == nil {
					t.Fatalf("missing parent pause: %+v", chain)
				}
				if tc.Name == "closed parent retains attention" && (chain.Attention.ID != "10000000-0000-4000-8000-000000000006" || chain.Attention.Reason != "prior") {
					t.Fatalf("unhandled attention changed: %+v", chain.Attention)
				}
			}
		})
	}
}
