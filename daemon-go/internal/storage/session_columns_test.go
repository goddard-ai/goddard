package storage

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"github.com/gorilla/websocket"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"testing"
	"time"
)

func TestLoadSessionColumnsWithoutTranscriptHydration(t *testing.T) {
	root := t.TempDir()
	seedProjectDatabase(t, root)
	_, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	ctx := context.Background()
	const id = "00000000-0000-4000-8000-000000000001"
	const project = "67e55044-10b1-426f-9247-bb680e5fe0c8"
	_, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at,auto_title,pinned_at,workspace,agent_rename_allowed,boss_managed,metadata_revision,history_generation,task_configuration) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)`, id, project, "Task", "codex", "idle", 10, 20, "Auto", 25, `{"kind":"worktree","path":"/work/task"}`, 1, 1, 3, 4, `{"type":"configuration"}`)
	if err != nil {
		t.Fatal(err)
	}
	// A malformed detail blob remains untouched and is not needed for list reads.
	if _, err = conn.ExecContext(ctx, `INSERT INTO session_details(session_id,data) VALUES(?,?)`, id, "invalid detail"); err != nil {
		t.Fatal(err)
	}
	rows, err := LoadSessionColumns(ctx, conn)
	if err != nil || len(rows) != 1 {
		t.Fatalf("rows %+v %v", rows, err)
	}
	row := rows[0]
	if row.ID != id || row.ProjectID != project || row.Title != "Task" || row.Provider != "codex" || row.Status != "idle" || row.MetadataRevision != 3 || row.HistoryGeneration != 4 || !row.AgentRenameAllowed || !row.BossManaged || row.PinnedAt == nil || *row.PinnedAt != 25 || row.Workspace == nil || row.TaskConfiguration == nil {
		t.Fatalf("row %+v", row)
	}
	var detail string
	if err = conn.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, id).Scan(&detail); err != nil || detail != "invalid detail" {
		t.Fatalf("detail changed %q %v", detail, err)
	}
}
func TestLoadSessionColumnsSkipsMalformedIdentityAndRevision(t *testing.T) {
	root := t.TempDir()
	seedProjectDatabase(t, root)
	_, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	ctx := context.Background()
	for _, item := range []struct {
		id       string
		revision int
	}{{"bad", 0}, {"00000000-0000-4000-8000-000000000001", -1}} {
		if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at,metadata_revision) VALUES(?,?,?,?,?,?,?,?)`, item.id, "67e55044-10b1-426f-9247-bb680e5fe0c8", "x", "codex", "idle", 0, 0, item.revision); err != nil {
			t.Fatal(err)
		}
	}
	rows, err := LoadSessionColumns(ctx, conn)
	if err != nil || len(rows) != 0 {
		t.Fatalf("invalid rows %+v %v", rows, err)
	}
}

