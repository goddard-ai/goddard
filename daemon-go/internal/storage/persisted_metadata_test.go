package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"reflect"
	"testing"
)

func checkPersistedProjections(t *testing.T, db *sql.DB, check func(sessionFields, bool)) {
	t.Helper()
	live := persistedCatalog(t, db)
	row, err := live.Get(persistedTask)
	if err != nil || row == nil || sessionDetailLoaded(row) {
		t.Fatalf("expected list projection: %v", err)
	}
	check(row, false)
	row, err = live.Hydrate(context.Background(), persistedTask)
	if err != nil || row == nil || !sessionDetailLoaded(row) {
		t.Fatalf("expected hydrated session: %v", err)
	}
	check(row, true)
}

func TestPersistedRenameAdvancesRevisionAboveDetail(t *testing.T) {
	ctx := context.Background()
	cols := taskColumns(persistedTask)
	activation := `{"generation":2,"revision":7}`
	cols.ConfigActivation = &activation
	cols.MetadataRevision = 7
	db, conn, live := persistedRows(t, cols)
	before, base, err := live.BeginColdSessionUpdate(ctx, persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	edit, err := DecodeTaskMetadataEdit(json.RawMessage(`{"type":"rename","title":"Daemon rename"}`))
	if err != nil {
		t.Fatal(err)
	}
	plan, err := PlanTaskMetadataBatch(TaskMetadataContext{Sessions: []map[string]json.RawMessage{before}, Now: func() uint64 { return 10 }}, []TaskMetadataUpdate{{SessionID: persistedTask, Edit: edit}})
	if err != nil || len(plan.Sessions) != 1 {
		t.Fatalf("rename: %v", err)
	}
	next, err := TaskMetadataColumns(base, plan.Sessions[0])
	if err != nil {
		t.Fatal(err)
	}
	if err := live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: before, Candidate: plan.Sessions[0], Columns: next}}); err != nil {
		t.Fatal(err)
	}
	var rev int
	if err := conn.QueryRowContext(ctx, "SELECT json_extract(data,'$.metadata_revision') FROM session_details WHERE session_id=?", persistedTask).Scan(&rev); err != nil || rev != 7 {
		t.Fatalf("expected stale detail revision 7, got %d: %v", rev, err)
	}
	checkPersistedProjections(t, db, func(row sessionFields, loaded bool) {
		var got configActivation
		if err := json.Unmarshal(row["config_activation"], &got); err != nil || got != (configActivation{Generation: 2, Revision: 7}) || string(row["metadata_revision"]) != "8" || metadataString(row, "title") != "Daemon rename" {
			t.Fatalf("loaded=%t activation %+v revision %s title %s: %v", loaded, got, row["metadata_revision"], row["title"], err)
		}
	})
}

func TestPersistedBorrowedWorktreeBeforeAndAfterHydration(t *testing.T) {
	cols := taskColumns(persistedTask)
	workspace := `{"kind":"worktree","path":"/tmp/worktrees/investigate","name":"investigate","branch":"waku/investigate","borrowed":true}`
	auto := "Investigate"
	reply := uint64(4)
	cols.Workspace, cols.AutoTitle, cols.LastReplyAt = &workspace, &auto, &reply
	db, _, _ := persistedRows(t, cols)
	checkPersistedProjections(t, db, func(row sessionFields, loaded bool) {
		var got, want map[string]any
		if err := json.Unmarshal([]byte(workspace), &want); err != nil {
			t.Fatal(err)
		}
		if err := json.Unmarshal(row["workspace"], &got); err != nil || !reflect.DeepEqual(got, want) {
			t.Fatalf("loaded=%t workspace %s: %v", loaded, row["workspace"], err)
		}
		if metadataString(row, "id") != persistedTask || metadataString(row, "title") != "New task" || metadataString(row, "auto_title") != auto || string(row["last_reply_at"]) != "4" || !sessionStarted(row) || (len(row["quarantined"]) != 0 && string(row["quarantined"]) != "false") {
			t.Fatalf("loaded=%t invalid list metadata", loaded)
		}
		var messages []struct{ Content string }
		var turns []json.RawMessage
		if err := json.Unmarshal(row["messages"], &messages); err != nil {
			t.Fatal(err)
		}
		if err := json.Unmarshal(row["turns"], &turns); err != nil {
			t.Fatal(err)
		}
		if loaded {
			if len(messages) != 2 || messages[1].Content != "still here" || len(turns) != 1 {
				t.Fatalf("messages %+v turns %d", messages, len(turns))
			}
		} else if len(messages) != 0 || len(turns) != 0 {
			t.Fatal("list included transcript")
		}
	})
}

