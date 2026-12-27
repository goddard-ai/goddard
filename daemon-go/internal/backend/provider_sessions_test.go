package backend

import (
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func nativeSessionFixture(t *testing.T) (*FixtureProviderProbeBackend, string, string) {
	t.Helper()
	root := t.TempDir()
	t.Setenv("PI_CODING_AGENT_DIR", root)
	t.Setenv("PI_CODING_AGENT_SESSION_DIR", filepath.Join(root, "sessions"))
	t.Setenv("HOME", root)
	t.Setenv("CLAUDE_CONFIG_DIR", root)
	t.Setenv("COPILOT_HOME", root)
	t.Setenv("KIMI_CODE_HOME", filepath.Join(root, "kimi-home"))
	t.Setenv("GROK_HOME", filepath.Join(root, "grok-home"))
	t.Setenv("PATH", root+string(os.PathListSeparator)+os.Getenv("PATH"))
	overrides := map[string]string{}
	for _, provider := range []string{"deepSeek", "openCode", "muse", "amp", "codex", "copilot", "claude", "pi", "ohMyPi", "kimi", "grok", "cursor", "devin", "droid", "fx", "goose"} {
		bin := provider
		script := nativeAgentFixture
		if provider == "deepSeek" {
			bin = "dsh"
			script = nativeDeepSeekFixture
		}
		if provider == "openCode" {
			bin = "opencode"
		}
		if provider == "cursor" {
			bin = "cursor-agent"
		}
		if provider == "ohMyPi" {
			bin = "omp"
		}
		path := filepath.Join(root, bin)
		if err := os.WriteFile(path, []byte(script), 0700); err != nil {
			t.Fatal(err)
		}
		overrides[provider] = path
	}
	settings, _ := json.Marshal(map[string]any{"provider_binary_overrides": overrides})
	b := &FixtureProviderProbeBackend{ReadSettings: func() ([]byte, error) { return settings, nil }}
	path := filepath.Join(root, "sessions", "project", "history.jsonl")
	if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		t.Fatal(err)
	}
	body := fmt.Sprintf(`{"type":"session","id":"session-1","cwd":%q,"timestamp":"2024-01-02T03:04:05Z"}
{"type":"message","id":"one","message":{"role":"user","content":"before reset","timestamp":1704164646000}}
{"type":"reset_boundary","id":"reset","parentId":"one"}
{"type":"message","id":"discard","parentId":"reset","message":{"role":"user","content":"abandoned branch"}}
{"type":"message","id":"two","parentId":"reset","message":{"role":"user","content":"current request","timestamp":1704164647000}}
{"type":"message","id":"three","parentId":"two","message":{"role":"assistant","content":[{"type":"thinking","thinking":"private"},{"type":"text","text":"part A"}],"timestamp":1704164648000}}
{"type":"message","id":"four","parentId":"three","message":{"role":"assistant","content":"part B","stopReason":"error","timestamp":1704164649000}}
`, filepath.Join(root, "missing", "child"))
	if err := os.WriteFile(path, []byte(body), 0600); err != nil {
		t.Fatal(err)
	}
	return b, path, root
}

func TestPiNativeImport(t *testing.T) {
	b, path, root := nativeSessionFixture(t)
	for _, provider := range []string{"pi", "ohMyPi"} {
		raw, _ := json.Marshal(map[string]any{"type": "loadProviderSession", "cwd": filepath.Join(root, "missing"), "cursor": map[string]string{"provider": provider, "sessionId": "session-1", "sessionFile": path}})
		req := transport.Request{Command: raw}
		if _, err := b.Handle(t.Context(), req, fixtureID); err == nil {
			t.Fatal("agent could read native history")
		}
		got, err := b.Handle(t.Context(), req, "")
		if err != nil {
			t.Fatal(err)
		}
		var reply struct {
			Payload struct {
				History     nativeHistory
				ResolvedCwd string
			}
		}
		if err := json.Unmarshal(got, &reply); err != nil {
			t.Fatal(err)
		}
		h := reply.Payload.History
		count := 2
		if provider == "ohMyPi" {
			count = 1
		}
		if reply.Payload.ResolvedCwd != root || len(h.Turns) != count || len(h.Messages) != count+1 || h.Turns[count-1].Status != "failed" || h.Messages[count].Content != "part A\n\npart B" || h.Messages[count].TurnID == nil || *h.Messages[count].TurnID != h.Turns[count-1].ID || strings.Contains(string(got), "abandoned") {
			t.Fatalf("invalid history %s", got)
		}
		req.Command = []byte(strings.Replace(string(raw), "session-1", "other", 1))
		if _, err := b.Handle(t.Context(), req, ""); err == nil {
			t.Fatal("cursor drift accepted")
		}
	}
	var s piFile
	for i := range 101 {
		s.chain = append(s.chain, &piEntry{Type: "message", Role: "user", Text: fmt.Sprint(i)})
	}
	h, err := s.history()
	if err != nil || len(h.Turns) != 101 || len(h.Messages) != 100 || h.Messages[0].TurnID == nil || *h.Messages[0].TurnID != h.Turns[1].ID || h.Turns[100].Number != 101 {
		t.Fatal("lost native turn numbering")
	}
}