func TestSessionColumnsAgreeWithRustList(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon executable")
	}
	root := t.TempDir()
	seedProjectDatabase(t, root)
	db, dbConn := sqliteConn(t, filepath.Join(root, "app.db"))
	ctx := context.Background()
	const id = "00000000-0000-4000-8000-000000000001"
	const project = "67e55044-10b1-426f-9247-bb680e5fe0c8"
	if _, err := dbConn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at,auto_title,pinned_at,metadata_revision,history_generation,workspace,task_configuration) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)`, id, project, "Task", "codex", "idle", 10, 20, "Auto", 25, 3, 4, `{ "kind":"worktree", "path":"/fixture/task" }`, `{"type":"configuration","configuration":{"provider":"claude","options":{"mode":"plan","model":"fixture","reasoningEffort":"high","serviceTier":"fast","contextWindow":"1m"}},"auto_route":true,"route_decision":{"target":{"provider":"openCode2","model":"fixture-route","effort":"high"},"class":"routine","appliedClass":"demanding","classConfidence":0.8,"phased":true,"reason":"class-map","backend":"typeSafe","evalLatencyMs":123}}`); err != nil {
		t.Fatal(err)
	}
	if _, err := dbConn.ExecContext(ctx, `UPDATE sessions SET planning=?,runtime_event_cursor=?,config_activation=?,work_activity=? WHERE id=?`,
		`{"planFile":"plans/test.md","idea":"Plan","label":{"key":"plan.label","args":{"name":"Example"}},"finalizedAt":123}`,
		`{"runtime_id":"00000000000040008000000000000003","epoch":"00000000-0000-4000-8000-000000000004","sequence":12}`,
		`{"generation":3,"revision":9}`,
		`{"at":456,"landed":true,"land_conflict":"resolving"}`, id); err != nil {
		t.Fatal(err)
	}
	const invalidID = "00000000-0000-4000-8000-000000000002"
	invalidConfig := `{"type":"configuration","configuration":{"provider":"claude","options":{"mode":"auto"}},"auto_route":true,"auto_route":false}`
	if _, err := dbConn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at,task_configuration,config_activation,workspace) VALUES(?,?,?,?,?,?,?,?,?,?)`, invalidID, project, "Malformed", "codex", "idle", 11, 21, invalidConfig, `{"generation":1,"generation":2,"revision":3}`, `{"kind":"worktree","path":"/first","path":"/second"}`); err != nil {
		t.Fatal(err)
	}
	if _, err := dbConn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, "00000000-0000-4000-8000-000000000005", project, "Invalid provider", "unknown", "idle", 12, 22); err != nil {
		t.Fatal(err)
	}
	const activityID = "00000000-0000-4000-8000-000000000006"
	detail, err := ProjectSession(SessionColumns{ID: id, ProjectID: project, Title: "Task", Provider: "codex", Status: "idle", CreatedAt: 10, UpdatedAt: 20, HistoryGeneration: 4})
	if err != nil {
		t.Fatal(err)
	}
	detail["messages"] = []any{map[string]any{"id": "00000000000040008000000000000019", "role": "assistant", "content": "obsolete embedded message", "created_at": 1, "streaming": false}}
	detail["metadata_revision"] = 2
	detail["auto_title"] = "Auto"
	detail["auto_title_is_prompt"] = true
	detail["boss_managed"] = true
	detail["config_activation"] = map[string]any{"generation": 2, "revision": 10}
	detail["planning"] = map[string]any{"planFile": "other.md", "idea": "other", "label": map[string]any{"key": "other"}, "finalizedAt": 456}
	detail["sandboxed"] = true
	detail["workspace"] = map[string]any{"kind": "worktree", "path": "/fixture/other", "adoptedBy": "00000000000040008000000000000012", "borrowed": true}
	detail["context_usage"] = map[string]any{"tokens": 900, "window": 2048}
	detail["runtime_event_cursor"] = map[string]any{"runtime_id": "00000000000040008000000000000003", "epoch": "00000000000040008000000000000004", "sequence": 13}

	detail["turns"] = []any{map[string]any{"id": "00000000000040008000000000000018", "turn_count": 1, "status": "completed", "started_at": 12, "checkpoint": map[string]any{"turn_count": 1, "git_ref": "refs/waku/test", "status": "ready", "created_at": 13, "files": []any{map[string]any{"path": "a", "additions": 2, "deletions": 1}}}}}

	detail["provider_cursor"] = map[string]any{"provider": "openCode2", "sessionId": "session-old", "directory": "/work/tree"}
	detail["suspended_provider_sessions"] = []any{map[string]any{"provider": "amp", "cursor": map[string]any{"provider": "amp", "threadId": "thread-old", "forkContext": "context"}, "boundary": map[string]any{"messages": 2, "blocks": 1}}}

	detail["queued_messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000011", "content": "already delivered", "created_at": 1}, map[string]any{"id": "00000000000040008000000000000017", "content": "pending", "created_at": 2, "source": map[string]any{"agent": map[string]any{"sentBy": "00000000000040008000000000000012"}}, "configuration": map[string]any{"provider": "openCode2", "options": map[string]any{"mode": "plan", "model": "model"}}, "attachments": []any{map[string]any{"path": "/tmp/a", "mention": "a", "name": "a", "is_dir": false, "is_image": true}}, "outcome_reminder": []any{map[string]any{"task_id": "00000000000040008000000000000012", "unattended_since": 5, "last_activity_at": 6}}, "durable": true}}
	detail["transcript_blocks"] = []any{map[string]any{"after_message": 0, "turn_id": nil, "content": map[string]any{"kind": "activities", "data": []any{map[string]any{"id": activityID, "kind": "command", "title": "test", "complete": true, "title_i18n": map[string]any{"key": "test.title", "args": map[string]string{"name": "example"}}, "image_urls": []string{"waku-blob:example.png"}, "file_changes": []any{map[string]any{"path": "a.go", "status": "modified", "additions": 2, "diff": "+x"}}, "display_target": "example", "output_truncated": true}}}}}
	encodedDetail, err := json.Marshal(detail)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := dbConn.ExecContext(ctx, `INSERT INTO session_details(session_id,data,tool_text_fields) VALUES(?,?,?)`, id, string(encodedDetail), 1); err != nil {
		t.Fatal(err)
	}
	if _, err := dbConn.ExecContext(ctx, `INSERT INTO transcript_payloads(session_id,entry_id,field,revision,fingerprint,bytes,content) VALUES(?,?,?,?,?,?,?)`, id, activityID, "output", 1, 0, 6, []byte("result")); err != nil {
		t.Fatal(err)
	}
	invalidDetail := map[string]any{"id": invalidID, "project_id": project, "title": "Malformed", "provider": "codex", "status": "idle", "runtime_mode": "autoAcceptEdits", "created_at": 11, "updated_at": 21, "provider_cursor": map[string]any{"provider": "codex", "threadId": 123}}
	badDetail, err := json.Marshal(invalidDetail)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := dbConn.ExecContext(ctx, `INSERT INTO session_details(session_id,data) VALUES(?,?)`, invalidID, string(badDetail)); err != nil {
		t.Fatal(err)
	}
	for _, message := range []struct {
		id, role, attachments, atoms, notice, trigger, reference string
		position                                                 int
	}{
		{"00000000000040008000000000000011", "user", `[{"path":"/tmp/a","mention":"a","name":"a","is_dir":false,"is_image":true,"session_id":"00000000000040008000000000000012"}]`, `[{"label":"chip","payload":"body","session_id":"00000000000040008000000000000012"}]`, `{"type":"status","kind":"goal"}`, `{"eventId":"00000000000040008000000000000013","employee":"00000000000040008000000000000012","employeeName":"A","jobTitle":"B","kind":"finished","boundary":"opening","referenceContext":{"projectRoot":"/work"}}`, `{"projectRoot":"/work","worktree":"/tree"}`, 1},
		{"00000000-0000-4000-8000-000000000014", "assistant", `[{"path":"bad"}]`, `[{"label":"missing payload"}]`, `{"type":"status","kind":"future"}`, `{"kind":"future"}`, `{"projectRoot":5}`, 2},
		{"00000000-0000-4000-8000-000000000015", "system", `[]`, `[]`, `{"type":"transferReceived","peerName":"P","title":"T","path":"/a","isDir":true,"isImage":false,"sizeBytes":9}`, `null`, `null`, 3},
		{"00000000-0000-4000-8000-000000000016", "unknown", `[]`, `[]`, `null`, `null`, `null`, 4},
	} {
		if _, err := dbConn.ExecContext(ctx, `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming,attachments,atoms,notice,report_trigger,reference_context) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)`, message.id, id, message.position, message.role, "content", 42, 0, message.attachments, message.atoms, message.notice, message.trigger, message.reference); err != nil {
			t.Fatal(err)
		}
	}
	dbConn.Close()
	db.Close()
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=session-test-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	ready := make(chan string, 1)
	go func() {
		var value struct {
			Address string `json:"address"`
		}
		if json.NewDecoder(bufio.NewReader(stdout)).Decode(&value) != nil {
			ready <- ""
			return
		}
		ready <- value.Address
	}()
	var address string
	select {
	case address = <-ready:
		if address == "" {
			t.Fatal("daemon failed to initialize")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("readiness timed out")
	}
	ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	_ = ws.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err := ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "session-test-token", "clientId": id}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err := ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello %v %v", hello, err)
	}
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "loadTaskState"}}); err != nil {
		t.Fatal(err)
	}
	var response struct {
		Type    string `json:"type"`
		Outcome struct {
			Status  string `json:"status"`
			Payload struct {
				Sessions []json.RawMessage `json:"sessions"`
			} `json:"payload"`
		} `json:"outcome"`
	}
	for {
		if err := ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		if response.Type == "response" {
			break
		}
	}
	goDB, goConn := sqliteConn(t, filepath.Join(root, "app.db"))
	catalog, err := LoadCatalog(ctx, goConn)
	if err != nil || len(catalog.Projects) != 1 || len(catalog.Sessions) != 2 || response.Outcome.Status != "ok" || len(response.Outcome.Payload.Sessions) != 2 {
		t.Fatalf("catalog=%+v response=%+v error=%v", catalog, response, err)
	}
	for i, projected := range catalog.Sessions {
		encoded, err := json.Marshal(projected)
		if err != nil {
			t.Fatal(err)
		}
		var rustValue, goValue any
		if err = json.Unmarshal(response.Outcome.Payload.Sessions[i], &rustValue); err != nil {
			t.Fatal(err)
		}
		if err = json.Unmarshal(encoded, &goValue); err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(rustValue, goValue) {
			t.Fatalf("Rust %s Go %s", response.Outcome.Payload.Sessions[i], encoded)
		}
	}

	stored, err := LoadDetailRows(ctx, goConn, id)
	if err != nil || stored == nil {
		t.Fatalf("detail rows: %+v %v", stored, err)
	}
	restored, err := RestoreDetailText(stored)
	if err != nil {
		t.Fatal(err)
	}
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": invalidID, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "hydrateSession", "sessionId": id}}); err != nil {
		t.Fatal(err)
	}
	var hydration struct {
		Type    string `json:"type"`
		Outcome struct {
			Status  string `json:"status"`
			Payload struct {
				Session json.RawMessage `json:"session"`
			} `json:"payload"`
		} `json:"outcome"`
	}
	for {
		if err := ws.ReadJSON(&hydration); err != nil {
			t.Fatal(err)
		}
		if hydration.Type == "response" {
			break
		}
	}
	var rustSession struct {
		Messages         []json.RawMessage `json:"messages"`
		TranscriptBlocks []struct {
			Content struct {
				Data []struct {
					Output string `json:"output"`
				} `json:"data"`
			} `json:"content"`
		} `json:"transcript_blocks"`
	}
	if err := json.Unmarshal(hydration.Outcome.Payload.Session, &rustSession); err != nil {
		t.Fatal(err)
	}
	decodedMessages := DecodeStoredMessages(stored.Messages)
	encodedMessages, err := json.Marshal(decodedMessages)
	if err != nil {
		t.Fatal(err)
	}
	var rustMessages, goMessages any
	rustJSON, err := json.Marshal(rustSession.Messages)
	if err != nil {
		t.Fatal(err)
	}
	if json.Unmarshal(rustJSON, &rustMessages) != nil || json.Unmarshal(encodedMessages, &goMessages) != nil || !reflect.DeepEqual(rustMessages, goMessages) {
		t.Fatalf("message mismatch: Rust %s Go %s", rustJSON, encodedMessages)
	}
	encodedSkeleton, err := json.Marshal(catalog.Sessions[0])
	if err != nil {
		t.Fatal(err)
	}
	var skeletonFields, rustFields map[string]json.RawMessage
	if json.Unmarshal(encodedSkeleton, &skeletonFields) != nil || json.Unmarshal(hydration.Outcome.Payload.Session, &rustFields) != nil {
		t.Fatal("decode merge inputs")
	}
	live := NewLiveSessions(goDB)
	if err := live.Put(skeletonFields); err != nil {
		t.Fatal(err)
	}
	merged, err := live.Hydrate(ctx, id)
	if err != nil {
		t.Fatal(err)
	}
	mergedJSON, err := json.Marshal(merged)
	if err != nil {
		t.Fatal(err)
	}
	var rustFull, goFull any
	if json.Unmarshal(hydration.Outcome.Payload.Session, &rustFull) != nil || json.Unmarshal(mergedJSON, &goFull) != nil {
		t.Fatal("decode hydrated sessions")
	}
	if !reflect.DeepEqual(rustFull, goFull) {
		t.Fatalf("full session mismatch: Rust %s Go %s", hydration.Outcome.Payload.Session, mergedJSON)
	}
	for _, key := range []string{"provider", "model", "runtime_mode", "reasoning_effort", "service_tier", "context_window", "auto_route", "route_decision", "history_generation", "metadata_revision", "workspace", "side_chat_of", "auto_title_is_prompt", "boss_managed", "config_activation", "planning", "environment", "context_usage", "runtime_event_cursor", "provider_cursor", "suspended_provider_sessions", "turns", "transcript_blocks", "messages", "queued_messages"} {
		var a, b any
		if value, exists := rustFields[key]; exists {
			if err := json.Unmarshal(value, &a); err != nil {
				t.Fatal(err)
			}
		}
		if value, exists := merged[key]; exists {
			if err := json.Unmarshal(value, &b); err != nil {
				t.Fatal(err)
			}
		}
		if !reflect.DeepEqual(a, b) {
			t.Errorf("%s: Rust %s Go %s", key, rustFields[key], merged[key])
		}
	}
	var goDetail struct {
		TranscriptBlocks []struct {
			Content struct {
				Data []struct {
					Output string `json:"output"`
				} `json:"data"`
			} `json:"content"`
		} `json:"transcript_blocks"`
	}
	if err := json.Unmarshal(restored, &goDetail); err != nil {
		t.Fatal(err)
	}
	if hydration.Outcome.Status != "ok" || len(rustSession.TranscriptBlocks) != 1 || len(rustSession.TranscriptBlocks[0].Content.Data) != 1 || len(goDetail.TranscriptBlocks) != 1 || len(goDetail.TranscriptBlocks[0].Content.Data) != 1 || rustSession.TranscriptBlocks[0].Content.Data[0].Output != "result" || goDetail.TranscriptBlocks[0].Content.Data[0].Output != "result" {
		t.Fatalf("Rust hydration %+v Go %s", hydration, restored)
	}

	invalidRows, err := LoadDetailRows(ctx, goConn, invalidID)
	if err != nil || invalidRows == nil {
		t.Fatalf("invalid detail rows: %+v %v", invalidRows, err)
	}
	var invalidFields map[string]json.RawMessage
	if err := json.Unmarshal([]byte(invalidRows.Data), &invalidFields); err != nil {
		t.Fatal(err)
	}
	if _, err := normalizeProviderCursors(invalidFields); err == nil {
		t.Fatal("invalid provider cursor accepted")
	}
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000099", "sessionId": invalidID, "runtimeId": id, "command": map[string]any{"type": "hydrateSession", "sessionId": invalidID}}); err != nil {
		t.Fatal(err)
	}
	var invalidHydration struct {
		Type    string `json:"type"`
		Outcome struct {
			Status string `json:"status"`
		} `json:"outcome"`
	}
	for {
		if err := ws.ReadJSON(&invalidHydration); err != nil {
			t.Fatal(err)
		}
		if invalidHydration.Type == "response" {
			break
		}
	}
	if invalidHydration.Outcome.Status != "error" {
		t.Fatalf("Rust accepted invalid cursor: %+v", invalidHydration)
	}

	invalidDetail["provider_cursor"] = nil
	invalidDetail["workspace_move"] = map[string]any{"from": "/a", "to": "/b", "crossRepo": nil}
	badDetail, err = json.Marshal(invalidDetail)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := goConn.ExecContext(ctx, `UPDATE session_details SET data=? WHERE session_id=?`, string(badDetail), invalidID); err != nil {
		t.Fatal(err)
	}
	if _, err := decodeDetailFields(badDetail); err == nil {
		t.Fatal("invalid workspace move accepted")
	}
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000098", "sessionId": invalidID, "runtimeId": id, "command": map[string]any{"type": "hydrateSession", "sessionId": invalidID}}); err != nil {
		t.Fatal(err)
	}
	for {
		if err := ws.ReadJSON(&invalidHydration); err != nil {
			t.Fatal(err)
		}
		if invalidHydration.Type == "response" {
			break
		}
	}
	if invalidHydration.Outcome.Status != "error" {
		t.Fatalf("Rust accepted invalid workspace move: %+v", invalidHydration)
	}

	invalidDetail["workspace_move"] = nil
	invalidDetail["messages"] = []any{map[string]any{"id": "00000000000040008000000000000019", "role": "assistant", "content": "missing streaming", "created_at": 1}}
	badDetail, err = json.Marshal(invalidDetail)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := goConn.ExecContext(ctx, `UPDATE session_details SET data=? WHERE session_id=?`, string(badDetail), invalidID); err != nil {
		t.Fatal(err)
	}
	if _, err := decodeDetailFields(badDetail); err == nil {
		t.Fatal("invalid embedded message accepted")
	}
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000097", "sessionId": invalidID, "runtimeId": id, "command": map[string]any{"type": "hydrateSession", "sessionId": invalidID}}); err != nil {
		t.Fatal(err)
	}
	for {
		if err := ws.ReadJSON(&invalidHydration); err != nil {
			t.Fatal(err)
		}
		if invalidHydration.Type == "response" {
			break
		}
	}
	if invalidHydration.Outcome.Status != "error" {
		t.Fatalf("Rust accepted invalid embedded message: %+v", invalidHydration)
	}

	invalidDetail["messages"] = []any{}
	badDetail, err = json.Marshal(invalidDetail)
	if err != nil {
		t.Fatal(err)
	}
	badDetail = bytes.Replace(badDetail, []byte(`"Malformed"`), []byte(`"\ud800"`), 1)
	if _, err := goConn.ExecContext(ctx, `UPDATE session_details SET data=? WHERE session_id=?`, string(badDetail), invalidID); err != nil {
		t.Fatal(err)
	}
	if _, err := decodeDetailFields(badDetail); err == nil {
		t.Fatal("invalid Unicode accepted")
	}
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000096", "sessionId": invalidID, "runtimeId": id, "command": map[string]any{"type": "hydrateSession", "sessionId": invalidID}}); err != nil {
		t.Fatal(err)
	}
	for {
		if err := ws.ReadJSON(&invalidHydration); err != nil {
			t.Fatal(err)
		}
		if invalidHydration.Type == "response" {
			break
		}
	}
	if invalidHydration.Outcome.Status != "error" {
		t.Fatalf("Rust accepted invalid Unicode: %+v", invalidHydration)
	}
	validDetail, err := json.Marshal(invalidDetail)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := goConn.ExecContext(ctx, `UPDATE session_details SET data=CAST(? AS BLOB) WHERE session_id=?`, string(validDetail), invalidID); err != nil {
		t.Fatal(err)
	}
	if _, err := LoadDetailRows(ctx, goConn, invalidID); err == nil {
		t.Fatal("BLOB detail accepted")
	}
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000095", "sessionId": invalidID, "runtimeId": id, "command": map[string]any{"type": "hydrateSession", "sessionId": invalidID}}); err != nil {
		t.Fatal(err)
	}
	for {
		if err := ws.ReadJSON(&invalidHydration); err != nil {
			t.Fatal(err)
		}
		if invalidHydration.Type == "response" {
			break
		}
	}
	if invalidHydration.Outcome.Status != "error" {
		t.Fatalf("Rust accepted BLOB detail: %+v", invalidHydration)
	}

	unknownBad := append(append([]byte(nil), validDetail[:len(validDetail)-1]...), []byte(`,"future":"\ud800"}`)...)
	if _, err := goConn.ExecContext(ctx, `UPDATE session_details SET data=? WHERE session_id=?`, string(unknownBad), invalidID); err != nil {
		t.Fatal(err)
	}
	if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000094", "sessionId": invalidID, "runtimeId": id, "command": map[string]any{"type": "hydrateSession", "sessionId": invalidID}}); err != nil {
		t.Fatal(err)
	}
	for {
		if err := ws.ReadJSON(&invalidHydration); err != nil {
			t.Fatal(err)
		}
		if invalidHydration.Type == "response" {
			break
		}
	}
	if invalidHydration.Outcome.Status != "ok" {
		t.Fatalf("Rust rejected ignored unknown field: %+v", invalidHydration)
	}
	if _, err := decodeDetailFields(unknownBad); err != nil {
		t.Fatalf("Go rejected ignored unknown field: %v", err)
	}

}