func TestPersistedPromotedColumnsMatchSession(t *testing.T) {
	fields := sessionSaveFields(`{"id":"00000000-0000-4000-8000-000000000001","project_id":"00000000-0000-4000-8000-000000000009","title":"Investigate the parser","auto_title":"Provider fallback","provider":"codex","model":"gpt-5.6-luna","status":"idle","created_at":1,"updated_at":4,"last_reply_at":3,"runtime_mode":"autoAcceptEdits"}`)
	cols, err := sessionColumnsForSave(fields)
	if err != nil {
		t.Fatal(err)
	}
	_, conn, _ := persistedRows(t, cols)
	var title, auto, provider, model, status string
	var created, updated, reply uint64
	err = conn.QueryRowContext(context.Background(), `SELECT title,auto_title,provider,model,status,created_at,updated_at,last_reply_at FROM sessions WHERE id=?`, persistedTask).Scan(&title, &auto, &provider, &model, &status, &created, &updated, &reply)
	if err != nil {
		t.Fatal(err)
	}
	for key, value := range map[string]any{"title": title, "auto_title": auto, "provider": provider, "model": model, "status": status, "created_at": created, "updated_at": updated, "last_reply_at": reply} {
		raw, err := json.Marshal(value)
		if err != nil || string(raw) != string(fields[key]) {
			t.Errorf("%s = %s, want %s: %v", key, raw, fields[key], err)
		}
	}
}

func TestPersistedOutOfOrderMetadata(t *testing.T) {
	ctx := context.Background()
	db, conn, live := persistedTasks(t, persistedTask)
	before, base, err := live.BeginSessionUpdate(ctx, persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	delayed, err := PrepareSessionColumnBatch([]SessionColumnWrite{{Columns: base, DetailLoaded: true}}, false)
	if err != nil {
		t.Fatal(err)
	}
	staleView := cloneSession(before)
	candidate := cloneSession(before)
	want := sessionSaveFields(`{"title":"Confirmed name","metadata_revision":1,"pinned_at":10,"provider":"codex","runtime_mode":"ask","model":"selected-model","reasoning_effort":"high","service_tier":"fast","context_window":"long"}`)
	for k, v := range want {
		candidate[k] = v
	}
	next, err := TaskMetadataColumns(base, candidate)
	if err != nil {
		t.Fatal(err)
	}
	if err := live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: before, Candidate: candidate, Columns: next}}); err != nil {
		t.Fatal(err)
	}

	// Exercise both a batch prepared before the edit and a later save from an old view.
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	ids, err := delayed.Write(ctx, conn)
	if err != nil || len(ids) != 1 || ids[0] != persistedTask {
		conn.ExecContext(ctx, "ROLLBACK")
		t.Fatalf("stale batch wrote %v: %v", ids, err)
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	verify := func(row sessionFields, loaded bool) {
		for k, v := range want {
			if string(row[k]) != string(v) {
				t.Errorf("loaded=%t %s=%s want %s", loaded, k, row[k], v)
			}
		}
	}
	checkPersistedProjections(t, db, verify)
	saveMessageSession(t, t.TempDir(), persistedCatalog(t, db), staleView)
	checkPersistedProjections(t, db, verify)
}
