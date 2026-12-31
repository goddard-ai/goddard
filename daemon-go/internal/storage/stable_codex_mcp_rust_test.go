package storage

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"reflect"
	"strings"
	"testing"
)

func TestCodexMCPActivityMatchesRustProjection(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	for _, tc := range []struct{ name, item string }{
		{"command without arguments", `{"id":"cmd","type":"mcpToolCall","tool":"shell","description":"run"}`},
		{"command mixed array", `{"id":"cmd","type":"mcpToolCall","tool":"shell","arguments":["echo",42]}`},
		{"command patch source override", `{"id":"patch","type":"mcpToolCall","tool":"shell","arguments":{"command":"apply_patch\n*** Begin Patch\n*** Add File: patch.txt\n+hello\n*** End Patch","path":"override.txt","content":"changed"}}`},
		{"command patch source merge", `{"id":"patch","type":"mcpToolCall","tool":"shell","changes":{"z":{"content":"z"},"a":{"content":"a"}},"arguments":{"command":"apply_patch\n*** Begin Patch\n*** Add File: patch.txt\n+hello\n*** End Patch"}}`},
		{"command patch", `{"id":"patch","type":"mcpToolCall","tool":"shell","arguments":{"command":"apply_patch <<'PATCH'\n*** Begin Patch\n*** Update File: src/file.rs\n@@\n-old\n+new\n*** End Patch\nPATCH"},"result":{"content":[{"type":"text","text":"done"}]}}`},
		{"command patch string trailing", `{"id":"patch","type":"mcpToolCall","tool":"shell","arguments":"apply_patch\n*** Begin Patch\n*** Add File: one.txt\n+one\n*** End Patch\n*** Add File: two.txt\n+two"}`},
		{"command patch string", `{"id":"patch","type":"mcpToolCall","tool":"shell","arguments":"apply_patch\n*** Begin Patch\n*** Add File: new.txt\n+hello\n*** End Patch"}`},
		{"command object", `{"id":"cmd","type":"mcpToolCall","tool":"shell","arguments":{"command":"echo hello","description":"say hello"},"result":{"structuredContent":{"stdout":"hello"}}}`},
		{"command nested array output", `{"id":"cmd","type":"mcpToolCall","tool":"shell","arguments":{"command":"echo hello"},"result":{"structuredContent":{"type":"toolResult","content":[{"z":1,"a":2},{"type":"text","text":"done"}]}}}`},
		{"command nested object output", `{"id":"cmd","type":"mcpToolCall","tool":"shell","arguments":{"command":"echo hello"},"result":{"structuredContent":{"isError":false,"result":{"z":1,"a":2}}}}`},
		{"command nested structured output", `{"id":"cmd","type":"mcpToolCall","tool":"shell","arguments":{"command":"echo hello"},"result":{"structuredContent":{"structuredContent":{"z":1,"a":2}}}}`},
		{"command text takes precedence", `{"id":"cmd","type":"mcpToolCall","tool":"shell","arguments":{"command":"echo hello"},"result":{"structuredContent":{"type":"text","text":"hello","structuredContent":{"z":1,"a":2}}}}`},
		{"command failure", `{"id":"cmd","type":"mcpToolCall","tool":"shell","arguments":{"command":"false"},"status":"failed","result":{"structuredContent":{"stdout":"failed"}}}`},
		{"command array", `{"id":"cmd","type":"mcpToolCall","tool":"bash","arguments":["echo","hello"],"result":{"content":[{"type":"text","text":"hello"}]}}`},
		{"command source override", `{"id":"cmd","type":"mcpToolCall","tool":"shell","command":"outer","arguments":{"cmd":"inner","description":"inside"},"description":"outside"}`},
		{"nested truncated depth", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"title":"` + strings.Repeat("x", 8100) + `","input":{"args":{"input":{"args":{"path":"deep","content":"one"}}}}}}`},
		{"argument patch string", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":"*** Add File: direct.txt\n+hello"}`},
		{"argument array", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":[{"path":"one","content":"a"},{"args":{"path":"two","content":"b"}}]}`},
		{"collection nested values", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"changes":[{"input":{"path":"nested","content":"a"}},"*** Add File: patch\n+b",{"path":"direct","content":"c","input":{"path":"ignored","content":"d"}}]}}`},
		{"nested json string", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"input":"{\"path\":\"file.txt\",\"content\":\"hello\"}"}}`},
		{"nested patch string", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"input":"*** Add File: a.txt\n+hello"}}`},
		{"nested array", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"input":[{"path":"one","content":"a","input":{"path":"ignored","content":"x"}},{"input":{"path":"two","content":"b"}},"*** Add File: three\n+c",42]}}`},
		{"nested input", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"input":{"filePath":"src/file","oldString":"before","newString":"after"}}}`},
		{"nested merge order", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"path":"root","content":"one","input":{"changes":{"z":{"content":"two"},"a":{"content":"three"}}}}}`},
		{"nested depth retained", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"input":{"args":{"input":{"args":{"path":"deep","content":"one"}}}}}}`},
		{"nested depth override", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"path":"root","content":"one","input":{"args":{"input":{"args":{"path":"deep","content":"two"}}}}}}`},
		{"mapped changes", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"changes":{"z.txt":{"type":"add","content":"z"},"a.txt":{"type":"add","content":"a"}}}}`},
		{"mapped ignored values", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"changes":{"none":null,"scalar":"text","empty":{"path":"","content":"ignore"},"normal":{"content":"hello"}}}}`},
		{"mapped fallback and duplicate", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"changes":{"z":{"path":"chosen","content":"old"},"b":{"content":"second"},"z":{"filePath":"chosen","content":"new"}}}}`},
		{"change collection", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"changes":[{"path":"x","type":"add","content":"hello"},{"filePath":"y","type":"delete","content":"old"}]}}`},
		{"change collection merge", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"fileChanges":[{"path":"x","diff":"@@\n-old\n+new"},{"path":"x","diff":"@@\n-new\n+newer"}],"patch":"*** Update File: x\n@@\n-a\n+b"}}`},
		{"pathless diff", `{"id":"patch","type":"mcpToolCall","tool":"edit_file","arguments":{"diff":"diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new"}}`},
		{"pathless multiple diffs", `{"id":"patch","type":"mcpToolCall","tool":"edit_file","arguments":{"patch":"*** Update File: x\n@@\n-old\n+new","unifiedDiff":"*** Update File: x\n@@\n-new\n+newer"}}`},
		{"patch plus direct", `{"id":"patch","type":"mcpToolCall","tool":"edit_file","arguments":{"patch":"*** Update File: x\n@@\n-old\n+new","path":"x","diff":"@@\n-new\n+newer"}}`},
		{"event source merge", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","changes":{"z":{"content":"first"},"a":{"content":"second"}},"patch":"*** Add File: patch\n+one","path":"root","content":"root content","arguments":{"path":"nested","content":"nested content"}}`},
		{"event source without arguments", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","path":"root","content":"hello"}`},
		{"ignored extra metadata", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"path":"file","content":"hello","unknown_metadata":{"path":"ignored"}}}`},
		{"file write", `{"id":"write","type":"mcpToolCall","tool":"write_file","arguments":{"path":"src/new.txt","content":"hello\nworld"}}`},
		{"file write output", `{"id":"write","type":"mcpToolCall","tool":"write_file","arguments":{"path":"src/new.txt","content":"hello","title":"Write file"},"status":"failed","result":{"structuredContent":{"stdout":"failure"}}}`},
		{"file edit", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"filePath":"src/file.txt","oldString":"before","newString":"after"}}`},
		{"file structured patch", `{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"path":"src/file.txt","structuredPatch":[{"oldStart":4,"lines":["-old","+new"]}]}}`},
		{"file no path", `{"id":"write","type":"mcpToolCall","tool":"write_file","arguments":{"content":"hello"}}`},
		{"plan", `{"id":"plan","type":"mcpToolCall","tool":"todo_write","arguments":"outline steps"}`},
		{"web search", `{"id":"search","type":"mcpToolCall","tool":"web_search","arguments":{"query":"needle"}}`},
		{"query title", `{"id":"search","type":"mcpToolCall","tool":"web_search","query":"needle","arguments":{"query":"different"}}`},
		{"command title priority", `{"id":"search","type":"mcpToolCall","tool":"web_search","command":"example","query":"needle"}`},
		{"file read", `{"id":"read","type":"mcpToolCall","server":"filesystem","tool":"read_file","arguments":{"path":"/tmp/project/file.rs"},"status":"inProgress"}`},
		{"file read title fallback", `{"id":"read","type":"mcpToolCall","tool":"read_file","arguments":{"title":"src/lib.rs"}}`},
		{"file read dotfile title", `{"id":"read","type":"mcpToolCall","tool":"read_file","arguments":{"title":".env"}}`},
		{"file search", `{"id":"search","type":"mcpToolCall","tool":"mcp__filesystem__grep","arguments":{"query":"needle","path":"src"}}`},
		{"file list", `{"id":"list","type":"mcpToolCall","tool":"list_files","arguments":{"input":{"directory":"/tmp/project"}}}`},
		{"structured result", `{"id":"call","type":"mcpToolCall","tool":"js","arguments":{"z":1,"a":2},"result":{"structuredContent":{"z":3,"a":4}}}`},
		{"duplicate and numeric values", `{"id":"call","type":"mcpToolCall","tool":"js","arguments":{"z":1e2,"z":-0,"nested":{"b":"\u2028","a":2}},"result":{"structuredContent":{"z":1e-6,"a":3}}}`},
		{"content result", `{"id":"call","type":"mcpToolCall","tool":"js","arguments":{"z":"x","a":"y"},"result":{"content":[{"type":"resource","z":3,"a":4},{"type":"text","text":"done"}]}}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			delta := []byte(`{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":` + tc.item + `}}`)
			cmd := exec.Command(binary)
			cmd.Stdin = bytes.NewReader(delta)
			output, err := cmd.Output()
			if err != nil {
				t.Fatal(err)
			}
			var events []struct {
				Kind    string         `json:"kind"`
				Payload map[string]any `json:"payload"`
			}
			if err := json.Unmarshal(output, &events); err != nil {
				t.Fatal(err)
			}
			var rust map[string]any
			for _, event := range events {
				if event.Kind == "richActivity" {
					rust = event.Payload
					break
				}
			}
			if rust == nil {
				t.Fatal("Rust activity missing")
			}
			activity, err := codexMCPActivity(json.RawMessage(tc.item), true)
			if err != nil {
				t.Fatal(err)
			}
			raw, _ := json.Marshal(activity)
			var goActivity map[string]any
			_ = json.Unmarshal(raw, &goActivity)
			for _, key := range []string{"kind", "title", "complete", "failed", "source_id", "arguments", "output", "display_target", "tool_name", "mcp_server", "detail", "title_i18n", "display_description", "file_changes"} {
				if !reflect.DeepEqual(rust[key], goActivity[key]) {
					t.Errorf("activity field %s differs: Rust %#v, Go %#v", key, rust[key], goActivity[key])
				}
			}
		})
	}
}