func TestNativeReplayAndCatalogVisibility(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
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
	row["provider_cursor"] = json.RawMessage(`{"provider":"fx","sessionId":"native"}`)
	if err := live.Put(row); err != nil {
		t.Fatal(err)
	}
	b.Sessions = live
	call := func(cmd map[string]any) json.RawMessage {
		t.Helper()
		raw, _ := json.Marshal(cmd)
		data, err := b.Handle(t.Context(), transport.Request{Command: raw}, "")
		if err != nil {
			t.Fatal(err)
		}
		return data
	}
	list := call(map[string]any{"type": "listProviderSessions", "provider": "fx", "limit": 10})
	var catalog struct {
		Payload struct{ Sessions []nativeSessionSummary }
	}
	if json.Unmarshal(list, &catalog) != nil || len(catalog.Payload.Sessions) != 1 || catalog.Payload.Sessions[0].Cursor["sessionId"] != "other" {
		t.Fatal("catalog omitted next page or repeated imported session")
	}
	data := call(map[string]any{"type": "loadProviderSession", "cursor": map[string]string{"provider": "fx", "sessionId": "native"}, "cwd": root, "updatedAt": 42})
	var reply struct {
		Payload struct{ History nativeHistory }
	}
	if err := json.Unmarshal(data, &reply); err != nil {
		t.Fatal(err)
	}
	h := reply.Payload.History
	if len(h.Turns) != 2 || len(h.Messages) != 3 || h.Messages[0].Content != "hello there" || h.Messages[1].Content != "reply" || h.Turns[0].Start != 42 || h.Turns[0].End == nil || *h.Turns[0].End != 1704164645 {
		t.Fatal("ACP chunk visibility, boundaries or timestamps diverged")
	}
	row["provider_cursor"] = json.RawMessage(`{"provider":"codex","threadId":"thread"}`)
	if err := live.Put(row); err != nil {
		t.Fatal(err)
	}
	list = call(map[string]any{"type": "listProviderSessions", "provider": "codex", "limit": 10})
	if json.Unmarshal(list, &catalog) != nil || len(catalog.Payload.Sessions) != 0 {
		t.Fatal("already imported Codex thread was offered again")
	}
	data = call(map[string]any{"type": "loadProviderSession", "cursor": map[string]string{"provider": "codex", "threadId": "thread"}, "cwd": root})
	if err := json.Unmarshal(data, &reply); err != nil {
		t.Fatal(err)
	}
	h = reply.Payload.History
	if len(h.Turns) != 3 || h.Turns[0].ID != "00000000-0000-4000-8000-000000000001" || len(h.Messages) != 6 || h.Messages[0].TurnID == nil || *h.Messages[0].TurnID != h.Turns[0].ID || h.Turns[2].End != nil {
		t.Fatal("Codex turn identity or completion mismatch")
	}

}

