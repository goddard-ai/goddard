package backend

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestClaudeNativeForkMatchesRust(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	dir := filepath.Join(root, "projects", "fixture")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	a := "11111111-1111-4111-8111-111111111111"
	progress := "22222222-2222-4222-8222-222222222222"
	reply := "33333333-3333-4333-8333-333333333333"
	source := fmt.Sprintf(`{"type":"user","uuid":%q,"message":{"content":"first"},"teamName":"remove"}
{"type":"progress","uuid":%q,"parentUuid":%q}
{"type":"assistant","uuid":%q,"parentUuid":%q,"logicalParentUuid":%q,"message":{"content":"reply"}}
{"type":"user","uuid":"after","parentUuid":%q,"message":{"content":"later"}}
{"type":"content-replacement","sessionId":%q,"replacements":[{"text":"replacement"}]}
`, a, progress, a, reply, progress, a, reply, fixtureID)
	path := filepath.Join(dir, fixtureID+".jsonl")
	if err := os.WriteFile(path, []byte(source), 0600); err != nil {
		t.Fatal(err)
	}
	payload := map[string]any{"provider": "claude", "session_id": fixtureID, "turn_count": 1, "title": " Branch "}
	cmd := map[string]any{"type": "forkProviderSession", "request": payload}
	raw, _ := json.Marshal(cmd)
	if _, err := b.Handle(t.Context(), transport.Request{Command: raw}, fixtureID); err == nil {
		t.Fatal("agent could fork a session")
	}
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	run := func(client *websocket.Conn) []map[string]any {
		result := request(client, 3991, cmd)["result"].(map[string]any)
		cursor := result["cursor"].(map[string]any)
		ids := result["messageIds"].(map[string]any)
		id := cursor["sessionId"].(string)
		if result["sourceResumeAt"] != reply || cursor["resumeAt"] != ids[reply] || id == fixtureID || len(ids) != 3 {
			t.Fatalf("fork result mismatch: %v", result)
		}
		fork := filepath.Join(dir, id+".jsonl")
		info, err := os.Stat(fork)
		if err != nil || info.Mode().Perm() != 0600 {
			t.Fatal("fork must be owner-only")
		}
		data, err := os.ReadFile(fork)
		if err != nil {
			t.Fatal(err)
		}
		var rows []map[string]any
		for _, line := range strings.Split(strings.TrimSpace(string(data)), "\n") {
			var row map[string]any
			if json.Unmarshal([]byte(line), &row) != nil || row["sessionId"] != id {
				t.Fatal("invalid fork record")
			}
			for _, key := range []string{"uuid", "parentUuid", "logicalParentUuid"} {
				for old, newID := range ids {
					if row[key] == newID {
						row[key] = old
					}
				}
			}
			if len(rows) >= 2 {
				delete(row, "uuid")
			}
			delete(row, "timestamp")
			delete(row, "sessionId")
			rows = append(rows, row)
		}
		if len(rows) != 4 || rows[1]["parentUuid"] != a || rows[1]["logicalParentUuid"] != a || rows[3]["customTitle"] != "Branch" {
			t.Fatalf("wrong fork rows: %v", rows)
		}
		return rows
	}
	if !reflect.DeepEqual(run(goClient), run(rustClient)) {
		t.Fatal("Claude fork files differ")
	}
	data, err := os.ReadFile(path)
	if err != nil || string(data) != source {
		t.Fatal("fork modified source")
	}
}

func TestMuseNativeForkMatchesRust(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	payload := map[string]any{"provider": "muse", "binary": filepath.Join(root, "muse"), "turn_count": 2, "session_id": "fork"}
	cmd := map[string]any{"type": "forkProviderSession", "request": payload}
	got, want := request(goClient, 3992, cmd), request(rustClient, 3992, cmd)
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("Muse fork Go=%v Rust=%v", got, want)
	}
	for _, count := range []int{0, 3} {
		payload["turn_count"] = count
		raw, _ := json.Marshal(cmd)
		if _, err := b.Handle(t.Context(), transport.Request{Command: raw}, ""); err == nil {
			t.Fatal("invalid Muse fork allowed")
		}
	}
}

func TestOpenCodeNativeForkMatchesRust(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	setupOpenCodeSessions(t, root)
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	payload := map[string]any{"provider": "openCode", "binary": filepath.Join(root, "opencode"), "turn_count": 1, "session_id": "ses_native"}
	cmd := map[string]any{"type": "forkProviderSession", "request": payload}
	got, want := request(goClient, 3993, cmd), request(rustClient, 3993, cmd)
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("OpenCode fork Go=%v Rust=%v", got, want)
	}
}

func TestAmpNativeForkMatchesRust(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	for count := 0; count <= 2; count++ {
		payload := map[string]any{"provider": "amp", "binary": filepath.Join(root, "amp"), "cwd": root, "turn_count": count, "thread_id": "T-1"}
		cmd := map[string]any{"type": "forkProviderSession", "request": payload}
		got, want := request(goClient, 3994+count, cmd), request(rustClient, 3994+count, cmd)
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("Amp fork Go=%v Rust=%v", got, want)
		}
	}
}

