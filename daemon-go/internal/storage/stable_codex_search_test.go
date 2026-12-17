package storage

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"testing"
)

func TestCodexSearchTitles(t *testing.T) {
	for _, tc := range []struct{ input, title, key, target string }{
		{`{"type":"webSearch"}`, "Searched the web", "activity.searched_web", ""},
		{`{"type":"webSearch","action":{"type":"search","queries":["", " cats "]}}`, "Search for cats", "activity.search_for", "cats"},
		{`{"type":"webSearch","action":{"type":"openPage","url":"https://a.test"}}`, "Open https://a.test", "activity.open_url", ""},
		{`{"type":"webSearch","action":{"type":"findInPage","pattern":"p","url":"https://a.test"}}`, "Find p in https://a.test", "activity.find_in_url", ""},
		{`{"type":"webSearch","action":{"type":"unknown"},"results":[{},{}]}`, "Browsed 2 pages", "activity.browsed_pages", ""},
	} {
		activity, err := codexSearchActivity(json.RawMessage(tc.input), true, &StableProjectionState{})
		if err != nil || activity["title"] != tc.title || activity["title_i18n"].(map[string]any)["key"] != tc.key || (tc.target != "" && activity["display_target"] != tc.target) {
			t.Fatalf("search: %+v %v", activity, err)
		}
	}
}

func TestCodexUnknownCitationMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	delta := json.RawMessage(`{"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":"message","delta":"Claim.\ue200cite\ue202turn9search0\ue201 After."}}`)
	cmd := exec.Command(binary)
	cmd.Stdin = bytes.NewReader(delta)
	output, err := cmd.Output()
	if err != nil {
		t.Fatal(err)
	}
	var events []struct {
		Kind    string `json:"kind"`
		Payload string `json:"payload"`
	}
	if err = json.Unmarshal(output, &events); err != nil {
		t.Fatal(err)
	}
	if len(events) != 1 || events[0].Kind != "textDelta" || events[0].Payload != "Claim. After." {
		t.Fatalf("unexpected Rust citation projection: %+v", events)
	}
	thread := "thread"
	projected, err := projectCodexText(delta, &StableProjectionState{CodexThread: &thread})
	if err != nil || projected.kind != "text" || projected.text != events[0].Payload {
		t.Fatalf("Go citation projection differs: %+v %v", projected, err)
	}
}

func TestCodexCitationsAcrossPagesAndRollback(t *testing.T) {
	turn, thread := "00000000-0000-4000-8000-000000000001", "thread"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	state := StableProjectionState{CodexThread: &thread}
	counter := 1
	newID := func() (string, error) { counter++; return fmt.Sprintf("00000000-0000-4000-8000-%012d", counter), nil }
	first := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"turn/started","params":{"threadId":"thread","turn":{"id":"turn"}}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"type":"webSearch","id":"search","action":{"type":"search","query":"cats"},"results":[{"ref_id":"r1","url":"https://example.test/a(b)"},{"refId":"r2","url":"https://example.test/two"}]}}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":"message","delta":"Claim.\ue200ci"}}}}`),
	}
	cols, session, state, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, first, 5, 5000, newID, state)
	if err != nil || state.CodexCitationBuffer != "\ue200ci" {
		t.Fatalf("first page: %+v %v", state, err)
	}
	second := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","itemId":"message","delta":"te\ue202r1\ue202r2\ue201\nNext. \ue200cite\ue202r2\ue201"}}}}`)}
	cols, session, state, err = ProjectStablePage(cols, session, second, 6, 6000, newID, state)
	if err != nil || !strings.Contains(string(session["messages"]), `Claim.[1](https://example.test/a\\(b\\)) [2](https://example.test/two)\nNext. [2](https://example.test/two)`) {
		t.Fatalf("citations: %s %+v %v", session["messages"], state, err)
	}
	before := state.CodexCitationNumbers["r1"]
	failed := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"turn","item":{"type":"webSearch","id":"other","results":[{"ref_id":"r3","url":"https://bad.test"}]}}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn","delta":"\ue200cite\ue202r3\ue201"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/started","params":{"threadId":"thread","turnId":"turn","item":{"type":"unportedTool"}}}}}`),
	}
	_, _, unchanged, err := ProjectStablePage(cols, session, failed, 7, 7000, newID, state)
	if err == nil || unchanged.CodexCitationNumbers["r1"] != before || unchanged.CodexCitationNumbers["r3"] != 0 || unchanged.CodexCitations["r3"] != "" || state.CodexCitations["r3"] != "" {
		t.Fatalf("failed page mutated committed citation state: %+v %v", unchanged, err)
	}
}