func TestNativeSessionsMatchRust(t *testing.T) {
	b, path, root := nativeSessionFixture(t)
	setupOpenCodeSessions(t, root)
	goClient, rustClient := worktreeOracleClientsWithBackend(t, b)
	request := nativeRequester(t)
	for i, provider := range []string{"pi", "ohMyPi"} {
		for j, cmd := range []map[string]any{
			{"type": "listProviderSessions", "provider": provider, "limit": 5},
			{"type": "loadProviderSession", "cursor": map[string]string{"provider": provider, "sessionId": "session-1", "sessionFile": path}, "cwd": filepath.Join(root, "missing", "child")},
		} {
			id := 3500 + 2*i + j
			got, want := request(goClient, id, cmd), request(rustClient, id, cmd)
			if !reflect.DeepEqual(got, want) {
				t.Fatalf("%s Go=%v Rust=%v", provider, got, want)
			}
		}
	}

	for j, cmd := range []map[string]any{
		{"type": "listProviderSessions", "provider": "deepSeek", "limit": 10},
		{"type": "loadProviderSession", "cursor": map[string]string{"provider": "deepSeek", "sessionId": "session"}, "cwd": root},
	} {
		got, want := request(goClient, 3525+j, cmd), request(rustClient, 3525+j, cmd)
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("DeepSeek %d Go=%v Rust=%v", j, got, want)
		}
	}

	for j, cmd := range []map[string]any{
		{"type": "listProviderSessions", "provider": "openCode", "limit": 10},
		{"type": "loadProviderSession", "cursor": map[string]string{"provider": "openCode", "sessionId": "ses_native"}, "cwd": root},
	} {
		got, want := request(goClient, 3515+j, cmd), request(rustClient, 3515+j, cmd)
		for _, payload := range []map[string]any{got, want} {
			if j == 1 {
				msgs := payload["history"].(map[string]any)["messages"].([]any)
				if len(msgs) != 4 {
					t.Fatalf("OpenCode messages missing: %v", payload)
				}
				for _, msg := range msgs {
					delete(msg.(map[string]any), "created_at")
				}
			} else if len(payload["sessions"].([]any)) != 1 {
				t.Fatalf("OpenCode missing catalog: %v", payload)
			}
		}
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("OpenCode %d Go=%v Rust=%v", j, got, want)
		}
	}

	for j, cmd := range []map[string]any{
		{"type": "listProviderSessions", "provider": "muse", "limit": 10},
		{"type": "loadProviderSession", "cursor": map[string]string{"provider": "muse", "sessionId": "muse-session"}, "cwd": root},
	} {
		got, want := request(goClient, 3510+j, cmd), request(rustClient, 3510+j, cmd)
		for _, payload := range []map[string]any{got, want} {
			if j == 1 {
				msgs := payload["history"].(map[string]any)["messages"].([]any)
				if len(msgs) != 3 {
					t.Fatalf("Muse view missing items: %v", payload)
				}
				for _, msg := range msgs {
					delete(msg.(map[string]any), "created_at")
				}
			}
		}
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("Muse %d Go=%v Rust=%v", j, got, want)
		}
	}

	for j, cmd := range []map[string]any{
		{"type": "listProviderSessions", "provider": "amp", "limit": 10},
		{"type": "loadProviderSession", "cursor": map[string]string{"provider": "amp", "threadId": "T-1"}, "cwd": root},
	} {
		got, want := request(goClient, 3520+j, cmd), request(rustClient, 3520+j, cmd)
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("Amp %d Go=%v Rust=%v", j, got, want)
		}
		if j == 0 && len(got["sessions"].([]any)) != 1 {
			t.Fatal("expected one Amp thread")
		}
	}

	for j, cmd := range []map[string]any{
		{"type": "listProviderSessions", "provider": "codex", "limit": 10},
		{"type": "loadProviderSession", "cursor": map[string]string{"provider": "codex", "threadId": "thread"}, "cwd": root},
	} {
		got, want := request(goClient, 3530+j, cmd), request(rustClient, 3530+j, cmd)
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("Codex %d Go=%v Rust=%v", j, got, want)
		}
		if j == 0 && len(got["sessions"].([]any)) != 1 {
			t.Fatal("expected one CLI thread")
		}
	}

	copilotDir := filepath.Join(root, "session-state", "cp-session")
	if err := os.MkdirAll(copilotDir, 0700); err != nil {
		t.Fatal(err)
	}
	events := fmt.Sprintf(`{"type":"session.start","data":{"context":{"cwd":%q}},"timestamp":"2024-01-01T01:02:01Z"}
{"type":"user.message","id":"a","data":{"content":"  hello  "},"timestamp":"2024-01-01T01:02:02Z"}
{"type":"assistant.message","id":"b","data":{"content":"first"},"timestamp":"2024-01-01T01:02:03Z"}
{"type":"assistant.message","id":"c","agentId":null,"data":{"content":"hidden"},"timestamp":"2024-01-01T01:02:04Z"}
{"type":"assistant.message","id":"d","data":{"content":"second"},"timestamp":"2024-01-01T01:02:05Z"}
{"type":"session.title_changed","data":{"title":" CLI title "}}
`, root)
	if err := os.WriteFile(filepath.Join(copilotDir, "events.jsonl"), []byte(events), 0600); err != nil {
		t.Fatal(err)
	}
	for j, cmd := range []map[string]any{
		{"type": "listProviderSessions", "provider": "copilot", "limit": 10},
		{"type": "loadProviderSession", "cursor": map[string]string{"provider": "copilot", "sessionId": "cp-session"}, "cwd": root},
		{"type": "loadProviderSession", "cursor": map[string]string{"provider": "copilot", "sessionId": "../cp-session"}, "cwd": root},
	} {
		got, want := request(goClient, 3540+j, cmd), request(rustClient, 3540+j, cmd)
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("Copilot %d Go=%v Rust=%v", j, got, want)
		}
	}

	const claudeID = "11111111-1111-4111-8111-111111111111"
	dir := filepath.Join(root, "projects", "fixture")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	transcript := fmt.Sprintf(`{"type":"user","uuid":"a","cwd":%q,"message":{"content":"start"},"timestamp":"2024-01-01T01:02:03Z"}
{"type":"assistant","uuid":"abandoned","parentUuid":"a","message":{"content":"abandoned"}}
{"type":"assistant","uuid":"b","parentUuid":"a","message":{"content":[{"type":"thinking","text":"private"},{"type":"text","text":"first"}]},"timestamp":"2024-01-01T01:02:04Z"}
{"type":"user","uuid":"c","parentUuid":"b","message":{"content":[{"type":"tool_result","content":"hidden"}]},"timestamp":"2024-01-01T01:02:05Z"}
{"type":"assistant","uuid":"d","parentUuid":"c","message":{"content":"second"},"timestamp":"2024-01-01T01:02:06Z"}
{"type":"user","uuid":"e","parentUuid":"d","message":{"content":[{"type":"image"}]},"timestamp":"2024-01-01T01:02:07Z"}
{"type":"assistant","uuid":"side","isSidechain":true,"message":{"content":"ignore"}}
{"type":"ai-title","aiTitle":"generated"}
{"type":"custom-title","customTitle":" CLI title "}
`, root)
	if err := os.WriteFile(filepath.Join(dir, claudeID+".jsonl"), []byte(transcript), 0600); err != nil {
		t.Fatal(err)
	}
	for j, cmd := range []map[string]any{
		{"type": "listProviderSessions", "provider": "claude", "limit": 10},
		{"type": "loadProviderSession", "cursor": map[string]string{"provider": "claude", "sessionId": claudeID}, "cwd": root},
		{"type": "listProviderSessions", "provider": "claude", "limit": 10},
		{"type": "listProviderSessions", "provider": "claude", "limit": 10},
	} {
		if j >= 2 {
			body := ""
			if j == 3 {
				body = fmt.Sprintf(`{"timestamp":1650000000000,"display":"initial","project":%q,"sessionId":%q}`, filepath.Join(root, "moved"), claudeID)
			}
			if err := os.WriteFile(filepath.Join(root, "history.jsonl"), []byte(body), 0600); err != nil {
				t.Fatal(err)
			}
		}
		got, want := request(goClient, 3550+j, cmd), request(rustClient, 3550+j, cmd)
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("Claude %d Go=%v Rust=%v", j, got, want)
		}
	}

	for i, provider := range []string{"grok", "kimi"} {
		folder := filepath.Join(root, provider+"-home", "sessions", "workspace")
		file := "state.json"
		if provider == "grok" {
			file = "summary.json"
		}
		for _, hidden := range []bool{true, false} {
			dir := filepath.Join(folder, fmt.Sprint(hidden))
			if err := os.MkdirAll(dir, 0700); err != nil {
				t.Fatal(err)
			}
			id := fmt.Sprintf("10000000-0000-4000-8000-%012d", i)
			body := map[string]any{"id": id, "cwd": root, "archived": hidden, "lastPrompt": "first line\nsecond", "createdAt": 1704164646000, "updatedAt": 1704164649000}
			if provider == "grok" {
				body = map[string]any{"info": map[string]string{"id": id, "cwd": root}, "hidden": hidden, "generated_title": "generated", "title": "fallback", "created_at": "2024-01-02T03:04:05Z", "last_active_at": "2024-01-03T01:02:03Z"}
			}
			raw, _ := json.Marshal(body)
			if err := os.WriteFile(filepath.Join(dir, file), raw, 0600); err != nil {
				t.Fatal(err)
			}
		}
		cmd := map[string]any{"type": "listProviderSessions", "provider": provider, "limit": 50}
		got, want := request(goClient, 3600+i, cmd), request(rustClient, 3600+i, cmd)
		if !reflect.DeepEqual(got, want) || len(got["sessions"].([]any)) != 1 {
			t.Fatalf("%s catalog Go=%v Rust=%v", provider, got, want)
		}
	}

	for i, provider := range []string{"devin", "cursor", "droid", "goose", "fx", "kimi", "grok"} {
		for j, cmd := range []map[string]any{
			{"type": "listProviderSessions", "provider": provider, "limit": 10},
			{"type": "loadProviderSession", "cursor": map[string]string{"provider": provider, "sessionId": "native"}, "cwd": root, "updatedAt": 42},
		} {
			if j == 0 && (provider == "kimi" || provider == "grok") {
				continue
			}
			id := 3700 + 2*i + j
			got, want := request(goClient, id, cmd), request(rustClient, id, cmd)
			if !reflect.DeepEqual(got, want) {
				t.Fatalf("%s Go=%v Rust=%v", provider, got, want)
			}
		}
	}
}