func TestCursorNativeForkMatchesRust(t *testing.T) {
	b, _, _ := nativeSessionFixture(t)
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(t.Context(), db)
	if err != nil {
		t.Fatal(err)
	}
	row, err := live.Hydrate(t.Context(), fixtureID)
	if err != nil {
		t.Fatal(err)
	}
	row["provider"] = json.RawMessage(`"cursor"`)
	row["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000021","role":"user","turn_id":"00000000-0000-4000-8000-000000000009","content":"a < b","created_at":1,"streaming":false},{"id":"00000000-0000-4000-8000-000000000022","turn_id":"00000000-0000-4000-8000-000000000009","role":"system","content":"hidden","created_at":1,"streaming":false}]`)
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	for count := 0; count <= 1; count++ {
		payload := map[string]any{"provider": "cursor", "source": row, "turn_count": count}
		cmd := map[string]any{"type": "forkProviderSession", "request": payload}
		got, want := request(goClient, 3997+count, cmd), request(rustClient, 3997+count, cmd)
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("Cursor fork Go=%v Rust=%v", got, want)
		}
	}
}

func TestGrokNativeForkMatchesRust(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	dir := filepath.Join(root, "grok-home", "sessions", "workspace")
	source := filepath.Join(dir, fixtureID)
	if err := os.MkdirAll(source, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(source, "summary.json"), []byte("{}"), 0600); err != nil {
		t.Fatal(err)
	}
	const program = `#!/usr/bin/env python3
import sys,os,json,uuid
assert sys.argv[1:]==["agent","--always-approve","--no-leader","stdio"]
for line in sys.stdin:
    req=json.loads(line)
    if req["method"]=="initialize":
        result={"protocolVersion":1}
    else:
        assert req["method"]=="_x.ai/session/fork"
        params=req["params"]
        assert params["sourceCwd"]==params["newCwd"]
        if os.environ.get("TEST_GROK_REUSE"):
            print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":{"newSessionId":params["sourceSessionId"]}}),flush=True)
            continue
        id=str(uuid.uuid4())
        path=os.path.join(os.environ["GROK_HOME"],"sessions","workspace",id)
        os.mkdir(path)
        with open(os.path.join(path,"summary.json"),"w") as f:
            json.dump({"info":{"id":id}},f)
        with open(os.path.join(path,"chat_history.jsonl"),"w") as f:
            for value in [{"type":"user","prompt_index":0},{"type":"user"},{"type":"assistant"},{"type":"user","prompt_index":1}]:
                print(json.dumps(value,separators=(",",":")),file=f)
        with open(os.path.join(path,"updates.jsonl"),"w") as f:
            for kind in ["user_message_chunk","agent_message_chunk","user_message_chunk"]:
                print(json.dumps({"params":{"update":{"sessionUpdate":kind}}},separators=(",",":")),file=f)
        result={"newSessionId":id}
    print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":result}),flush=True)
`
	binary := filepath.Join(root, "grok-fork")
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	payload := map[string]any{"provider": "grok", "binary": binary, "cwd": root, "turn_count": 1, "session_id": fixtureID}
	cmd := map[string]any{"type": "forkProviderSession", "request": payload}
	run := func(client *websocket.Conn) []string {
		result := request(client, 3999, cmd)["result"].(map[string]any)
		cursor := result["cursor"].(map[string]any)
		path := filepath.Join(dir, cursor["sessionId"].(string))
		var data []string
		for _, file := range []string{"chat_history.jsonl", "updates.jsonl", "summary.json"} {
			raw, err := os.ReadFile(filepath.Join(path, file))
			if err != nil {
				t.Fatal(err)
			}
			if file == "summary.json" {
				var counts struct {
					Messages int `json:"num_messages"`
					Chat     int `json:"num_chat_messages"`
				}
				if json.Unmarshal(raw, &counts) != nil || counts.Messages != 2 || counts.Chat != 3 {
					t.Fatal("incorrect Grok summary counts")
				}
			} else {
				data = append(data, string(raw))
			}
		}
		return data
	}
	if !reflect.DeepEqual(run(goClient), run(rustClient)) {
		t.Fatal("Grok fork boundaries diverged")
	}
	// A provider returning the original ID must never truncate the source.
	t.Setenv("TEST_GROK_REUSE", "1")
	if _, err := b.forkGrokSession(t.Context(), binary, root, fixtureID, 0); err == nil {
		t.Fatal("accepted reused source ID")
	}
	if data, err := os.ReadFile(filepath.Join(source, "summary.json")); err != nil || string(data) != "{}" {
		t.Fatal("source altered")
	}
}

func TestCopilotNativeForkMatchesRust(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	dir := filepath.Join(root, "session-state", "source")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "events.jsonl"), []byte(`{"type":"user.message","id":"first"}
{"type":"user.message","agentId":"sub","id":"ignore"}
{"type":"user.message","id":"second"}
`), 0600); err != nil {
		t.Fatal(err)
	}
	binary := filepath.Join(root, "copilot-test")
	const program = `#!/usr/bin/env python3
import json,sys
assert sys.argv[1:]==["--server","--stdio","--no-auto-update"]
while True:
    line=sys.stdin.buffer.readline()
    if not line: break
    n=int(line.decode().split(":")[1])
    while sys.stdin.buffer.readline().strip(): pass
    req=json.loads(sys.stdin.buffer.read(n))
    method=req["method"]
    if method=="connect": result={"ok":True,"protocolVersion":3,"version":"fixture"}
    elif method=="sessions.fork":
        assert req["params"]=={"sessionId":"source","toEventId":"second","name":"branch"}
        result={"sessionId":"new-copilot"}
    elif method=="runtime.shutdown": result={}
    else: raise AssertionError(method)
    raw=json.dumps({"jsonrpc":"2.0","id":req["id"],"result":result}).encode()
    sys.stdout.buffer.write(("Content-Length: %d\r\n\r\n"%len(raw)).encode()+raw)
    sys.stdout.buffer.flush()
    if method=="runtime.shutdown": break
`
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	payload := map[string]any{"provider": "copilot", "binary": binary, "cwd": root, "turn_count": 1, "session_id": "source", "title": "branch"}
	cmd := map[string]any{"type": "forkProviderSession", "request": payload}
	got, want := request(goClient, 4000, cmd), request(rustClient, 4000, cmd)
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("Copilot fork Go=%v Rust=%v", got, want)
	}
}
