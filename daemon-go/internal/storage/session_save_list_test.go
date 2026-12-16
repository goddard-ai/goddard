package storage

import (
	"bufio"
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"time"

	"encoding/json"
	"github.com/gorilla/websocket"
	"reflect"
	"testing"
)

func sessionSaveFields(value string) sessionFields {
	var result sessionFields
	if err := json.Unmarshal([]byte(value), &result); err != nil {
		panic(err)
	}
	return result
}

func TestSessionListSavePreservesDetailAndMonotoneFields(t *testing.T) {
	old := sessionSaveFields(`{"id":"a","project_id":"p","title":"old","auto_title":"placeholder","auto_title_is_prompt":true,"updated_at":10,"created_at":1,"metadata_revision":4,"provider":"codex","model":"kept","runtime_mode":"ask","status":"working","workspace":{"kind":"worktree"},"last_reply_at":11,"landed_at":7,"boss_managed":true,"planning":{"planFile":"original"},"config_activation":{"generation":2,"revision":3},"work_activity":{"at":20,"landed":true,"land_conflict":"pending"},"messages":[{"content":"keep"}],"turns":[{"id":"keep"}]}`)
	incoming := sessionSaveFields(`{"id":"a","project_id":"p2","title":"new","auto_title":"changed","updated_at":12,"created_at":2,"metadata_revision":3,"provider":"claude","model":"stale","runtime_mode":"plan","status":"idle","last_reply_at":9,"landed_at":99,"config_activation":{"generation":2,"revision":4},"work_activity":{"at":20,"landed":true,"land_conflict":"resolving"},"messages":[],"turns":[],"detail_loaded":false}`)
	merged, applied, err := mergeSessionListSave(old, incoming, true)
	if err != nil || !applied {
		t.Fatalf("merge: %v %v", applied, err)
	}
	for key, want := range map[string]string{"title": `"new"`, "project_id": `"p2"`, "status": `"working"`, "provider": `"codex"`, "model": `"kept"`, "last_reply_at": `11`, "landed_at": `7`, "boss_managed": `true`, "config_activation": `{"generation":2,"revision":4}`, "work_activity": `{"at":20,"landed":true,"land_conflict":"resolving"}`, "messages": `[{"content":"keep"}]`, "workspace": `{"kind":"worktree"}`} {
		if string(merged[key]) != want {
			t.Errorf("%s = %s, want %s", key, merged[key], want)
		}
	}
	if _, ok := merged["auto_title_is_prompt"]; ok {
		t.Fatal("changed title retained prompt provenance")
	}
	if string(merged["planning"]) != string(old["planning"]) {
		t.Fatal("planning marker replaced")
	}
	merged["messages"][0] = 'x'
	if string(old["messages"]) != `[{"content":"keep"}]` {
		t.Fatal("merge aliases resident data")
	}
	stale := sessionSaveFields(`{"updated_at":9}`)
	untouched, applied, err := mergeSessionListSave(old, stale, false)
	if err != nil || applied || !reflect.DeepEqual(untouched, old) {
		t.Fatalf("stale merge: %v %v", applied, err)
	}
}

func TestSessionListSaveMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	root := t.TempDir()
	seedProjectDatabase(t, root)
	db, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	const task = "00000000-0000-4000-8000-000000000001"
	const project = "67e55044-10b1-426f-9247-bb680e5fe0c8"
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, task, project, "before", "codex", "idle", 1, 2); err != nil {
		t.Fatal(err)
	}
	detail, err := ProjectSession(SessionColumns{ID: task, ProjectID: project, Title: "before", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2})
	if err != nil {
		t.Fatal(err)
	}
	detail["queued_messages"] = []any{
		map[string]any{"id": "00000000-0000-4000-8000-000000000020", "content": "user", "created_at": 1},
		map[string]any{"id": "00000000-0000-4000-8000-000000000021", "content": "agent", "created_at": 2, "source": map[string]any{"agent": map[string]any{"sentBy": nil}}},
		map[string]any{"id": "00000000-0000-4000-8000-000000000022", "content": "durable", "created_at": 3, "durable": true},
	}
	detailJSON, err := json.Marshal(detail)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO session_details(session_id,data) VALUES(?,?)`, task, string(detailJSON)); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, "00000000-0000-4000-8000-000000000003", task, 0, "user", "keep this message", 3, 0); err != nil {
		t.Fatal(err)
	}
	conn.Close()
	db.Close()
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-secret", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	ready := make(chan string, 1)
	go func() {
		var v struct {
			Address string `json:"address"`
		}
		_ = json.NewDecoder(bufio.NewReader(stdout)).Decode(&v)
		ready <- v.Address
	}()
	var address string
	select {
	case address = <-ready:
		if address == "" {
			t.Fatal("daemon did not start")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("daemon readiness timed out")
	}
	ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	_ = ws.SetReadDeadline(time.Now().Add(10 * time.Second))
	if err := ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": task}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err := ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello: %v %v", hello, err)
	}
	send := func(id string, command map[string]any) map[string]any {
		t.Helper()
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": task, "runtimeId": task, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := ws.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == id {
				outcome := msg["outcome"].(map[string]any)
				if outcome["status"] != "ok" {
					t.Fatalf("Rust response: %+v", outcome)
				}
				return outcome["payload"].(map[string]any)
			}
		}
	}
	hydrated := send("00000000-0000-4000-8000-000000000010", map[string]any{"type": "hydrateSession", "sessionId": task})["session"]
	encoded, err := json.Marshal(hydrated)
	if err != nil {
		t.Fatal(err)
	}
	var old sessionFields
	if err := json.Unmarshal(encoded, &old); err != nil {
		t.Fatal(err)
	}
	skeleton := sessionListProjection(old)
	skeleton["title"] = json.RawMessage(`"after"`)
	skeleton["updated_at"] = json.RawMessage(`10`)
	skeleton["pinned_at"] = json.RawMessage(`5`)
	expected, applied, err := mergeExistingSessionSave(old, skeleton, sessionSaveContext{})
	if err != nil || !applied {
		t.Fatalf("Go merge: %v %v", applied, err)
	}
	payload := send("00000000-0000-4000-8000-000000000011", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{skeleton}})
	rows := payload["sessions"].([]any)
	if len(rows) != 1 {
		t.Fatalf("saved sessions: %+v", payload)
	}
	rustData, err := json.Marshal(rows[0])
	if err != nil {
		t.Fatal(err)
	}
	var rust sessionFields
	if err := json.Unmarshal(rustData, &rust); err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{"title", "project_id", "updated_at", "metadata_revision", "pinned_at", "status", "messages", "workspace"} {
		var actual, want any
		if len(rust[key]) > 0 {
			if err := json.Unmarshal(rust[key], &actual); err != nil {
				t.Fatalf("Rust %s: %v (%s)", key, err, rust[key])
			}
		}
		if len(expected[key]) > 0 {
			if err := json.Unmarshal(expected[key], &want); err != nil {
				t.Fatalf("Go %s: %v (%s)", key, err, expected[key])
			}
		}
		if !reflect.DeepEqual(actual, want) {
			t.Errorf("%s: Rust=%v Go=%v", key, actual, want)
		}
	}
	stale := cloneSession(skeleton)
	stale["title"] = json.RawMessage(`"stale title"`)
	stale["updated_at"] = json.RawMessage(`20`)
	delete(stale, "pinned_at")
	expected, applied, err = mergeExistingSessionSave(rust, stale, sessionSaveContext{})
	if err != nil || !applied {
		t.Fatalf("Go stale merge: %v %v", applied, err)
	}
	payload = send("00000000-0000-4000-8000-000000000012", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{stale}})
	rows = payload["sessions"].([]any)
	if len(rows) != 1 {
		t.Fatalf("stale saved sessions: %+v", payload)
	}
	rustData, err = json.Marshal(rows[0])
	if err != nil {
		t.Fatal(err)
	}
	rust = nil
	if err := json.Unmarshal(rustData, &rust); err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{"title", "updated_at", "metadata_revision", "pinned_at", "messages"} {
		var actual, want any
		if err := json.Unmarshal(rust[key], &actual); err != nil {
			t.Fatalf("Rust stale %s: %v", key, err)
		}
		if err := json.Unmarshal(expected[key], &want); err != nil {
			t.Fatalf("Go stale %s: %v", key, err)
		}
		if !reflect.DeepEqual(actual, want) {
			t.Errorf("stale %s: Rust=%v Go=%v", key, actual, want)
		}
	}
	fullQueue := cloneSession(rust)
	fullQueue["updated_at"] = json.RawMessage(`25`)
	fullQueue["status"] = json.RawMessage(`"working"`)
	var fullMessages []json.RawMessage
	if err := json.Unmarshal(fullQueue["messages"], &fullMessages); err != nil {
		t.Fatal(err)
	}
	fullMessages = append(fullMessages, json.RawMessage(`{"id":"00000000-0000-4000-8000-000000000022","turn_id":"00000000-0000-4000-8000-000000000030","role":"user","content":"durable","created_at":3,"streaming":false}`))
	fullQueue["messages"], _ = json.Marshal(fullMessages)
	fullQueue["turns"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000030","turn_count":1,"status":"running","started_at":3}]`)
	expected, applied, err = mergeExistingSessionSave(rust, fullQueue, sessionSaveContext{})
	if err != nil || !applied {
		t.Fatalf("full queue save: %v %v", applied, err)
	}
	payload = send("00000000-0000-4000-8000-000000000015", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{fullQueue}})
	rows = payload["sessions"].([]any)
	if len(rows) != 1 {
		t.Fatalf("full queue save: %+v", payload)
	}
	rustData, _ = json.Marshal(rows[0])
	rust = nil
	if err := json.Unmarshal(rustData, &rust); err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{"queued_messages", "messages", "turns", "status"} {
		var actual, want any
		if err := json.Unmarshal(rust[key], &actual); err != nil {
			t.Fatalf("Rust full save %s: %v", key, err)
		}
		if err := json.Unmarshal(expected[key], &want); err != nil {
			t.Fatalf("Go full save %s: %v", key, err)
		}
		if !reflect.DeepEqual(actual, want) {
			t.Errorf("full save %s: Rust=%v Go=%v", key, actual, want)
		}
	}
	send("00000000-0000-4000-8000-000000000016", map[string]any{"type": "setTaskView", "detail": false, "generation": 1})
	filtered := cloneSession(rust)
	filtered["messages"] = json.RawMessage(`[]`)
	filtered["updated_at"] = json.RawMessage(`26`)
	expected, applied, err = mergeExistingSessionSave(rust, filtered, sessionSaveContext{taskViews: true})
	if err != nil || !applied {
		t.Fatalf("task-view save: %v %v", applied, err)
	}
	payload = send("00000000-0000-4000-8000-000000000017", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{filtered}})
	rows = payload["sessions"].([]any)
	if len(rows) != 1 {
		t.Fatalf("task-view save: %+v", payload)
	}
	rustData, _ = json.Marshal(rows[0])
	rust = nil
	if err := json.Unmarshal(rustData, &rust); err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{"messages", "turns", "status", "updated_at", "queued_messages"} {
		var actual, want any
		if err := json.Unmarshal(rust[key], &actual); err != nil {
			t.Fatalf("Rust task-view %s: %v", key, err)
		}
		if err := json.Unmarshal(expected[key], &want); err != nil {
			t.Fatalf("Go task-view %s: %v", key, err)
		}
		if !reflect.DeepEqual(actual, want) {
			t.Errorf("task-view %s: Rust=%v Go=%v", key, actual, want)
		}
	}
	managedMarker := sessionListProjection(rust)
	managedMarker["boss_managed"] = json.RawMessage(`true`)
	managedMarker["updated_at"] = json.RawMessage(`30`)
	payload = send("00000000-0000-4000-8000-000000000013", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{managedMarker}})
	rows = payload["sessions"].([]any)
	if len(rows) != 1 {
		t.Fatalf("managed marker save: %+v", payload)
	}
	rustData, _ = json.Marshal(rows[0])
	var managed sessionFields
	if err := json.Unmarshal(rustData, &managed); err != nil {
		t.Fatal(err)
	}
	if !metadataBool(managed, "boss_managed") {
		t.Fatal("managed marker not applied")
	}
	full := cloneSession(managed)
	full["updated_at"] = json.RawMessage(`40`)
	full["queued_messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000023","content":"new user","created_at":4},{"id":"00000000-0000-4000-8000-000000000024","content":"stale agent","created_at":5,"source":{"agent":{"sentBy":null}}}]`)
	expected, applied, err = mergeExistingSessionSave(managed, full, sessionSaveContext{taskViews: true})
	if err != nil || !applied {
		t.Fatalf("managed save: %v %v", applied, err)
	}
	payload = send("00000000-0000-4000-8000-000000000014", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{full}})
	rows = payload["sessions"].([]any)
	if len(rows) != 1 {
		t.Fatalf("managed save: %+v", payload)
	}
	rustData, _ = json.Marshal(rows[0])
	rust = nil
	if err := json.Unmarshal(rustData, &rust); err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{"queued_messages", "messages", "boss_managed", "updated_at", "metadata_revision"} {
		var actual, want any
		if err := json.Unmarshal(rust[key], &actual); err != nil {
			t.Fatalf("Rust managed %s: %v", key, err)
		}
		if err := json.Unmarshal(expected[key], &want); err != nil {
			t.Fatalf("Go managed %s: %v", key, err)
		}
		if !reflect.DeepEqual(actual, want) {
			t.Errorf("managed %s: Rust=%v Go=%v", key, actual, want)
		}
	}
	fresh := cloneSession(old)
	fresh["id"] = json.RawMessage(`"00000000-0000-4000-8000-000000000090"`)
	fresh["title"] = json.RawMessage(`"new task"`)
	fresh["created_at"] = json.RawMessage(`45`)
	fresh["updated_at"] = json.RawMessage(`46`)
	fresh["metadata_revision"] = json.RawMessage(`4`)
	fresh["history_generation"] = json.RawMessage(`2`)
	fresh["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000091","role":"user","content":"new work","created_at":45,"streaming":false}]`)
	delete(fresh, "queued_messages")
	newSave, err := prepareNewSessionSave(fresh)
	if err != nil || newSave == nil || newSave.write == nil {
		t.Fatalf("Go new session: %+v %v", newSave, err)
	}
	newCommand := map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{fresh}}
	commandJSON, err := json.Marshal(newCommand)
	if err != nil {
		t.Fatal(err)
	}
	decodedSave, err := DecodeSessionSaveInput(commandJSON)
	if err != nil || len(decodedSave.Sessions) != 1 {
		t.Fatalf("Go could not decode Rust-compatible session: %+v %v", decodedSave, err)
	}
	payload = send("00000000-0000-4000-8000-000000000018", newCommand)
	if rows = payload["sessions"].([]any); len(rows) != 1 {
		t.Fatalf("Rust new session: %+v", payload)
	}
	goDB, goConn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer goDB.Close()
	defer goConn.Close()
	if _, err := ApplyMigrations(context.Background(), goConn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	if _, err := goConn.ExecContext(context.Background(), "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err := newSave.write.Write(context.Background(), goConn); err != nil {
		t.Fatal(err)
	}
	if _, err := goConn.ExecContext(context.Background(), "COMMIT"); err != nil {
		t.Fatal(err)
	}
	rustDB, rustConn := sqliteConn(t, filepath.Join(root, "app.db"))
	defer rustDB.Close()
	defer rustConn.Close()
	const newID = "00000000-0000-4000-8000-000000000090"
	rustRows, err := querySessionColumns(context.Background(), rustConn, newID)
	if err != nil || len(rustRows) != 1 {
		t.Fatalf("Rust new columns: %+v %v", rustRows, err)
	}
	goRows, err := querySessionColumns(context.Background(), goConn, newID)
	if err != nil || len(goRows) != 1 {
		t.Fatalf("Go new columns: %+v %v", goRows, err)
	}
	rustProjection, err := ProjectSession(rustRows[0])
	if err != nil {
		t.Fatal(err)
	}
	goProjection, err := ProjectSession(goRows[0])
	if err != nil || !reflect.DeepEqual(rustProjection, goProjection) {
		t.Fatalf("new session projection: Rust=%+v Go=%+v error=%v", rustProjection, goProjection, err)
	}
	encodedProjection, err := json.Marshal(goProjection)
	if err != nil {
		t.Fatal(err)
	}
	var goSkeleton sessionFields
	if err := json.Unmarshal(encodedProjection, &goSkeleton); err != nil {
		t.Fatal(err)
	}
	goDetail, err := HydrateStoredSession(context.Background(), goConn, goSkeleton)
	if err != nil {
		t.Fatal(err)
	}
	encodedRust, err := json.Marshal(rows[0])
	if err != nil {
		t.Fatal(err)
	}
	var rustDetail sessionFields
	if err := json.Unmarshal(encodedRust, &rustDetail); err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{"id", "title", "metadata_revision", "history_generation", "messages", "turns", "transcript_blocks"} {
		var actual, want any
		if err := json.Unmarshal(rustDetail[key], &actual); err != nil {
			t.Fatalf("Rust new detail %s: %v", key, err)
		}
		if err := json.Unmarshal(goDetail[key], &want); err != nil {
			t.Fatalf("Go new detail %s: %v", key, err)
		}
		if !reflect.DeepEqual(actual, want) {
			t.Errorf("new detail %s: Rust=%v Go=%v", key, actual, want)
		}
	}
	invalidSession := cloneSession(fresh)
	invalidSession["status"] = json.RawMessage(`null`)
	invalidCommands := []map[string]any{
		{"type": "saveTaskState", "projects": []any{}, "sessions": []any{}},
		{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": nil},
		{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{invalidSession}},
		{"type": "saveTaskState", "projects": []any{map[string]any{"id": project, "name": "p", "path": "/p", "bookmark": []int{256}}}, "liveSessionIds": []any{}, "sessions": []any{}},
		{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{}, "sessionTails": []any{map[string]any{"sessionId": task, "messagesFrom": uint64(4294967296), "transcriptBlocksFrom": 0, "prefixSignature": 0}}},
		{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{}, "sessionTails": nil},
	}
	for i, command := range invalidCommands {
		raw, err := json.Marshal(command)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := DecodeSessionSaveInput(raw); err == nil {
			t.Fatalf("Go accepted invalid save %d", i)
		}
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", 100+i)
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": task, "runtimeId": task, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := ws.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] == "response" && response["requestId"] == requestID {
				if response["outcome"].(map[string]any)["status"] != "error" {
					t.Fatalf("Rust accepted invalid save %d: %+v", i, response)
				}
				break
			}
		}
	}
	oldProject := Project{ID: "00000000-0000-4000-8000-000000000201", Name: "old projectless", Path: filepath.Join(root, ".goddard", "projects", "old"), CreatedAt: 1}
	recentProject := Project{ID: "00000000-0000-4000-8000-000000000202", Name: "recent projectless", Path: filepath.Join(root, ".goddard", "projects", "recent"), CreatedAt: uint64(time.Now().Unix())}
	beforeProjects, err := LoadProjects(context.Background(), rustConn)
	if err != nil {
		t.Fatal(err)
	}
	projectPlan, err := prepareProjectSave(beforeProjects, []Project{oldProject, recentProject}, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := projectPlan.pruneUnusedProjectless(NewProjectlessStore(filepath.Join(root, ".goddard", "projects")), nil, uint64(time.Now().Unix())); err != nil {
		t.Fatal(err)
	}
	send("00000000-0000-4000-8000-000000000203", map[string]any{"type": "saveTaskState", "projects": []any{oldProject, recentProject}, "liveSessionIds": []any{}, "sessions": []any{}})
	rustProjects, err := LoadProjects(context.Background(), rustConn)
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(projectPlan.projects, rustProjects) {
		t.Fatalf("project pruning: Go=%+v Rust=%+v", projectPlan.projects, rustProjects)
	}
}