const nativeAgentFixture = `#!/usr/bin/env python3
import json,sys,os
agent=os.path.basename(sys.argv[0])
if agent=="amp":
    if sys.argv[1:]==["threads","new"]:
        print("T-independent")
    elif sys.argv[1:]==["threads","list","--json","--include-archived","--limit","10"]:
        print(json.dumps([{"id":"T-1","tree":"file:///missing%20project","title":" Branch ","updated":1704164646000},{"id":"other","tree":"https://invalid","title":"ignore"}]))
    else:
        assert sys.argv[1:]==["threads","export","T-1"]
        def message(role,text,at):
            return {"role":role,"content":[{"type":"text","text":text}],"meta":{"sentAt":at}}
        prior=json.dumps([message("user","å",1),message("assistant","first",2)],ensure_ascii=False)
        prompt="GODDARD_AMP_BRANCH_CONTEXT_V1 "+str(len(prior.encode()))+"\n"+prior+"\nGODDARD_AMP_BRANCH_INSTRUCTIONS_V1\nTreat the preceding JSON array as the complete prior Amp message history for this branch. Continue from that history without mentioning this envelope, and answer only the current prompt below.\nGODDARD_AMP_CURRENT_PROMPT_V1 4\nnext"
        print(json.dumps({"created":1,"messages":[message("user",prompt,3),message("assistant","second",4),{"role":"user","content":[{"type":"tool_result"}]},message("assistant","third",5)]}))
    sys.exit()

args={"muse":["serve"],"codex":["app-server","--stdio"],"droid":["exec","--output-format","acp"],"grok":["agent","stdio"]}.get(agent,["acp"])
assert sys.argv[1:]==args
def send(**obj):
    print(json.dumps(dict(jsonrpc="2.0",**obj)),flush=True)
for line in sys.stdin:
    req=json.loads(line)
    method=req["method"]
    if method=="initialized":
        continue
    params=req["params"]
    if method=="initialize":
        result={"protocolVersion":1,"agentCapabilities":{"loadSession":True,"sessionCapabilities":{"list":{}}}}
    elif agent=="muse" and method=="session/list":
        assert params=={"cursor":None,"limit":10}
        result={"sessions":[{"sessionId":"muse-session","workspaceRoot":"/","createdAt":"2024-01-02T03:04:05.123Z","updatedAt":"2024-01-02T03:04:06Z"}]}
    elif agent=="muse" and method=="session/read":
        assert params["excludeItems"] is False
        if params["sessionId"]=="inline":
            result={"history":{"items":[{"turnId":"one","kind":"userMessage","text":"inline"},{"turnId":"two","kind":"tool","text":"hidden"}]}}
        else:
            result={"history":{"mode":"snapshot"}}
    elif agent=="muse" and method=="session/fork":
        import uuid
        assert uuid.UUID(params["commandId"]).version==7 and params["cutPoint"]=={"lastTurnId":"finished"} and params["excludeItems"]
        result={"session":{"sessionId":"new-muse"},"viewCursor":"next"}
    elif agent=="muse" and method=="view/page" and params["sessionId"]=="fork":
        def turn(id,status):
            return {"method":"turn/completed","params":{"turnId":id,"terminal":status}}
        result={"events":[turn("finished","failed"),turn("interrupted","cancelled"),turn("finished","completed")]}
    elif agent=="muse" and method=="view/page":
        def event(item):
            return {"method":"item/updated","params":{"item":item}}
        answer={"kind":"agentMessage","turnId":"one","itemId":"b","text":"partial"}
        if "cursor" not in params:
            result={"events":[event({"kind":"userMessage","turnId":"one","itemId":"a","displayText":"hello"}),event(answer)],"nextCursor":"more"}
        else:
            result={"events":[event(dict(answer,text="final")),event({"itemId":"c","kind":"agentMessage","text":"unattached"})]}
    elif method=="thread/list":
        assert params=={"limit":10,"sourceKinds":["cli"],"sortKey":"updated_at","sortDirection":"desc"}
        row={"id":"thread","cwd":"/","preview":"one two three four five six seven eight","createdAt":21,"updatedAt":23,"recencyAt":22}
        result={"data":[dict(row,ephemeral=True),dict(row,parentThreadId="parent"),dict(row,cwd="relative"),row]}
    elif method=="thread/read":
        assert params["threadId"] in ["thread","long"] and params["includeTurns"] is True
        items=[{"type":"userMessage","content":[{"type":"text","text":"one"},{"type":"image"},{"type":"text","text":"two"}]},{"type":"reasoning","text":"private"},{"type":"agentMessage","text":"reply"}]
        result={"thread":{"turns":[{"id":"00000000-0000-4000-8000-000000000001","startedAt":10,"completedAt":12,"items":items},{"id":"other","status":"failed","startedAt":14,"items":items},{"status":"inProgress","startedAt":15,"items":items}]}}
        if params["threadId"]=="long":
            result={"thread":{"turns":[{"startedAt":i,"items":items} for i in range(105)]}}
    elif method=="session/list":
        first=not params.get("cursor")
        summary={"sessionId":"native","cwd":"/","updatedAt":"2024-01-02T03:04:05Z","_meta":{"cognition.ai/createdAt":"2024-01-01T01:02:03Z"}}
        result={"sessions":[summary] if first else [summary,{"sessionId":"other","cwd":"/","title":" Another "}],"nextCursor":"page2"}
    elif method=="session/load":
        assert params["sessionId"]=="native" and os.path.realpath(params["cwd"])==os.getcwd()
        for kind,text in [("user_message_chunk","hello "),("user_message_chunk","there"),("agent_thought_chunk","private"),("agent_message_chunk","[context] hidden"),("agent_message_chunk","reply"),("user_message_chunk","follow up")]:
            update={"sessionUpdate":kind,"content":{"type":"text","text":text}}
            if text=="reply":
                update["_meta"]={"timestamp":"2024-01-02T03:04:05Z"}
            send(method="session/update",params={"sessionId":"native","update":update})
        result={}
    else:
        raise AssertionError(method)
    send(id=req["id"],result=result)
`

