package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

func saveMessageSession(t *testing.T, root string, live *LiveSessions, fields sessionFields) {
	t.Helper()
	ctx := context.Background()
	input := &SessionSaveInput{
		Projects: []Project{{ID: metadataString(fields, "project_id"), Name: "project", Path: "/p", CreatedAt: 1}},
		Sessions: []map[string]json.RawMessage{fields},
	}
	plan, err := live.prepareTaskStateSave(ctx, input, nil, NewProjectlessStore(filepath.Join(root, "projects")), 100)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := live.commitTaskStateSave(ctx, plan); err != nil {
		t.Fatal(err)
	}
}

func TestMessageEditsSurviveReload(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	path := filepath.Join(root, "app.db")
	db, conn := sqliteConn(t, path)
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const task = "00000000-0000-4000-8000-000000000002"
	session := sessionSaveFields(`{"id":"` + task + `","project_id":"00000000-0000-4000-8000-000000000001","title":"task","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":4,"transcript_blocks":[],"turns":[]}`)
	type message struct {
		ID        string `json:"id"`
		Role      string `json:"role"`
		Content   string `json:"content"`
		CreatedAt int    `json:"created_at"`
		Streaming bool   `json:"streaming"`
	}
	user := message{"00000000-0000-4000-8000-000000000003", "user", "question", 1, false}
	first := message{"00000000-0000-4000-8000-000000000004", "assistant", "first", 2, false}
	second := message{"00000000-0000-4000-8000-000000000005", "assistant", "second", 3, false}
	saveAndCheck := func(writer *LiveSessions, messages ...message) {
		t.Helper()
		data, err := json.Marshal(messages)
		if err != nil {
			t.Fatal(err)
		}
		session["messages"] = data
		saveMessageSession(t, root, writer, session)
		reader, check := sqliteConn(t, path)
		defer reader.Close()
		defer check.Close()
		var n int
		if err := check.QueryRowContext(ctx, "SELECT count(*) FROM messages").Scan(&n); err != nil || n != len(messages) {
			t.Fatalf("stored %d messages, want %d: %v", n, len(messages), err)
		}
		live, err := LoadLiveSessions(ctx, reader)
		if err != nil {
			t.Fatal(err)
		}
		restored, err := live.Hydrate(ctx, task)
		if err != nil {
			t.Fatal(err)
		}
		var got []message
		if err := json.Unmarshal(restored["messages"], &got); err != nil || !reflect.DeepEqual(got, messages) {
			t.Fatalf("reloaded %+v, want %+v: %v", got, messages, err)
		}
	}
	writer := NewLiveSessions(db)
	saveAndCheck(writer, user, first, second)
	saveAndCheck(writer, user, second, first)
	user.Content = "revision"
	saveAndCheck(writer, user, second, first)
	saveAndCheck(writer, user)
}

