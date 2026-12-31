package storage

import (
	"encoding/json"
	"fmt"
	"os"
	"reflect"
	"strings"
	"testing"
)

func TestCodexItemPresentationMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	const native = `{"type":"mcpToolCall","id":"cua-call","server":"goddard_js_repl","tool":"js","arguments":{"title":"List running apps via CUA","code":"cua.list_apps()"}}`
	for _, tc := range []struct{ name, method, item string }{
		{"generation start", "started", `{"type":"imageGeneration","id":"gen","status":"inProgress"}`},
		{"generation inline", "completed", `{"type":"imageGeneration","id":"gen","status":"completed","result":"aGVsbG8="}`},
		{"compaction start", "started", `{"type":"contextCompaction","id":"compact-1"}`},
		{"compaction end", "completed", `{"type":"contextCompaction","id":"compact-1"}`},
		{"batch browse", "completed", `{"type":"webSearch","query":"","action":{"type":"other"},"results":[{"url":"https://openai.com"},{"url":"https://deepseek.com"}]}`},
		{"nested query", "completed", `{"type":"webSearch","query":"","action":{"type":"search","queries":["GPT-5.6 Luna official"]}}`},
		{"open page", "completed", `{"type":"webSearch","query":"","action":{"type":"openPage","url":"https://openai.com"}}`},
		{"search tool identity", "completed", `{"type":"webSearch","id":"search-1","query":"goddard","tool":"mcp__web__search","server":"web-service"}`},
		{"search inherited server", "started", `{"type":"webSearch","query":"goddard","tool":"mcp__web__search"}`},
		{"search blank identity", "completed", `{"type":"webSearch","query":"goddard","tool":"  ","server":"  "}`},
		{"find in page", "completed", `{"type":"webSearch","query":"","action":{"type":"findInPage","pattern":"pricing","url":"https://openai.com"}}`},
		{"native start", "started", native},
		{"native completion", "completed", native},
		{"explicit title", "completed", `{"type":"mcpToolCall","server":"goddard_js_repl","tool":"js","arguments":{"title":"Inspect Helium browser","code":"cua.list_windows({})"}}`},
		{"fallback title", "completed", `{"type":"mcpToolCall","server":"goddard_js_repl","tool":"js","arguments":{"code":"cua.list_apps()"}}`},
		{"file read", "started", `{"id":"read-1","type":"mcpToolCall","server":"filesystem","tool":"read_file","arguments":{"path":"/tmp/waku/src/model.rs"},"status":"inProgress"}`},
		{"mixed content", "completed", `{"type":"mcpToolCall","result":{"content":[{"type":"text","text":"Screenshot captured."},{"type":"image","mimeType":"image/png","data":"aGVsbG8="}]}}`},
		{"command description", "completed", `{"id":"command-desc","type":"commandExecution","command":"go test ./...","description":"  Run  unit tests  ","status":"completed"}`},
		{"nested command description", "started", `{"id":"command-desc","type":"commandExecution","command":"go test ./...","metadata":{"description":"  Check  tests  "},"status":"inProgress"}`},
		{"argument description", "completed", `{"id":"command-desc","type":"commandExecution","command":"go test ./...","input":{"description":"  Run  tests  "},"status":"completed"}`},
		{"empty description", "completed", `{"id":"command-desc","type":"commandExecution","command":"go test ./...","description":"   ","status":"completed"}`},
		{"classified description", "completed", `{"id":"command-desc","type":"commandExecution","command":"cat README.md","description":"Show the readme","commandActions":[{"type":"read","path":"README.md"}],"status":"completed"}`},
		{"command read", "completed", `{"id":"command-1","type":"commandExecution","cwd":"/tmp/waku","command":"sed -n '12,20p' crates/waku-core/src/driver/codex.rs","commandActions":[{"type":"read","command":"sed -n '12,20p' crates/waku-core/src/driver/codex.rs","name":"codex.rs","path":"/tmp/waku/crates/waku-core/src/driver/codex.rs"}],"status":"completed"}`},
		{"command list", "completed", `{"id":"command-1","type":"commandExecution","cwd":"/tmp/waku","command":"rg --files crates/waku-core/src","commandActions":[{"type":"listFiles","command":"rg --files crates/waku-core/src","path":"crates/waku-core/src"}],"status":"completed"}`},
		{"command search", "completed", `{"id":"command-1","type":"commandExecution","cwd":"/tmp/waku","command":"rg commandActions crates/waku-core/src","commandActions":[{"type":"search","command":"rg commandActions crates/waku-core/src","query":"commandActions","path":"crates/waku-core/src"}],"status":"completed"}`},
		{"diff", "completed", `{"id":"patch-1","type":"fileChange","changes":[{"path":"src/app.rs","kind":{"type":"update"},"diff":"@@ -1 +1,2 @@\n-old\n+new\n+more"}],"status":"completed"}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			delta := fmt.Sprintf(`{"method":"item/%s","params":{"threadId":"thread","turnId":"turn","item":%s}}`, tc.method, tc.item)
			events := rustCodexEvents(t, binary, []string{delta})
			var rust map[string]any
			for _, event := range events {
				if event.Kind == "richActivity" {
					if rust != nil {
						t.Fatal("duplicate activity")
					}
					if err := json.Unmarshal(event.Payload, &rust); err != nil {
						t.Fatal(err)
					}
				}
			}
			if rust == nil || rust["complete"] != (tc.method == "completed") {
				t.Fatalf("Rust activity: %+v", events)
			}
			thread := "thread"
			projected, err := projectCodexText(json.RawMessage(delta), &StableProjectionState{CodexThread: &thread})
			if err != nil {
				t.Fatal(err)
			}
			activity := projected.activity
			if projected.kind == "command" {
				activity, _, err = codexCommandActivity(projected.command, projected.complete, 1)
				if err != nil {
					t.Fatal(err)
				}
			}
			encoded, err := json.Marshal(activity)
			if err != nil {
				t.Fatal(err)
			}
			var got map[string]any
			if err := json.Unmarshal(encoded, &got); err != nil {
				t.Fatal(err)
			}
			for _, field := range []string{"kind", "title", "title_i18n", "source_id", "complete", "tool_name", "mcp_server", "display_target", "display_description", "file_changes", "detail", "output", "image_urls"} {
				if !reflect.DeepEqual(got[field], rust[field]) {
					t.Errorf("%s: Go %#v Rust %#v", field, got[field], rust[field])
				}
			}
		})
	}
}

func rustCodexEvents(t *testing.T, binary string, deltas []string) []StableDriverEvent {
	t.Helper()
	return rustNativeEvents(t, binary, deltas)
}

func goCodexEvents(t *testing.T, deltas []string) []StableDriverEvent {
	t.Helper()
	return goNativeEvents(t, "codex", deltas)
}

func TestCodexStreamMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	message := func(id, text string) string {
		return fmt.Sprintf(`{"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":%q,"delta":%q}}`, id, text)
	}
	reasoning := func(index int, text string) string {
		return fmt.Sprintf(`{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"thread","turnId":"turn","itemId":"item-1","summaryIndex":%d,"delta":%q}}`, index, text)
	}
	for _, tc := range []struct {
		name, kind, want string
		deltas           []string
	}{
		{"summary parts", "reasoningDelta", "**Evaluating cleanup**\n\n**Analyzing methods** and detection", []string{reasoning(0, "**Evaluating cleanup**"), reasoning(1, "**Analyzing methods**"), reasoning(1, " and detection")}},
		{"message items", "textDelta", "Checking the file.\n\nThe bug is in the parser.", []string{message("item-1", "Checking the file."), message("item-2", "The bug"), message("item-2", " is in the parser.")}},
		{"split citations", "textDelta", "Claim.[1](https://openai.com/model) [2](https://deepseek.com/model)\nNext. [2](https://deepseek.com/model)", []string{
			`{"method":"turn/started","params":{"threadId":"thread","turn":{"id":"turn"}}}`,
			`{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"type":"webSearch","results":[{"ref_id":"turn3view0","url":"https://openai.com/model"},{"ref_id":"turn2view2","url":"https://deepseek.com/model"}]}}}`,
			message("item-1", "Claim.\ue200ci"), message("item-1", "te\ue202turn3view0\ue202turn2view2\ue201\nNext. \ue200cite\ue202turn2view2\ue201")}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			for source, events := range map[string][]StableDriverEvent{"Rust": rustCodexEvents(t, binary, tc.deltas), "Go": goCodexEvents(t, tc.deltas)} {
				var parts []string
				for _, event := range events {
					if event.Kind != tc.kind {
						if tc.name == "split citations" && event.Kind == "richActivity" {
							continue
						}
						t.Fatalf("%s unexpected event %s", source, event.Kind)
					}
					var part string
					if err := json.Unmarshal(event.Payload, &part); err != nil {
						t.Fatal(err)
					}
					parts = append(parts, part)
				}
				if tc.name == "split citations" && (len(parts) != 2 || parts[0] != "Claim.") {
					t.Errorf("%s wrong citation split %q", source, parts)
				}
				if text := strings.Join(parts, ""); text != tc.want {
					t.Errorf("%s got %q, want %q", source, text, tc.want)
				}
			}
		})
	}
}

func TestCodexDiagnosticEventsMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	retry := func(attempt int) string {
		return fmt.Sprintf(`{"method":"error","params":{"error":{"message":"Reconnecting... %d/5","additionalDetails":"stream disconnected before completion"},"willRetry":true,"threadId":"thread","turnId":"turn-1"}}`, attempt)
	}
	for _, tc := range []struct {
		name, kind string
		count      int
		deltas     []string
	}{
		{"retry", "richActivity", 2, []string{retry(2), retry(3)}},
		{"terminal and legacy", "error", 2, []string{
			`{"method":"error","params":{"error":{"message":"stream closed"},"willRetry":false,"threadId":"thread"}}`,
			`{"method":"error","params":{"message":"legacy flat message"}}`}},
		{"warning", "richActivity", 1, []string{`{"method":"warning","params":{"threadId":"thread","message":"Falling back from WebSockets to HTTPS transport"}}`}},
		{"plan windows", "planUsageUpdated", 1, []string{
			`{"method":"account/rateLimits/updated","params":{"rateLimits":{"planType":"plus","primary":{"usedPercent":37,"windowDurationMins":300,"resetsAt":1800000000},"secondary":{"usedPercent":8,"windowDurationMins":10080,"resetsAt":1800500000}}}}`,
			`{"method":"account/rateLimits/updated","params":{"rateLimits":{"planType":"plus"}}}`,
			`{"method":"account/rateLimits/updated","params":{}}`}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			rust := rustCodexEvents(t, binary, tc.deltas)
			got := goCodexEvents(t, tc.deltas)
			if len(rust) != tc.count || len(got) != tc.count {
				t.Fatalf("Go %d Rust %d want %d events", len(got), len(rust), tc.count)
			}
			for i, event := range rust {
				if event.Kind != tc.kind || got[i].Kind != tc.kind {
					t.Fatalf("Go %s Rust %s want %s", got[i].Kind, event.Kind, tc.kind)
				}
				decode := func(payload json.RawMessage) any {
					var value any
					if err := json.Unmarshal(payload, &value); err != nil {
						t.Fatal(err)
					}
					if tc.kind == "richActivity" {
						activity := value.(map[string]any)
						return []any{activity["source_id"], activity["complete"], activity["title"], activity["detail"]}
					}
					return value
				}
				if !reflect.DeepEqual(decode(event.Payload), decode(got[i].Payload)) {
					t.Errorf("Go %s Rust %s", got[i].Payload, event.Payload)
				}
			}
		})
	}
}

func TestCodexSubagentWorkMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	deltas := []string{
		`{"method":"item/started","params":{"threadId":"thread","turnId":"turn","item":{"id":"one","type":"collabAgentToolCall","tool":"spawnAgent","senderThreadId":"parent","agentsStates":{"z":{"status":"pendingInit"},"a":{"status":"running","message":"Reading source"}}}}}`,
		fmt.Sprintf(`{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"id":"one","type":"collabAgentToolCall","tool":"wait","agentType":"codeReview","prompt":"\\n  %s\\nnext","model":"sample","agentsStates":{"a":{"status":"interrupted"},"b":{"status":"notFound"},"c":{"status":"shutdown"},"d":{"status":"errored"},"e":{"status":"completed"}}}}}`, strings.Repeat("é", 97)),
		`{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"id":"two","type":"dynamicToolCall","tool":"probe","arguments":{"title":"Probe input"},"status":"completed"}}}`,
		`{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"id":"three","type":"plan","text":"Plan text"}}}`,
	}
	rust, goEvents := rustCodexEvents(t, binary, deltas), goCodexEvents(t, deltas)
	if len(goEvents) != len(rust) || len(rust) != 11 {
		t.Fatalf("Go %d Rust %d", len(goEvents), len(rust))
	}
	for i, event := range goEvents {
		if event.Kind != rust[i].Kind || !event.Replayable {
			t.Fatalf("event %d: %s replayable %v Rust %s", i, event.Kind, event.Replayable, rust[i].Kind)
		}
		normalize := func(raw json.RawMessage) map[string]any {
			var value map[string]any
			if err := json.Unmarshal(raw, &value); err != nil {
				t.Fatal(err)
			}
			for _, key := range []string{"id", "startedAtMs", "updatedAtMs"} {
				delete(value, key)
			}
			return value
		}
		got, want := normalize(event.Payload), normalize(rust[i].Payload)
		if !reflect.DeepEqual(got, want) {
			t.Errorf("event %d Go %v Rust %v", i, got, want)
		}
	}
}