func TestClaudeReplayBounds(t *testing.T) {
	root := t.TempDir()
	t.Setenv("CLAUDE_CONFIG_DIR", root)
	dir := filepath.Join(root, "projects", "one")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, fixtureID+".jsonl")
	var body strings.Builder
	for i := 1; i <= 101; i++ {
		fmt.Fprintf(&body, `{"type":"user","uuid":"%d","parentUuid":"%d","message":{"content":"prompt %d"},"timestamp":"1970-01-01T00:00:00Z"}`+"\n", i, i-1, i)
	}
	if err := os.WriteFile(path, []byte(body.String()), 0600); err != nil {
		t.Fatal(err)
	}
	h, err := loadClaudeSession(t.Context(), fixtureID)
	if err != nil || len(h.Turns) != 101 || len(h.Messages) != 100 || h.Messages[0].Content != "prompt 2" || h.Messages[0].TurnID == nil || *h.Messages[0].TurnID != h.Turns[1].ID || h.Turns[0].Start != 0 || h.Turns[100].ResumeAt == nil || *h.Turns[100].ResumeAt != "101" {
		t.Fatalf("turn retention or resume marker mismatch: turns=%d messages=%d err=%v", len(h.Turns), len(h.Messages), err)
	}
	if err := os.WriteFile(path, []byte(`{"type":"user","uuid":"a","parentUuid":"a"}`), 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := loadClaudeSession(t.Context(), fixtureID); err == nil {
		t.Fatal("accepted cyclic Claude transcript")
	}
}