func TestCodexCommandNestedOutputMatchesRustProjection(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	item := json.RawMessage(`{"id":"cmd","type":"commandExecution","command":"run","aggregatedOutput":"{\"isError\":false,\"result\":{\"z\":1,\"a\":2}}"}`)
	delta := []byte(`{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":` + string(item) + `}}`)
	cmd := exec.Command(binary)
	cmd.Stdin = bytes.NewReader(delta)
	output, err := cmd.Output()
	if err != nil {
		t.Fatal(err)
	}
	var events []struct {
		Kind    string         `json:"kind"`
		Payload map[string]any `json:"payload"`
	}
	if err := json.Unmarshal(output, &events); err != nil {
		t.Fatal(err)
	}
	var rust map[string]any
	for _, event := range events {
		if event.Kind == "richActivity" {
			rust = event.Payload
			break
		}
	}
	if rust == nil {
		t.Fatal("Rust activity missing")
	}
	activity, _, err := codexCommandActivity(item, true, 1)
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(rust["output"], activity["output"]) {
		t.Errorf("command output differs: Rust %#v, Go %#v", rust["output"], activity["output"])
	}
}

func TestCodexUnknownAndCompoundActionsMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	for _, tc := range []struct{ name, actions string }{
		{"unknown", `[{"type":"unknown","command":"sed -i '' file.txt"}]`},
		{"compound", `[{"type":"search","command":"rg needle src","query":"needle","path":"src"},{"type":"read","command":"cat src/main.rs","name":"main.rs","path":"/tmp/waku/src/main.rs"}]`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			item := json.RawMessage(`{"id":"cmd","type":"commandExecution","command":"inspect files","cwd":"/tmp/waku","commandActions":` + tc.actions + `}`)
			delta := []byte(`{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":` + string(item) + `}}`)
			cmd := exec.Command(binary)
			cmd.Stdin = bytes.NewReader(delta)
			output, err := cmd.Output()
			if err != nil {
				t.Fatal(err)
			}
			var events []struct {
				Kind    string         `json:"kind"`
				Payload map[string]any `json:"payload"`
			}
			if err := json.Unmarshal(output, &events); err != nil {
				t.Fatal(err)
			}
			activity, _, err := codexCommandActivity(item, true, 1)
			if err != nil {
				t.Fatal(err)
			}
			for _, event := range events {
				if event.Kind == "richActivity" {
					if event.Payload["kind"] != "command" || event.Payload["title"] != "inspect files" {
						t.Fatalf("unexpected Rust activity: %+v", event.Payload)
					}
					for _, key := range []string{"kind", "title"} {
						if !reflect.DeepEqual(event.Payload[key], activity[key]) {
							t.Errorf("%s differs: Rust %#v, Go %#v", key, event.Payload[key], activity[key])
						}
					}
					return
				}
			}
			t.Fatal("Rust activity missing")
		})
	}
}

func TestCodexCommandArgumentsMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	patch := "apply_patch\n*** Begin Patch\n*** Add File: x\n+y\n*** End Patch"
	long := "run " + strings.Repeat("文", 8100)
	read := json.RawMessage(`[{"type":"read","path":"/tmp/x"}]`)
	for name, fields := range map[string]map[string]any{
		"command":          {"command": long},
		"action":           {"command": "cat x", "commandActions": read},
		"truncated action": {"command": long, "commandActions": read},
		"truncated patch":  {"command": strings.Replace(patch, "+y", strings.Repeat("+line\n", 1500), 1)},
		"explicit path":    {"command": patch, "path": "explicit"},
		"explicit changes": {"command": patch, "changes": []any{map[string]any{"path": "x", "kind": "add", "diff": "+x"}}},
		"nested input":     {"command": patch, "input": map[string]any{"filePath": "original", "oldString": "before", "newString": "after"}},
	} {
		t.Run(name, func(t *testing.T) {
			fields["id"], fields["type"], fields["cwd"] = "cmd", "commandExecution", "/tmp"
			item, err := json.Marshal(fields)
			if err != nil {
				t.Fatal(err)
			}
			cmd := exec.Command(binary)
			cmd.Stdin = strings.NewReader(`{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":` + string(item) + `}}`)
			output, err := cmd.Output()
			if err != nil {
				t.Fatal(err)
			}
			var events []struct {
				Kind    string
				Payload json.RawMessage
			}
			if err = json.Unmarshal(output, &events); err != nil {
				t.Fatal(err)
			}
			activity, work, err := codexCommandActivity(item, true, 1)
			if err != nil {
				t.Fatal(err)
			}
			if work["command"] != fields["command"] {
				t.Fatal("background command was changed")
			}
			encoded, err := json.Marshal(activity)
			if err != nil {
				t.Fatal(err)
			}
			var got map[string]any
			if err = json.Unmarshal(encoded, &got); err != nil {
				t.Fatal(err)
			}
			for _, event := range events {
				if event.Kind != "richActivity" {
					continue
				}
				var want map[string]any
				if err = json.Unmarshal(event.Payload, &want); err != nil {
					t.Fatal(err)
				}
				delete(want, "id")
				if !reflect.DeepEqual(got, want) {
					for k, v := range want {
						if !reflect.DeepEqual(got[k], v) {
							t.Errorf("%s: Go %.180v, Rust %.180v", k, got[k], v)
						}
					}
					for k := range got {
						if _, ok := want[k]; !ok {
							t.Errorf("unexpected Go field %s", k)
						}
					}
				}
				return
			}
			t.Fatal("missing Rust activity")
		})
	}
}
