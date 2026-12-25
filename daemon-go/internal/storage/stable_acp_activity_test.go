package storage

import (
	"encoding/json"
	"fmt"
	"os"
	"reflect"
	"strconv"
	"strings"
	"testing"
)

func TestDevinToolActivitiesMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	for _, tc := range []struct {
		name   string
		deltas []string
	}{
		{"read", []string{`{"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Read file","kind":"read","status":"in_progress","rawInput":{"path":"src/app.rs"}}`, `{"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"Hello"}}]}`}},
		{"command", []string{`{"sessionUpdate":"tool_call","toolCallId":"cmd","title":"Execute","kind":"execute","rawInput":{"command":"pwd"}}`, `{"sessionUpdate":"tool_call_update","toolCallId":"cmd","status":"failed","rawOutput":"failure\nmore"}`}},
		{"title", []string{`{"sessionUpdate":"tool_call","toolCallId":"other","title":"Tool name","kind":"other","rawInput":{"arguments":{"title":"  Inspect app  "}}}`}},
		{"fallback file", []string{`{"sessionUpdate":"tool_call","toolCallId":"read","title":"src/a.go","kind":"read"}`}},
		{"blank input title", []string{`{"sessionUpdate":"tool_call","toolCallId":"x","title":"fallback","rawInput":{"title":" ","arguments":{"title":"nested"}}}`}},
		{"nested output", []string{`{"sessionUpdate":"tool_call_update","toolCallId":"x","status":"failed","content":[{"type":"content","content":{"type":"text","text":"one"}},{"type":"content","content":{"type":"text","text":"two"}}]}`}},
		{"reasoning tool", []string{`{"sessionUpdate":"tool_call","toolCallId":"x","kind":"think","title":"Think","rawInput":{"title":"plan"}}`}},
		{"edit", []string{`{"sessionUpdate":"tool_call","toolCallId":"edit","kind":"edit","title":"Edit file","rawInput":{"path":"src/a.go","oldText":"old","newText":"new"}}`}},
		{"mcp", []string{`{"sessionUpdate":"tool_call","toolCallId":"mcp","title":"mcp__fs__read_file","rawInput":{"tool_name":"mcp__fs__read_file","path":"a.txt"}}`}},
		{"search", []string{`{"sessionUpdate":"tool_call","toolCallId":"search","title":"Search","kind":"search","rawInput":{"query":"cats"}}`}},
		{"image", []string{`{"sessionUpdate":"tool_call_update","toolCallId":"image","status":"completed","content":[{"type":"content","content":{"type":"image","data":"Zml4dHVyZQ==","mimeType":"image/png"}}]}`}},
		{"long output", []string{`{"sessionUpdate":"tool_call_update","toolCallId":"long","status":"completed","rawOutput":` + strconv.Quote(strings.Repeat("é", 8100)) + `}`}},
		{"long input", []string{`{"sessionUpdate":"tool_call","toolCallId":"long","title":"Read","kind":"read","rawInput":{"path":"src/a.go","content":` + strconv.Quote(strings.Repeat("é", 8100)) + `}}`}},
		{"long command", []string{`{"sessionUpdate":"tool_call","toolCallId":"long","title":"Execute","kind":"execute","rawInput":{"command":"echo","content":` + strconv.Quote(strings.Repeat("x", 8100)) + `}}`}},
		{"long edit", []string{`{"sessionUpdate":"tool_call","toolCallId":"long","title":"Edit","kind":"edit","rawInput":{"path":"a.go","content":` + strconv.Quote(strings.Repeat("x", 8100)) + `}}`}},
		{"long mixed output", []string{`{"sessionUpdate":"tool_call_update","toolCallId":"long","status":"completed","content":[{"type":"content","content":{"type":"text","text":` + strconv.Quote(strings.Repeat("a", 5000)) + `}},{"type":"content","content":{"type":"text","text":` + strconv.Quote(strings.Repeat("b", 5000)) + `}}]}`}},
		{"raw images", []string{`{"sessionUpdate":"tool_call_update","toolCallId":"img","status":"completed","rawOutput":{"content":[{"type":"image","url":"https://example.invalid/a"},{"type":"image","url":"https://example.invalid/a"},{"type":"text","text":"hello"}]}}`}},
		{"empty image url", []string{`{"sessionUpdate":"tool_call_update","toolCallId":"img","status":"completed","rawOutput":{"type":"image","imageUrl":"","data":"fixture"}}`}},
		{"nested image source", []string{`{"sessionUpdate":"tool_call_update","toolCallId":"img","status":"completed","rawOutput":{"type":"image","source":{"data":"fixture","media_type":"image/webp"}}}`}},
		{"patch", []string{`{"sessionUpdate":"tool_call","toolCallId":"x","kind":"execute","title":"Apply","rawInput":{"command":"apply_patch <<'PATCH'\n*** Begin Patch\n*** Update File: a\n@@\n-old\n+new\n*** End Patch\nPATCH"}}`, `{"sessionUpdate":"tool_call_update","toolCallId":"x","status":"completed","rawOutput":"ok"}`}},
		{"subagent", []string{`{"sessionUpdate":"tool_call_update","toolCallId":"agent1","status":"in_progress","_meta":{"cognition.ai/subagent_started":{"agentId":"agent1","title":"Echo hello","task":"run echo","isBackground":true}}}`, `{"sessionUpdate":"tool_call","toolCallId":"child","title":"Ran echo","kind":"execute","rawInput":{"command":"echo hi"},"_meta":{"cognition.ai/subagent_context":{"parentAgentId":"agent1"}}}`, `{"sessionUpdate":"tool_call_update","toolCallId":"agent1","status":"completed","_meta":{"cognition.ai/subagent_completed":{"agentId":"agent1","success":true,"summary":"ran echo"}}}`}},
		{"failed subagent late call", []string{`{"sessionUpdate":"tool_call","toolCallId":"child","title":"echo","kind":"execute","_meta":{"cognition.ai/subagent_context":{"parentAgentId":"agent1"}}}`, `{"sessionUpdate":"tool_call_update","toolCallId":"agent1","status":"completed","_meta":{"cognition.ai/subagent_completed":{"agentId":"agent1","success":false}}}`, `{"sessionUpdate":"tool_call","toolCallId":"late","title":"read","kind":"read","_meta":{"cognition.ai/subagent_context":{"parentAgentId":"agent1"}}}`}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			rust := rustNativeEvents(t, binary, tc.deltas, "devin")
			goEvents := goNativeEvents(t, "devin", tc.deltas)
			if len(rust) != len(goEvents) {
				t.Fatalf("events: Go %+v Rust %+v", goEvents, rust)
			}
			for i := range rust {
				var a, b map[string]any
				if err := json.Unmarshal(goEvents[i].Payload, &a); err != nil {
					t.Fatal(err)
				}
				if err := json.Unmarshal(rust[i].Payload, &b); err != nil {
					t.Fatal(err)
				}
				delete(a, "id")
				delete(b, "id")
				if goEvents[i].Kind != rust[i].Kind || !reflect.DeepEqual(a, b) {
					t.Errorf("event %d: Go %v Rust %v", i, a, b)
				}
			}
		})
	}
}