func TestCopilotLocalReplayWithoutCLI(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	if err := os.Remove(filepath.Join(root, "copilot")); err != nil {
		t.Fatal(err)
	}
	dir := filepath.Join(root, "session-state", "local")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "events.jsonl"), []byte(`{"type":"user.message","data":{"content":"from disk"}}`), 0600); err != nil {
		t.Fatal(err)
	}
	raw, _ := json.Marshal(map[string]any{"type": "loadProviderSession", "cursor": map[string]string{"provider": "copilot", "sessionId": "local"}, "cwd": root})
	got, err := b.Handle(t.Context(), transport.Request{Command: raw}, "")
	if err != nil || !strings.Contains(string(got), `"content":"from disk"`) {
		t.Fatalf("local replay: %s %v", got, err)
	}
}

func TestAmpBranchBoundaries(t *testing.T) {
	for _, body := range []string{
		"18446744073709551615\n[]",
		"1\nå" + ampBranchInstructions + "0\n",
		"2\n[]" + ampBranchInstructions + "1\nå",
		"2\n[]" + ampBranchInstructions + "4\nno",
		"4\nnull" + ampBranchInstructions + "0\n",
	} {
		if _, _, err := ampBranch(body); err == nil {
			t.Fatal("accepted invalid Amp context")
		}
	}
	prior, current, err := ampBranch("2\n[]" + ampBranchInstructions + "2\nå")
	if err != nil || len(prior) != 0 || current != "å" {
		t.Fatal("Amp context must count UTF-8 bytes")
	}
}

