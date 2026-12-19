package storage

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"testing"
)

// Exercise the Go MCP adapter with the argument shapes from the Rust model
// tests. This checks normalized activity fields, independent of provider startup.
func TestActivityMetadataMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_SESSION_MODEL_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_SESSION_MODEL_ORACLE to the Rust session model oracle")
	}
	type fixture struct {
		ID        string          `json:"id"`
		Tool      string          `json:"tool"`
		Title     string          `json:"title"`
		Complete  bool            `json:"complete"`
		Arguments json.RawMessage `json:"arguments,omitempty"`
		Source    json.RawMessage `json:"source,omitempty"`
		Output    string          `json:"output,omitempty"`
		files     int
	}
	var cases []fixture
	add := func(id, tool, args string, complete bool, files int) {
		cases = append(cases, fixture{ID: id, Tool: tool, Title: tool, Arguments: json.RawMessage(args), Complete: complete, files: files})
	}
	for _, tool := range []string{"read", "ReadFile", "read_text_file", "mcp__filesystem__read_file", "read_file", "grep", "Glob", "glob", "fileSearch", "search_files", "ls", "ListDirectory", "read_dir", "WriteFile", "applyPatch", "move_file", "str_replace", "create_thread", "read_mcp_resource", "list_threads", "TodoWrite", "todo_write", "apply_patch", "websearch"} {
		cases = append(cases, fixture{ID: "classify-" + tool, Tool: tool, Title: "Read notes", Complete: true, Arguments: json.RawMessage(`{"title":"Read notes"}`)})
	}
	add("read-path", "read", `{"input":{"file_path":"/tmp/waku/src/app.rs"}}`, false, 0)
	add("regex", "grep", `{"tool_input":{"regex":"ActivityItem"}}`, false, 0)
	add("directory", "ls", `{"arguments":{"directory":"/tmp/waku/src"}}`, false, 0)
	add("nested-command", "Shell", `{"args":{"command":"cargo test activity"}}`, false, 0)
	add("queries", "websearch", `{"action":{"queries":["Goddard GPUI"]}}`, false, 0)
	add("bare-path", "read", `"/tmp/waku/README.md"`, false, 0)
	add("description", "bash", `{"command":"python3 analyze.py","description":"Analyze color statistics"}`, false, 0)
	cases = append(cases,
		fixture{ID: "wrapped", Tool: "bash", Title: "bash", Complete: true, Arguments: json.RawMessage(`{"command":"printf output","description":"Print output"}`), Output: `{"type":"tool-result","toolCallId":"call-1","content":[{"type":"text","text":"first line\n{\"actual\":\"command json\"}"}],"isError":false}`},
		fixture{ID: "plain", Tool: "bash", Title: "bash", Complete: true, Output: `{"content":"this came from the command"}`},
		fixture{ID: "legacy", Tool: "bash", Title: "bash", Complete: true, Arguments: json.RawMessage(`{"command":"git status","description":"Check status"}`), Output: `{"type":"tool-result","content":[{"type":"text","text":"clean"}],"isError":false}`},
	)
	add("codex-edit", "edit", `[{"path":"src/codex.rs","diff":"@@ -1 +1,2 @@\n-old\n+new\n+next","kind":{"type":"update"}}]`, false, 1)
	add("claude-edit", "edit", `{"file_path":"src/claude.rs","old_string":"old\nline","new_string":"new\nline\nadded"}`, false, 1)
	add("amp-edit", "edit", `{"path":"src/amp.rs","old_str":"old","new_str":"new"}`, false, 1)
	add("cursor-edit", "edit", `{"input":{"path":"src/cursor.rs","oldText":"old","newText":"new\nmore"}}`, false, 1)
	add("deepseek-edit", "edit", `{"path":"src/deepseek.rs","oldText":"old","newText":"new\nmore"}`, false, 1)
	add("opencode-edit", "edit", `{"filePath":"src/opencode.rs","oldString":"same\nold\nend","newString":"same\nnew\nend"}`, false, 1)
	add("grok-edit", "edit", `{"tool_input":{"patchText":"*** Begin Patch\n*** Update File: src/grok.rs\n@@\n-old\n+new\n+more\n*** End Patch"}}`, false, 1)
	add("pi-edit", "edit", `{"path":"src/pi.rs","edits":[{"oldText":"old","newText":"new\nmore"}]}`, false, 1)
	cases = append(cases, fixture{ID: "toolu_1", Tool: "Edit", Title: "Edit", Complete: true, files: 1, Source: json.RawMessage(`{"filePath":"/tmp/f.txt","oldString":"bravo","newString":"BRAVO","structuredPatch":[{"oldStart":1,"oldLines":4,"newStart":1,"newLines":4,"lines":[" alpha","-bravo","+BRAVO"," charlie"]}]}`)})
	add("write-1", "Write", `{"file_path":"src/new.rs","content":"fn main() {}\n"}`, true, 1)
	add("codex-add", "FileChange", `[{"path":"src/codex.rs","kind":{"type":"add"},"diff":"first\nsecond"}]`, true, 1)
	add("codex-delete", "FileChange", `[{"path":"src/codex.rs","kind":{"type":"delete"},"diff":"first\nsecond"}]`, true, 1)
	add("exec-1", "Shell", `{"command":"apply_patch <<'PATCH'\n*** Begin Patch\n*** Update File: src/one.rs\n@@\n-old\n+new\n*** End Patch\nPATCH"}`, true, 1)
	add("exec-2", "Shell", `{"command":"git apply_patch --help"}`, true, 0)
	add("patch-1", "apply_patch", `{"patch":"*** Begin Patch\n*** Update File: src/one.rs\n@@\n-old\n+new\n*** Add File: src/two.rs\n+first\n+second\n*** End Patch"}`, true, 2)

	encode := func(t *testing.T, v any) []byte {
		t.Helper()
		b, err := json.Marshal(v)
		if err != nil {
			t.Fatal(err)
		}
		return b
	}
	cmd := exec.CommandContext(t.Context(), binary, "activity")
	cmd.Stdin = bytes.NewReader(encode(t, cases))
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("%v: %s", err, out)
	}
	var rust []map[string]any
	if err := json.Unmarshal(out, &rust); err != nil {
		t.Fatal(err)
	}
	if len(rust) != len(cases) {
		t.Fatalf("Rust returned %d activities for %d fixtures", len(rust), len(cases))
	}
	for i, tc := range cases {
		t.Run(tc.ID, func(t *testing.T) {
			raw := map[string]any{"tool": tc.Tool, "id": tc.ID, "type": "mcpToolCall"}
			if tc.Source != nil {
				if err := json.Unmarshal(tc.Source, &raw); err != nil {
					t.Fatal(err)
				}
			}
			if tc.Arguments != nil {
				raw["arguments"] = tc.Arguments
			}
			if tc.Output != "" {
				raw["result"] = map[string]any{"content": []any{map[string]any{"type": "text", "text": tc.Output}}}
			}
			got, err := codexMCPActivity(encode(t, raw), tc.Complete)
			if err != nil {
				t.Fatal(err)
			}
			want := rust[i]
			files, _ := want["file_changes"].([]any)
			if len(files) != tc.files {
				t.Fatalf("Rust returned %d file changes, expected %d", len(files), tc.files)
			}
			keys := []string{"kind", "source_id", "complete", "tool_name", "mcp_server", "file_changes"}
			if tc.Title == "Read notes" {
				keys = append(keys, "title")
			} else if tc.files == 0 {
				keys = append(keys, "display_target", "display_description", "output")
				if want["kind"] == "command" {
					keys = append(keys, "arguments")
				}
			}
			for _, key := range keys {
				a, b := encode(t, got[key]), encode(t, want[key])
				if !bytes.Equal(a, b) {
					t.Errorf("%s: Go %s, Rust %s", key, a, b)
				}
			}
		})
	}
	t.Run("legacy-identity", func(t *testing.T) {
		fields := sessionSaveFields(`{"transcript_blocks":[{"after_message":2,"turn_id":null,"content":{"kind":"activities","data":[{"id":"00000000-0000-0000-0000-000000000000","kind":"tool","title":"Read notes","detail":null,"complete":true}]}}]}`)
		legacy := rustSessionModel(t, binary, fields, nil)
		got, err := normalizeTranscriptBlocks(fields)
		if err != nil {
			t.Fatal(err)
		}
		compareSessionFields(t, got, legacy.Session, "transcript_blocks")
	})
}
