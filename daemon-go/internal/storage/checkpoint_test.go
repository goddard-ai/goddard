package storage

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

func TestCheckpointWriteFencesHistoryAndPreservesTerminalResult(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	value, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(value, "detail_loaded")
	value["turns"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000004", "turn_count": 1, "status": "completed", "started_at": 1, "completed_at": 2}}
	value["future_field"] = map[string]any{"keep": true}
	b, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	_ = json.Unmarshal(b, &fields)
	create, err := PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = create.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	identity := TurnCheckpointIdentity{TurnID: "00000000-0000-4000-8000-000000000004"}
	cp := json.RawMessage(`{"turn_count":1,"git_ref":"refs/waku/first","status":"ready","files":[],"additions":0,"deletions":0,"created_at":2}`)
	if got, err := LoadTurnCheckpoint(ctx, conn, columns.ID, 1); err != nil || got != nil {
		t.Fatalf("empty checkpoint: %s %v", got, err)
	}
	if _, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 1, TurnCheckpointIdentity{TurnID: identity.TurnID, HistoryGeneration: 1}, cp); !errors.Is(err, ErrObsoleteCheckpoint) {
		t.Fatalf("old generation: %v", err)
	}
	if _, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 1, TurnCheckpointIdentity{TurnID: columns.ProjectID}, cp); !errors.Is(err, ErrObsoleteCheckpoint) {
		t.Fatalf("replaced turn: %v", err)
	}
	if _, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 2, identity, cp); err == nil {
		t.Fatal("accepted mismatched checkpoint key")
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_checkpoint BEFORE UPDATE ON session_details BEGIN SELECT RAISE(ABORT,'injected failure'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 1, identity, cp); err == nil {
		t.Fatal("expected checkpoint write failure")
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_checkpoint`); err != nil {
		t.Fatal(err)
	}
	var before string
	if err = conn.QueryRowContext(ctx, "SELECT data FROM session_details WHERE session_id=?", columns.ID).Scan(&before); err != nil || strings.Contains(before, "refs/waku/first") {
		t.Fatalf("failed write changed detail: %s %v", before, err)
	}
	result, err := SaveTurnCheckpoint(ctx, conn, columns.ID, 1, identity, cp)
	if err != nil || !strings.Contains(string(result), "refs/waku/first") {
		t.Fatalf("save: %s %v", result, err)
	}
	if got, err := LoadTurnCheckpoint(ctx, conn, columns.ID, 1); err != nil || !strings.Contains(string(got), "refs/waku/first") {
		t.Fatalf("load: %s %v", got, err)
	}
	if got, err := LoadTurnCheckpoint(ctx, conn, columns.ID, 2); err != nil || got != nil {
		t.Fatalf("missing turn: %s %v", got, err)
	}
	later := json.RawMessage(`{"turn_count":1,"git_ref":"refs/waku/later","status":"ready","files":[],"created_at":3}`)
	result, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 1, identity, later)
	if err != nil || !strings.Contains(string(result), "refs/waku/first") {
		t.Fatalf("terminal overwritten: %s %v", result, err)
	}
	var data string
	if err = conn.QueryRowContext(ctx, "SELECT data FROM session_details WHERE session_id=?", columns.ID).Scan(&data); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(data, "future_field") || !strings.Contains(data, "refs/waku/first") {
		t.Fatalf("lost persisted data: %s", data)
	}
	if _, err = conn.ExecContext(ctx, "DELETE FROM sessions WHERE id=?", columns.ID); err != nil {
		t.Fatal(err)
	}
	result, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 1, identity, cp)
	if err != nil || result != nil {
		t.Fatalf("deleted session recreated: %s %v", result, err)
	}
	if got, err := LoadTurnCheckpoint(ctx, conn, columns.ID, 1); err != nil || got != nil {
		t.Fatalf("deleted session checkpoint: %s %v", got, err)
	}
	if rows, err := LoadSessionColumns(ctx, conn); err != nil || len(rows) != 0 {
		t.Fatalf("catalog after late checkpoint: %d rows, %v", len(rows), err)
	}
}

func TestCheckpointAfterTurnNumberReuse(t *testing.T) {
	const removed = "00000000-0000-4000-8000-000000000021"
	const replacement = "00000000-0000-4000-8000-000000000022"
	for _, generation := range []uint64{0, 1} {
		t.Run(fmt.Sprintf("generation-%d", generation), func(t *testing.T) {
			ctx := context.Background()
			db, conn, _ := persistedTasks(t, persistedTask)
			// Model a rewind in SQLite. The checkpoint writer must compare both the
			// stored generation and the unique turn ID when turn number two is reused.
			appendTurn := func(id string) {
				t.Helper()
				if _, err := conn.ExecContext(ctx, `UPDATE session_details SET data=json_insert(data,'$.turns[#]',
 json_object('id',?,'turn_count',2,'status','completed','started_at',5,'completed_at',6)) WHERE session_id=?`, id, persistedTask); err != nil {
					t.Fatal(err)
				}
			}
			appendTurn(removed)
			var retired string
			if err := conn.QueryRowContext(ctx, `SELECT json_extract(data,'$.turns[1].id') FROM session_details WHERE session_id=?`, persistedTask).Scan(&retired); err != nil || retired != removed {
				t.Fatalf("retired turn %q: %v", retired, err)
			}
			if _, err := conn.ExecContext(ctx, `UPDATE session_details SET data=json_set(json_remove(data,'$.turns[1]'),'$.history_generation',?) WHERE session_id=?`, generation, persistedTask); err != nil {
				t.Fatal(err)
			}
			if _, err := conn.ExecContext(ctx, `UPDATE sessions SET history_generation=? WHERE id=?`, generation, persistedTask); err != nil {
				t.Fatal(err)
			}
			appendTurn(replacement)
			late := json.RawMessage(`{"turn_count":2,"git_ref":"refs/waku/removed-turn-snapshot","status":"ready","files":[],"created_at":7}`)
			if _, err := SaveTurnCheckpoint(ctx, conn, persistedTask, 2, TurnCheckpointIdentity{TurnID: retired}, late); !errors.Is(err, ErrObsoleteCheckpoint) {
				t.Fatalf("retired checkpoint: %v", err)
			}
			row, err := persistedCatalog(t, db).Hydrate(ctx, persistedTask)
			if err != nil {
				t.Fatal(err)
			}
			got, err := saveUint(row, "history_generation")
			if err != nil || got != generation {
				t.Fatalf("generation %d: %v", got, err)
			}
			var turns []struct {
				ID         string
				Checkpoint *json.RawMessage
			}
			if err := json.Unmarshal(row["turns"], &turns); err != nil || len(turns) != 2 || turns[1].ID != replacement || turns[1].Checkpoint != nil {
				t.Fatalf("replacement turn %+v: %v", turns, err)
			}
			current := TurnCheckpointIdentity{TurnID: replacement, HistoryGeneration: generation}
			fresh := json.RawMessage(`{"turn_count":2,"git_ref":"refs/waku/replacement-turn-snapshot","status":"ready","files":[],"created_at":8}`)
			result, err := SaveTurnCheckpoint(ctx, conn, persistedTask, 2, current, fresh)
			gotCheckpoint, ok := decodeCheckpoint(result)
			wantCheckpoint, valid := decodeCheckpoint(fresh)
			if err != nil || !ok || !valid || !reflect.DeepEqual(gotCheckpoint, wantCheckpoint) {
				t.Fatalf("fresh checkpoint %s: %v", result, err)
			}
		})
	}
}