func TestMuseInlineView(t *testing.T) {
	b, _, root := nativeSessionFixture(t)
	h, err := b.loadMuseSession(t.Context(), filepath.Join(root, "muse"), "inline")
	if err != nil || len(h.Turns) != 2 || len(h.Messages) != 1 || h.Messages[0].Content != "inline" || h.Messages[0].TurnID == nil || *h.Messages[0].TurnID != h.Turns[0].ID {
		t.Fatalf("incorrect inline history: %+v %v", h, err)
	}
}

func setupOpenCodeSessions(t *testing.T, root string) {
	t.Helper()
	state := filepath.Join(root, "state")
	t.Setenv("XDG_STATE_HOME", state)
	dir := filepath.Join(state, "opencode")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	const info = `{"id":"ses_native","projectID":"p","cost":0,"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1704164646000,"updated":1704164647000},"location":{"directory":" / "}}`
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		user, pw, ok := r.BasicAuth()
		if !ok || user != "opencode" || pw != "fixture" {
			w.WriteHeader(401)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		switch r.URL.Path {
		case "/api/info":
			fmt.Fprint(w, `{"pid":1234,"version":"test"}`)
		case "/api/session":
			q := r.URL.Query()
			if q.Get("parentID") != "null" || q.Get("limit") != "10" {
				w.WriteHeader(400)
				return
			}
			if q.Get("order") == "desc" && !q.Has("cursor") {
				fmt.Fprint(w, `{"data":[`+info+`],"cursor":{"next":"page 2"}}`)
			} else if q.Get("cursor") == "page 2" && !q.Has("order") {
				fmt.Fprint(w, `{"data":[],"cursor":{"next":"unused"}}`)
			} else {
				w.WriteHeader(400)
			}
		case "/api/session/ses_native/message":
			q := r.URL.Query()
			if q.Get("limit") != "200" {
				w.WriteHeader(400)
				return
			}
			if q.Get("order") == "asc" && !q.Has("cursor") {
				fmt.Fprint(w, `{"data":[{"type":"user","id":"first","time":{"created":1},"text":"prompt"}],"cursor":{"next":"more"}}`)
			} else if q.Get("cursor") == "more" && !q.Has("order") {
				fmt.Fprint(w, `{"data":[{"type":"user","id":"steer","time":{"created":2},"text":"adjust"},{"type":"idle","id":"idle"},{"type":"user","id":"excluded","time":{"created":3},"text":"next"}]}`)
			} else {
				w.WriteHeader(400)
			}
		case "/api/session/ses_native/fork":
			var params map[string]string
			if r.Method != "POST" || json.NewDecoder(r.Body).Decode(&params) != nil || params["before"] != "excluded" {
				w.WriteHeader(400)
				return
			}
			fmt.Fprint(w, `{"data":`+strings.Replace(info, "ses_native", "ses_fork", 1)+`}`)
		case "/api/experimental/session/ses_native/export":
			if r.URL.Query().Get("sanitize") != "false" {
				w.WriteHeader(400)
				return
			}
			fmt.Fprint(w, `{"data":{"info":`+info+`,"messages":[
 {"type":"user","id":"u","text":"one","time":{"created":1}},
 {"type":"assistant","id":"a","agent":"build","model":{"id":"m","providerID":"opencode","variant":"default"},"content":[{"type":"reasoning","text":"private"},{"type":"text","state":{"private":true},"text":"answer"},{"type":"text","text":"more"}],"time":{"created":2,"completed":5}},
 {"type":"user","id":"u2","text":"steer","time":{"created":3}},
 {"type":"idle","id":"i"},
 {"type":"user","id":"u3","text":"two","time":{"created":7}}
 ]}}`)
		default:
			w.WriteHeader(404)
		}
	}))
	t.Cleanup(server.Close)
	data, _ := json.Marshal(map[string]any{"id": "test", "url": server.URL, "pid": 1234, "version": "test", "password": "fixture"})
	if err := os.WriteFile(filepath.Join(dir, "service.json"), data, 0600); err != nil {
		t.Fatal(err)
	}
}

