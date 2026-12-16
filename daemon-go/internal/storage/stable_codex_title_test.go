package storage

import (
	"encoding/json"
	"testing"
)

func TestCodexTitlePreservesUserAndGeneratedNames(t *testing.T) {
	for _, tc := range []struct {
		name, title, auto, prompt, incoming, want string
		foreign                                   bool
	}{
		{"prompt replaced", "New task", "first prompt", "true", `<project-map>private context</project-map> Fix login`, "Fix login", false},
		{"generated preserved", "New task", "Existing name", "false", "Later name", "Existing name", false},
		{"explicit preserved", "User title", "first prompt", "true", "Later name", "first prompt", false},
		{"invalid ignored", "New task", "first prompt", "true", `<project-memory>incomplete`, "first prompt", false},
		{"foreign ignored", "New task", "first prompt", "true", "Foreign name", "first prompt", true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			thread := "thread"
			state := StableProjectionState{CodexThread: &thread}
			auto := tc.auto
			columns := SessionColumns{Provider: "codex", Title: tc.title, AutoTitle: &auto}
			session := map[string]json.RawMessage{"turns": json.RawMessage(`[]`), "messages": json.RawMessage(`[]`), "auto_title_is_prompt": json.RawMessage(tc.prompt)}
			incoming, _ := json.Marshal(tc.incoming)
			actualThread := "thread"
			if tc.foreign {
				actualThread = "child"
			}
			event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"thread/name/updated","params":{"threadId":"` + actualThread + `","threadName":` + string(incoming) + `}}}}`)
			var emitted []StableDriverEvent
			updated, candidate, err := projectStablePage(columns, session, []json.RawMessage{event}, 9, 9000, func() (string, error) { return "", nil }, &state, &emitted, nil)
			if err != nil || updated.AutoTitle == nil || *updated.AutoTitle != tc.want {
				t.Fatalf("title: %+v %s %v", updated, candidate["auto_title"], err)
			}
			if tc.foreign && len(emitted) != 0 {
				t.Fatalf("foreign event emitted: %+v", emitted)
			}
			if !tc.foreign && (len(emitted) != 1 || emitted[0].Kind != "autoTitleUpdated" || string(emitted[0].Payload) != string(incoming)) {
				t.Fatalf("title event: %+v", emitted)
			}
			if tc.name == "prompt replaced" && (string(candidate["auto_title"]) != `"Fix login"` || len(candidate["auto_title_is_prompt"]) != 0) {
				t.Fatalf("placeholder not cleared: %+v", candidate)
			}
		})
	}
}

func TestStripInjectedPromptBlocks(t *testing.T) {
	for _, tc := range []struct{ input, want string }{
		{"<project-map>x</project-map>\n<goddard-agent>y</goddard-agent> Real title", "Real title"},
		{"<project-memory>truncated", ""},
		{"Mention <project-memory> without closing", "Mention <project-memory> without closing"},
		{"One <project-map>x</project-map> two", "One  two"},
	} {
		if got := stripInjectedPromptBlocks(tc.input); got != tc.want {
			t.Fatalf("%q: got %q want %q", tc.input, got, tc.want)
		}
	}
}