func TestMessageTableRoundTripAndMetadataOnlySave(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	path := filepath.Join(root, "app.db")
	db, conn := sqliteConn(t, path)
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const project = "00000000-0000-4000-8000-000000000001"
	const task = "00000000-0000-4000-8000-000000000002"
	// UUID 11111111-1111-1111-1111-111111111111 encodes as 32 selector nibbles.
	atomID := strings.Repeat("\ufe01", 32)
	session := sessionSaveFields(`{"id":"` + task + `","project_id":"` + project + `","title":"task","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":8,"transcript_blocks":[],
		"turns":[
			{"id":"00000000-0000-4000-8000-000000000003","turn_count":1,"status":"completed","provider_turn_started":true,"started_at":1,"completed_at":4},
			{"id":"00000000-0000-4000-8000-000000000004","turn_count":2,"status":"completed","provider_turn_started":true,"started_at":5,"completed_at":8}
		],
		"messages":[
			{"id":"00000000-0000-4000-8000-000000000005","turn_id":"00000000-0000-4000-8000-000000000003","role":"user","content":"compare @/tmp/reference.png",
			 "display_content":"compare","attachments":[{"path":"/tmp/reference.png","mention":"/tmp/reference.png","name":"reference.png","is_dir":false,"is_image":true,"blob_reference":"waku-blob:abcdef.png"}],
			 "created_at":1,"streaming":false,"reference_context":{"projectRoot":"/employee-project","worktree":"/employee-worktree"}},
			{"id":"00000000-0000-4000-8000-000000000009","turn_id":"00000000-0000-4000-8000-000000000003","role":"user","created_at":2,"streaming":false,
			 "content":"fix [session \"Big refactor\" (task_id: id)] and the pasted body",
			 "display_content":"fix \ufff9` + atomID + `session:Big refactor\ufffa and \ufff9Pasted text\ufffa",
			 "atoms":[{"label":"session:Big refactor","payload":"[session \"Big refactor\" (task_id: 11111111-1111-1111-1111-111111111111)]","session_id":"11111111-1111-1111-1111-111111111111"},{"label":"Pasted text","payload":"the pasted body"}]},
			{"id":"00000000-0000-4000-8000-000000000006","turn_id":"00000000-0000-4000-8000-000000000003","role":"assistant","content":"flexbox","created_at":3,"streaming":false},
			{"id":"00000000-0000-4000-8000-000000000007","turn_id":"00000000-0000-4000-8000-000000000004","role":"user","content":"Continue","created_at":5,"streaming":false,"hidden":true},
			{"id":"00000000-0000-4000-8000-000000000008","turn_id":"00000000-0000-4000-8000-000000000004","role":"assistant","content":"kept going","created_at":7,"streaming":false}
		]}`)
	type message struct {
		ID, Role, Content  string
		DisplayContent     string `json:"display_content"`
		Attachments, Atoms []map[string]any
		TurnID             string `json:"turn_id"`
		CreatedAt          uint64 `json:"created_at"`
		Hidden, Streaming  bool
		Reference          map[string]string `json:"reference_context"`
	}
	var want []message
	if err := json.Unmarshal(session["messages"], &want); err != nil {
		t.Fatal(err)
	}
	saveMessageSession(t, root, NewLiveSessions(db), session)
	var detail string
	if err := conn.QueryRowContext(ctx, "SELECT data FROM session_details WHERE session_id=?", task).Scan(&detail); err != nil {
		t.Fatal(err)
	}
	var fields sessionFields
	if err := json.Unmarshal([]byte(detail), &fields); err != nil || fields["messages"] != nil {
		t.Fatalf("expected detail without duplicate messages: %v", err)
	}
	// Older stores can still contain the retired cosmetic context mark.
	result, err := conn.ExecContext(ctx, `UPDATE messages SET context_mark='{"focus":"app"}' WHERE id=?`, want[1].ID)
	if err != nil {
		t.Fatal(err)
	}
	if n, err := result.RowsAffected(); err != nil || n != 1 {
		t.Fatalf("updated %d legacy rows: %v", n, err)
	}
	reload := func() (*LiveSessions, sessionFields) {
		t.Helper()
		reopened, _ := sqliteConn(t, path)
		live, err := LoadLiveSessions(ctx, reopened)
		if err != nil {
			t.Fatal(err)
		}
		restored, err := live.Hydrate(ctx, task)
		if err != nil {
			t.Fatal(err)
		}
		var got []message
		if err := json.Unmarshal(restored["messages"], &got); err != nil || !reflect.DeepEqual(got, want) {
			t.Fatalf("messages=%+v want=%+v err=%v", got, want, err)
		}
		return live, restored
	}
	live, restored := reload()
	messages, err := savedObjects(restored, "messages")
	if err != nil {
		t.Fatal(err)
	}
	messages[0]["reference_context"] = json.RawMessage(`{"projectRoot":"/employee-project"}`)
	restored["messages"], err = json.Marshal(messages)
	if err != nil {
		t.Fatal(err)
	}
	saveMessageSession(t, root, live, restored)
	delete(want[0].Reference, "worktree")
	reload()
}

