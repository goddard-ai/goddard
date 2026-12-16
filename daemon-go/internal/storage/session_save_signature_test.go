package storage

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestSavedDetailPrefixSignatureAgainstRust(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	root := t.TempDir()
	seedProjectDatabase(t, root)
	db, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	const task = "00000000-0000-4000-8000-000000000001"
	const coldTask = "00000000-0000-4000-8000-000000000031"
	const project = "67e55044-10b1-426f-9247-bb680e5fe0c8"
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, task, project, "test", "codex", "idle", 1, 2); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, coldTask, project, "cold", "codex", "idle", 1, 2); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(context.Background(), `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, "00000000-0000-4000-8000-000000000032", coldTask, 0, "user", "stored", 1, 0); err != nil {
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
	case <-time.After(15 * time.Second):
		t.Fatal("daemon readiness timed out")
	}
	if address == "" {
		t.Fatal("daemon did not start")
	}
	ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	_ = ws.SetReadDeadline(time.Now().Add(15 * time.Second))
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
	projected, err := ProjectSession(SessionColumns{ID: coldTask, ProjectID: project, Title: "cold", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2})
	if err != nil {
		t.Fatal(err)
	}
	raw, _ := json.Marshal(projected)
	var cold sessionFields
	if err := json.Unmarshal(raw, &cold); err != nil {
		t.Fatal(err)
	}
	coldInput := cloneSession(cold)
	delete(coldInput, "detail_loaded")
	coldInput["updated_at"] = json.RawMessage(`3`)
	coldInput["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000033","role":"user","content":"cold replacement","created_at":3,"streaming":false}]`)
	badEmptyTail := SessionSaveTail{SessionID: coldTask, PrefixSignature: 1}
	goRoot := t.TempDir()
	seedProjectDatabase(t, goRoot)
	goDB, goConn := sqliteConn(t, filepath.Join(goRoot, "app.db"))
	defer goDB.Close()
	defer goConn.Close()
	if _, err := goConn.ExecContext(context.Background(), `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, coldTask, project, "cold", "codex", "idle", 1, 2); err != nil {
		t.Fatal(err)
	}
	if _, err := goConn.ExecContext(context.Background(), `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, "00000000-0000-4000-8000-000000000032", coldTask, 0, "user", "stored", 1, 0); err != nil {
		t.Fatal(err)
	}
	goLive, err := LoadLiveSessions(context.Background(), goDB)
	if err != nil {
		t.Fatal(err)
	}
	coordinatorPlan, err := goLive.prepareTaskStateSave(context.Background(), &SessionSaveInput{Sessions: []map[string]json.RawMessage{coldInput}, Tails: []SessionSaveTail{badEmptyTail}}, nil, NewProjectlessStore(filepath.Join(goRoot, ".goddard", "projects")), uint64(time.Now().Unix()))
	if err != nil {
		t.Fatal(err)
	}
	coordinatorReply, err := goLive.commitTaskStateSave(context.Background(), coordinatorPlan)
	if err != nil || len(coordinatorReply) != 1 {
		t.Fatalf("Go coordinator save: %+v %v", coordinatorReply, err)
	}
	hydrations := 0
	coldPlan, err := planSessionSavesWithHydration(&SessionSaveInput{Sessions: []map[string]json.RawMessage{coldInput}, Tails: []SessionSaveTail{badEmptyTail}}, map[string]sessionFields{coldTask: cold}, nil, nil, nil, func(snapshot sessionFields) (sessionFields, error) {
		hydrations++
		delete(snapshot, "detail_loaded")
		snapshot["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000032","role":"user","content":"stored","created_at":1,"streaming":false}]`)
		return snapshot, nil
	})
	if err != nil || len(coldPlan.changes) != 1 || hydrations != 1 {
		t.Fatalf("cold plan: %+v, hydrations %d, %v", coldPlan, hydrations, err)
	}
	coldSaved := send("00000000-0000-4000-8000-000000000034", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{coldInput}, "sessionTails": []any{map[string]any{"sessionId": coldTask, "messagesFrom": 0, "transcriptBlocksFrom": 0, "prefixSignature": 1}}})["sessions"].([]any)
	raw, _ = json.Marshal(coldSaved[0])
	var coldRust sessionFields
	if err := json.Unmarshal(raw, &coldRust); err != nil {
		t.Fatal(err)
	}
	goCold, err := savedObjects(coldPlan.changes[0].Candidate, "messages")
	if err != nil {
		t.Fatal(err)
	}
	rustCold, err := savedObjects(coldRust, "messages")
	if err != nil {
		t.Fatal(err)
	}
	if len(goCold) != 1 || len(rustCold) != 1 || metadataString(goCold[0], "content") != "cold replacement" || metadataString(rustCold[0], "content") != "cold replacement" {
		t.Fatalf("cold empty prefix: Go %v Rust %v", goCold, rustCold)
	}
	coordinatorMessages, err := savedObjects(coordinatorReply[0], "messages")
	if err != nil || len(coordinatorMessages) != 1 || metadataString(coordinatorMessages[0], "content") != metadataString(rustCold[0], "content") || metadataString(coordinatorReply[0], "title") != metadataString(coldRust, "title") {
		t.Fatalf("coordinated save differs from Rust: Go %+v Rust %+v error %v", coordinatorReply[0], coldRust, err)
	}
	row := send("00000000-0000-4000-8000-000000000010", map[string]any{"type": "hydrateSession", "sessionId": task})["session"]
	raw, _ = json.Marshal(row)
	var session sessionFields
	if err := json.Unmarshal(raw, &session); err != nil {
		t.Fatal(err)
	}
	session["updated_at"] = json.RawMessage(`10`)
	session["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000021","turn_id":"00000000-0000-4000-8000-000000000022","role":"user","content":"<hello>\u2028","notice":{"type":"providerSwitched","from":"codex","to":"claude","restarted":true},"display_content":"visible","attachments":[{"path":"/tmp/<a>","mention":"a","name":"a","is_dir":false,"is_image":true,"blob_reference":"blob","pasted_text_preview":"text","session_id":"00000000-0000-4000-8000-000000000023"}],"sent_by_task":"00000000-0000-4000-8000-000000000024","hidden":true,"report_trigger":{"eventId":"00000000-0000-4000-8000-000000000025","employee":"00000000-0000-4000-8000-000000000026","employeeName":"a","jobTitle":"b","kind":"finished","boundary":"opening","referenceContext":{"projectRoot":"/p","worktree":"/w"}},"reference_context":{"projectRoot":"/p","worktree":"/w"},"created_at":123,"streaming":true}]`)
	session["transcript_blocks"] = json.RawMessage(`[{"after_message":1,"turn_id":"00000000-0000-4000-8000-000000000022","content":{"kind":"activities","data":[{"id":"00000000-0000-4000-8000-000000000027","source_id":"source","kind":"tool","title":"<tool>","title_i18n":{"key":"work","args":{"z":"last","a":"first"}},"tool_name":"tool","mcp_server":"server","detail":"detail","arguments":"args","output":"out","output_truncated":true,"image_urls":["img1","img2"],"failed":true,"complete":true,"file_changes":[{"path":"a","additions":2,"deletions":1,"status":"modified","diff":"patch"}],"display_target":"target","display_description":"description","reasoning":{"content":"thinking","started_at_ms":2,"finished_at_ms":3}}]}}]`)
	command := func(s sessionFields) map[string]any {
		return map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{s}}
	}
	saved := send("00000000-0000-4000-8000-000000000011", command(session))["sessions"].([]any)
	raw, _ = json.Marshal(saved[0])
	var base sessionFields
	if err := json.Unmarshal(raw, &base); err != nil {
		t.Fatal(err)
	}
	messages, err := savedObjects(base, "messages")
	if err != nil || len(messages) != 1 {
		t.Fatalf("base messages: %v %v", messages, err)
	}
	blocks, err := savedObjects(base, "transcript_blocks")
	if err != nil || len(blocks) != 1 {
		t.Fatalf("base blocks: %v %v", blocks, err)
	}
	sig, err := savedDetailPrefixSignature(messages, blocks)
	if err != nil {
		t.Fatal(err)
	}
	tail := cloneSession(base)
	tail["updated_at"] = json.RawMessage(`11`)
	tail["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000028","role":"assistant","content":"suffix","created_at":124,"streaming":false}]`)
	tail["transcript_blocks"] = json.RawMessage(`[]`)
	goResult, err := spliceSavedTail(tail, SessionSaveTail{SessionID: task, MessagesFrom: 1, TranscriptBlocksFrom: 1, PrefixSignature: sig}, map[string]sessionFields{task: base}, nil)
	if err != nil {
		t.Fatal(err)
	}
	goJoined, err := savedObjects(goResult, "messages")
	if err != nil || len(goJoined) != 2 {
		t.Fatalf("Go splice: %s %v", goResult["messages"], err)
	}
	planned, err := planSessionSaves(&SessionSaveInput{Sessions: []map[string]json.RawMessage{tail}, Tails: []SessionSaveTail{{SessionID: task, MessagesFrom: 1, TranscriptBlocksFrom: 1, PrefixSignature: sig}}}, map[string]sessionFields{task: base}, nil, nil, nil)
	if err != nil || len(planned.changes) != 1 {
		t.Fatalf("Go save plan: %+v %v", planned, err)
	}
	goJoined, err = savedObjects(planned.changes[0].Candidate, "messages")
	if err != nil || len(goJoined) != 2 || metadataString(goJoined[1], "content") != "suffix" {
		t.Fatalf("Go planned tail: %+v %v", goJoined, err)
	}
	c := command(tail)
	c["sessionTails"] = []any{map[string]any{"sessionId": task, "messagesFrom": 1, "transcriptBlocksFrom": 1, "prefixSignature": sig}}
	got := send("00000000-0000-4000-8000-000000000012", c)["sessions"].([]any)
	raw, _ = json.Marshal(got[0])
	var result sessionFields
	if err := json.Unmarshal(raw, &result); err != nil {
		t.Fatal(err)
	}
	joined, err := savedObjects(result, "messages")
	if err != nil || len(joined) != 2 || metadataString(joined[1], "content") != "suffix" {
		t.Fatalf("Rust rejected signature %d: %s %v", sig, result["messages"], err)
	}
	bad := cloneSession(result)
	bad["updated_at"] = json.RawMessage(`12`)
	bad["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000029","role":"assistant","content":"must not appear","created_at":125,"streaming":false}]`)
	bad["transcript_blocks"] = json.RawMessage(`[]`)
	badCommand := command(bad)
	badCommand["sessionTails"] = []any{map[string]any{"sessionId": task, "messagesFrom": 1, "transcriptBlocksFrom": 1, "prefixSignature": sig ^ 1}}
	rejected := send("00000000-0000-4000-8000-000000000013", badCommand)["sessions"].([]any)
	raw, _ = json.Marshal(rejected[0])
	var after sessionFields
	if err := json.Unmarshal(raw, &after); err != nil {
		t.Fatal(err)
	}
	joined, err = savedObjects(after, "messages")
	if err != nil || len(joined) != 2 || metadataString(joined[1], "content") != "suffix" {
		t.Fatalf("Rust accepted incorrect signature: %s %v", after["messages"], err)
	}
	blocks, err = savedObjects(after, "transcript_blocks")
	if err != nil {
		t.Fatal(err)
	}
	combined, err := savedDetailPrefixSignature(joined, blocks)
	if err != nil {
		t.Fatal(err)
	}
	minimal := cloneSession(after)
	minimal["updated_at"] = json.RawMessage(`13`)
	minimal["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000030","role":"user","content":"second suffix","created_at":126,"streaming":false}]`)
	minimal["transcript_blocks"] = json.RawMessage(`[]`)
	minimalCommand := command(minimal)
	minimalCommand["sessionTails"] = []any{map[string]any{"sessionId": task, "messagesFrom": 2, "transcriptBlocksFrom": 1, "prefixSignature": combined}}
	accepted := send("00000000-0000-4000-8000-000000000014", minimalCommand)["sessions"].([]any)
	raw, _ = json.Marshal(accepted[0])
	var last sessionFields
	if err := json.Unmarshal(raw, &last); err != nil {
		t.Fatal(err)
	}
	joined, err = savedObjects(last, "messages")
	if err != nil || len(joined) != 3 || metadataString(joined[2], "content") != "second suffix" {
		t.Fatalf("Rust rejected mixed default and populated fields: %s %v", last["messages"], err)
	}
	archived := cloneSession(last)
	archived["archived_at"] = json.RawMessage(`15`)
	archived["updated_at"] = json.RawMessage(`15`)
	newChild := cloneSession(last)
	const childID = "00000000-0000-4000-8000-000000000035"
	newChild["id"] = json.RawMessage(`"` + childID + `"`)
	newChild["side_chat_of"] = json.RawMessage(`"` + task + `"`)
	newChild["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000036","role":"user","content":"child","created_at":1,"streaming":false}]`)
	newChild["transcript_blocks"] = json.RawMessage(`[]`)
	archivePlan, err := planSessionSaves(&SessionSaveInput{Sessions: []map[string]json.RawMessage{archived, newChild}}, map[string]sessionFields{task: last}, nil, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	cascade, err := planSessionSaveCascade(archivePlan)
	if err != nil || len(cascade.ids) != 1 || cascade.ids[0] != childID || len(cascade.discarded) != 1 {
		t.Fatalf("Go archive cascade: %+v %v", cascade, err)
	}
	archiveReply := send("00000000-0000-4000-8000-000000000037", map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{archived, newChild}})["sessions"].([]any)
	if len(archiveReply) != 1 || archiveReply[0].(map[string]any)["id"] != task {
		t.Fatalf("Rust archive cascade reply: %+v", archiveReply)
	}
	checkDB, checkConn := sqliteConn(t, filepath.Join(root, "app.db"))
	defer checkDB.Close()
	defer checkConn.Close()
	var count int
	if err := checkConn.QueryRowContext(context.Background(), `SELECT count(*) FROM sessions WHERE id=?`, childID).Scan(&count); err != nil || count != 0 {
		t.Fatalf("Rust persisted cascaded child: %d %v", count, err)
	}
	unnamed := cloneSession(newChild)
	const unnamedID = "00000000-0000-4000-8000-000000000038"
	unnamed["id"] = json.RawMessage(`"` + unnamedID + `"`)
	delete(unnamed, "side_chat_of")
	unnamed["workspace"] = json.RawMessage(`{"kind":"worktree","path":"/repo/work"}`)
	unnamed["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000039","role":"user","content":"work","created_at":1,"streaming":false}]`)
	unnamedCommand := map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{unnamed}}
	wire, err := json.Marshal(unnamedCommand)
	if err != nil {
		t.Fatal(err)
	}
	decoded, err := DecodeSessionSaveInput(wire)
	if err != nil {
		t.Fatal(err)
	}
	unnamedRust := send("00000000-0000-4000-8000-000000000040", unnamedCommand)["sessions"].([]any)
	if len(unnamedRust) != 1 {
		t.Fatalf("unnamed worktree reply: %+v", unnamedRust)
	}
	var goWorkspace map[string]any
	if err := json.Unmarshal(decoded.Sessions[0]["workspace"], &goWorkspace); err != nil {
		t.Fatal(err)
	}
	rustWorkspace := unnamedRust[0].(map[string]any)["workspace"].(map[string]any)
	if goWorkspace["name"] != rustWorkspace["name"] {
		t.Fatalf("worktree name: Go=%v Rust=%v", goWorkspace["name"], rustWorkspace["name"])
	}
	worktreePlan, err := goLive.prepareTaskStateSave(context.Background(), decoded, nil, NewProjectlessStore(filepath.Join(goRoot, ".goddard", "projects")), uint64(time.Now().Unix()))
	if err != nil {
		t.Fatal(err)
	}
	worktreeReply, err := goLive.commitTaskStateSave(context.Background(), worktreePlan)
	if err != nil || len(worktreeReply) != 1 {
		t.Fatalf("Go unnamed worktree save: %+v %v", worktreeReply, err)
	}
	var savedWorkspace map[string]any
	if err := json.Unmarshal(worktreeReply[0]["workspace"], &savedWorkspace); err != nil {
		t.Fatal(err)
	}
	if savedWorkspace["name"] != rustWorkspace["name"] {
		t.Fatalf("saved worktree name: Go=%v Rust=%v", savedWorkspace["name"], rustWorkspace["name"])
	}
	invalid := []struct{ field, value string }{
		{"metadata_revision", `null`}, {"history_generation", `-1`}, {"title", `false`},
		{"workspace", `{"kind":"worktree","path":3}`}, {"workspace_move", `{"from":"a"}`},
		{"side_chat_of", `"bad-id"`}, {"provider", `"unknown"`}, {"pending_model_switch", `{}`},
		{"runtime_mode", `"unknown"`}, {"environment", `null`}, {"config_activation", `{}`},
		{"route_decision", `{}`}, {"phase", `"unknown"`}, {"status", `null`},
		{"created_at", `-1`}, {"archived_at", `false`}, {"work_activity", `{}`},
		{"incognito", `null`}, {"planning", `{}`}, {"provider_cursor", `{"provider":"codex","threadId":3}`},
		{"suspended_provider_sessions", `[{}]`}, {"available_commands", `[{}]`}, {"thread_goal", `{}`},
		{"context_usage", `{}`}, {"runtime_event_cursor", `{}`}, {"messages", `[{}]`},
		{"transcript_blocks", `[{}]`}, {"turns", `[{}]`}, {"queued_messages", `[{}]`}, {"detail_loaded", `null`},
	}
	for i, item := range invalid {
		session := cloneSession(unnamed)
		session[item.field] = json.RawMessage(item.value)
		command := map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{session}}
		encoded, err := json.Marshal(command)
		if err != nil {
			t.Fatal(err)
		}
		_, goErr := DecodeSessionSaveInput(encoded)
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", 400+i)
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": task, "runtimeId": task, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var response map[string]any
			if err := ws.ReadJSON(&response); err != nil {
				t.Fatal(err)
			}
			if response["type"] == "response" && response["requestId"] == id {
				rustRejected := response["outcome"].(map[string]any)["status"] != "ok"
				if (goErr != nil) != rustRejected {
					t.Errorf("%s %s: Go error=%v Rust outcome=%v", item.field, item.value, goErr, response["outcome"])
				}
				if !rustRejected {
					t.Errorf("test case %s %s was accepted by Rust", item.field, item.value)
				}
				break
			}
		}
	}
}

func TestSavedDetailPrefixSignatureEmpty(t *testing.T) {
	signature, err := savedDetailPrefixSignature(nil, nil)
	if err != nil || signature != 0 {
		t.Fatalf("empty prefix = %d, %v", signature, err)
	}
}
