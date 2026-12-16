package storage

import (
	"encoding/json"
	"fmt"
	"strings"
	"testing"
)

func TestCodexDiagnosticsProjectAndUpsert(t *testing.T) {
	thread, turn := "thread", "00000000-0000-4000-8000-000000000001"
	state := StableProjectionState{CodexThread: &thread}
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	ids := 1
	newID := func() (string, error) { ids++; return fmt.Sprintf("00000000-0000-4000-8000-%012d", ids), nil }
	events := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"error","params":{"threadId":"thread","turnId":"native","error":{"message":"retry 1","additionalDetails":"disconnected"},"willRetry":true}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"error","params":{"threadId":"thread","turnId":"native","error":{"message":"retry 2","additionalDetails":"disconnected"},"willRetry":true}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"warning","params":{"threadId":"thread","message":"Transport fallback"}}}}`),
	}
	var emitted []StableDriverEvent
	columns, candidate, err := projectStablePage(SessionColumns{Provider: "codex", Status: "working"}, session, events, 5, 5000, newID, &state, &emitted, nil)
	blocks := string(candidate["transcript_blocks"])
	if err != nil || columns.Status != "working" || len(emitted) != 3 || strings.Count(blocks, `"source_id":"codex-retry:native"`) != 1 || !strings.Contains(blocks, `"detail":"retry 2: disconnected"`) || !strings.Contains(blocks, `"source_id":"codex-warning:thread"`) {
		t.Fatalf("diagnostics: %s %+v %v", blocks, emitted, err)
	}
	terminal := json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"error","params":{"error":{"message":"thread already has an active writer"},"willRetry":false}}}}`)
	emitted = nil
	columns, candidate, err = projectStablePage(columns, candidate, []json.RawMessage{terminal}, 6, 6000, newID, &state, &emitted, nil)
	if err != nil || columns.Status != "failed" || len(emitted) != 1 || emitted[0].Kind != "localizedError" || !strings.Contains(string(emitted[0].Payload), `"key":"errors.codex_thread_active_writer"`) || !strings.Contains(string(candidate["messages"]), "This Codex thread is already in use.") {
		t.Fatalf("terminal: %s %+v %v", candidate["messages"], emitted, err)
	}
}

func TestCodexDiagnosticLegacyAndStartup(t *testing.T) {
	for _, tc := range []struct{ method, raw, kind, text string }{
		{"error", `{"message":"legacy"}`, "error", "legacy"},
		{"mcpServer/startupStatus/updated", `{"status":"failed","name":"server","error":"offline"}`, "error", "server: offline"},
		{"mcpServer/startupStatus/updated", `{"status":"ready"}`, "ignore", ""},
		{"error", `{"error":{"message":null},"message":"not selected"}`, "ignore", ""},
	} {
		result := codexDiagnostic(tc.method, json.RawMessage(tc.raw))
		if result.kind != tc.kind || result.text != tc.text {
			t.Fatalf("%s: %+v", tc.method, result)
		}
	}
}