func TestTaskStateSaveCoordinatorCreatesAndCascades(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	const project = "00000000-0000-4000-8000-000000000001"
	const parent = "00000000-0000-4000-8000-000000000002"
	const child = "00000000-0000-4000-8000-000000000003"
	makeSession := func(id, msg string) sessionFields {
		return sessionSaveFields(`{"id":"` + id + `","project_id":"` + project + `","title":"task","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":2,"messages":[{"id":"` + msg + `","role":"user","content":"work","created_at":1,"streaming":false}],"turns":[],"transcript_blocks":[]}`)
	}
	root := makeSession(parent, "00000000-0000-4000-8000-000000000004")
	root["archived_at"] = json.RawMessage(`3`)
	side := makeSession(child, "00000000-0000-4000-8000-000000000005")
	side["side_chat_of"] = json.RawMessage(`"` + parent + `"`)
	input := &SessionSaveInput{Projects: []Project{{ID: project, Name: "project", Path: "/p", CreatedAt: 1}}, Sessions: []map[string]json.RawMessage{root, side}}
	plan, err := live.prepareTaskStateSave(ctx, input, nil, NewProjectlessStore(filepath.Join(t.TempDir(), ".goddard", "projects")), 100)
	if err != nil {
		t.Fatal(err)
	}
	reply, err := live.commitTaskStateSave(ctx, plan)
	if err != nil || len(reply) != 1 || metadataString(reply[0], "id") != parent {
		t.Fatalf("save reply: %+v %v", reply, err)
	}
	if removed, _ := live.SessionRemoved(child); !removed {
		t.Fatal("new side chat not tombstoned")
	}
	var count int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id=?`, child).Scan(&count); err != nil || count != 0 {
		t.Fatalf("side chat persisted: %d %v", count, err)
	}
}

func TestTaskStateSaveCoordinatorFencesProjectRemoval(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	const project = "00000000-0000-4000-8000-000000000001"
	plan, err := live.prepareTaskStateSave(ctx, &SessionSaveInput{Projects: []Project{{ID: project, Name: "project", Path: "/p"}}}, nil, NewProjectlessStore(filepath.Join(t.TempDir(), ".goddard", "projects")), 100)
	if err != nil {
		t.Fatal(err)
	}
	live.mu.Lock()
	live.removedProjects[project] = struct{}{}
	live.mu.Unlock()
	if _, err := live.commitTaskStateSave(ctx, plan); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("removed project resurrected: %v", err)
	}
	var count int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM projects WHERE id=?`, project).Scan(&count); err != nil || count != 0 {
		t.Fatalf("project persisted: %d %v", count, err)
	}
}

func TestTaskStateSaveCoordinatorListSaveDoesNotLoadDetail(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const project = "00000000-0000-4000-8000-000000000001"
	const task = "00000000-0000-4000-8000-000000000002"
	if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,0,1)`, project, "project", "/p"); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, task, project, "old", "codex", "idle", 1, 2); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO session_details(session_id,data) VALUES(?,?)`, task, "not valid json"); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	cold, err := live.Get(task)
	if err != nil {
		t.Fatal(err)
	}
	incoming := cloneSession(cold)
	incoming["title"] = json.RawMessage(`"new"`)
	incoming["updated_at"] = json.RawMessage(`3`)
	plan, err := live.prepareTaskStateSave(ctx, &SessionSaveInput{Sessions: []map[string]json.RawMessage{incoming}}, nil, NewProjectlessStore(filepath.Join(t.TempDir(), ".goddard", "projects")), 100)
	if err != nil {
		t.Fatal(err)
	}
	reply, err := live.commitTaskStateSave(ctx, plan)
	if err != nil || len(reply) != 1 || metadataString(reply[0], "title") != "new" || sessionDetailLoaded(reply[0]) {
		t.Fatalf("list save: %+v %v", reply, err)
	}
	var detail string
	if err := conn.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, task).Scan(&detail); err != nil || detail != "not valid json" {
		t.Fatalf("detail changed: %q %v", detail, err)
	}
}