func TestDevinUnsupportedToolShapesDoNotAdvanceProjection(t *testing.T) {
	session := sessionSaveFields(`{"turns":[{"id":"00000000-0000-4000-8000-000000000001","status":"running"}],"messages":[],"transcript_blocks":[]}`)
	for _, delta := range []string{
		`{"sessionUpdate":"tool_call_update","toolCallId":"x","_meta":"invalid"}`,
	} {
		event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":` + delta + `}}`)
		_, candidate, _, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, []json.RawMessage{event}, 1, 1000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, StableProjectionState{})
		if err == nil || candidate != nil {
			t.Fatalf("unsupported tool projected: %s", delta)
		}
	}
}

func TestDevinPatchToolRestoresNativeKindAfterReplacement(t *testing.T) {
	const turn = "00000000-0000-4000-8000-000000000001"
	session := sessionSaveFields(`{"turns":[{"id":"` + turn + `","status":"running"}],"messages":[],"transcript_blocks":[]}`)
	patch := `{"sessionUpdate":"tool_call","toolCallId":"x","kind":"execute","title":"Apply","rawInput":{"command":"apply_patch <<'PATCH'\n*** Begin Patch\n*** Update File: a\n@@\n-old\n+new\n*** End Patch\nPATCH"}}`
	done := `{"sessionUpdate":"tool_call_update","toolCallId":"x","status":"completed","rawOutput":"ok"}`
	event := func(delta string) json.RawMessage {
		return json.RawMessage(`{"event":{"kind":"turnDelta","delta":` + delta + `}}`)
	}
	counter := 1
	newID := func() (string, error) { counter++; return fmt.Sprintf("00000000-0000-4000-8000-%012d", counter), nil }
	cols, saved, next, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, []json.RawMessage{event(patch)}, 1, 1000, newID, StableProjectionState{})
	if err != nil || next.ACPState.Tools["x"].Kind != "command" || !strings.Contains(string(saved["transcript_blocks"]), `"kind":"fileChange"`) {
		t.Fatalf("patch start: %s %+v %v", saved["transcript_blocks"], next, err)
	}
	raw, err := json.Marshal(next.ACPState)
	if err != nil {
		t.Fatal(err)
	}
	var restored stableACPState
	if err = json.Unmarshal(raw, &restored); err != nil {
		t.Fatal(err)
	}
	_, got, final, err := ProjectStablePage(cols, saved, []json.RawMessage{event(done)}, 2, 2000, newID, StableProjectionState{ACPState: &restored})
	if err != nil || !strings.Contains(string(got["transcript_blocks"]), `"kind":"command"`) || final.ACPState.Tools["x"].Kind != "" {
		t.Fatalf("patch completion: %s %+v %v", got["transcript_blocks"], final, err)
	}
}