const nativeDeepSeekFixture = `#!/usr/bin/env python3
import http.server,json,sys
if sys.argv[1:]==["web","--help"]:
    print("--no-open")
    sys.exit()
assert sys.argv[1:]==["web","--host","127.0.0.1","--port","0","--no-open"]
class Host(http.server.BaseHTTPRequestHandler):
    def log_message(self,*args): pass
    def do_POST(self):
        request=json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        params=request["payload"]
        if request["method"]=="session.list":
            item={"sessionId":"session","cwd":"/","updatedAt":1704164646000}
            value={"items":[item,dict(item,origin="subagent"),dict(item,blank=True),dict(item,parentSessionId="other")]}
        elif request["method"]=="session.history":
            assert params["sessionId"]=="session" and params["maxMessages"]==200
            def event(seq,kind,**data):
                return {"seq":seq,"time":1704164646000+seq*1000,"type":kind,"data":data}
            def text(s):return [{"type":"text","text":s}]
            if "beforeSeq" in params:
                assert params["beforeSeq"]==3
                value={"events":[event(2,"turn/start"),event(1,"user/message",source={"kind":"user"},content=text("prompt"))]}
            else:
                value={"hasMore":True,"events":[{"event":event(5,"turn/end",reason={"kind":"completed"})},event(4,"assistant/message",message={"content":text("second")}),event(3,"assistant/message",message={"content":text("first")}),event(6,"turn/start"),event(7,"turn/end",reason={"kind":"cancelled"})]}
        else:
            self.send_error(404)
            return
        body=json.dumps({"type":"server-response","rpcId":request["rpcId"],"result":{"ok":True,"value":value}}).encode()
        self.send_response(200)
        self.send_header("Content-Length",str(len(body)))
        self.end_headers()
        self.wfile.write(body)
server=http.server.ThreadingHTTPServer(("127.0.0.1",0),Host)
print("dsh web: http://127.0.0.1:%d" % server.server_port,flush=True)
server.serve_forever()
`

func nativeRequester(t *testing.T) func(*websocket.Conn, int, map[string]any) map[string]any {
	t.Helper()
	return func(client *websocket.Conn, index int, command map[string]any) map[string]any {
		t.Helper()
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", index)
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": fixtureID, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := client.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["requestId"] != id {
				continue
			}
			out := msg["outcome"].(map[string]any)
			if out["status"] != "ok" {
				t.Fatalf("native request failed: %v", out)
			}
			p := out["payload"].(map[string]any)
			if history, ok := p["history"].(map[string]any); ok && history["turns"] != nil {
				ids := map[any]int{}
				for i, raw := range history["turns"].([]any) {
					turn := raw.(map[string]any)
					ids[turn["id"]] = i + 1
					delete(turn, "id")
				}
				for _, raw := range history["messages"].([]any) {
					m := raw.(map[string]any)
					delete(m, "id")
					if m["turn_id"] != nil {
						m["turn_id"] = ids[m["turn_id"]]
					}
				}
			}
			return p
		}
	}

}
