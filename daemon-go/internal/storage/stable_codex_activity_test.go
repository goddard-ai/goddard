package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestCodexMCPActivityOutputAndUnsupportedClassifications(t *testing.T) {
	activity, err := codexMCPActivity(json.RawMessage(`{"type":"mcpToolCall","id":"call","tool":"mcp__desktop__js","arguments":{"title":"Inspect","code":"x"},"result":{"structuredContent":{"n":1},"content":[{"type":"text","text":"ignored"},{"type":"image","data":"YWJj"}]}}`), true)
	if err != nil || activity["title"] != "Inspect" || activity["display_target"] != "Inspect" || activity["tool_name"] != "js" || activity["mcp_server"] != "desktop" || activity["output"] != "{\n  \"n\": 1\n}" {
		t.Fatalf("MCP projection: %+v %v", activity, err)
	}
	if urls, ok := activity["image_urls"].([]string); !ok || len(urls) != 1 || urls[0] != "data:image/png;base64,YWJj" {
		t.Fatalf("MCP images: %+v", activity)
	}
	activity, err = codexMCPActivity(json.RawMessage(`{"type":"mcpToolCall","tool":"js","status":"failed","error":{"message":"  denied\nmore  "},"result":{"content":[{"type":"text","text":"ignored"}]}}`), true)
	if err != nil || activity["failed"] != true || activity["output"] != "denied\nmore" || activity["detail"] != "denied" {
		t.Fatalf("MCP failure: %+v %v", activity, err)
	}
	for _, raw := range []string{
		`{"type":"mcpToolCall","tool":"write_file","arguments":{"path":"x","oldString":"a\nb","newString":"b\na"}}`,
	} {
		if _, err = codexMCPActivity(json.RawMessage(raw), false); err == nil {
			t.Fatal("unported file metadata was accepted")
		}
	}
}

func TestStableActivityUpsertKeepsOriginalTranscriptPosition(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	state := StableProjectionState{CodexThread: &thread}
	ids := []string{"00000000-0000-4000-8000-000000000002", "00000000-0000-4000-8000-000000000003", "00000000-0000-4000-8000-000000000004"}
	newID := func() (string, error) { id := ids[0]; ids = ids[1:]; return id, nil }
	first := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/started","params":{"threadId":"thread","turnId":"native","item":{"id":"mcp","type":"mcpToolCall","tool":"js","arguments":{"title":"Inspect"}}}}}}`)}
	columns, session, state, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, first, 5, 5000, newID, state)
	if err != nil {
		t.Fatal(err)
	}
	second := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"native","itemId":"text","delta":"after"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"mcp","type":"mcpToolCall","tool":"js","arguments":{"title":"Inspect"},"result":{"content":[{"type":"text","text":"done"}]}}}}}}`),
	}
	_, session, _, err = ProjectStablePage(columns, session, second, 6, 6000, newID, state)
	blocks := string(session["transcript_blocks"])
	if err != nil || strings.Count(blocks, `"source_id":"mcp"`) != 1 || !strings.Contains(blocks, `"id":"00000000-0000-4000-8000-000000000002"`) || !strings.Contains(blocks, `"output":"done"`) || !strings.Contains(blocks, `"after_message":0`) {
		t.Fatalf("upsert: %s %v", blocks, err)
	}
}

func TestClassifiedMCPReadReplaysIntoTranscript(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	state := StableProjectionState{CodexThread: &thread}
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"read","type":"mcpToolCall","tool":"read_file","arguments":{"path":"src/main.go"}}}}}}`)}
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, events, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, state)
	blocks := string(session["transcript_blocks"])
	if err != nil || !strings.Contains(blocks, `"kind":"fileRead"`) || !strings.Contains(blocks, `"display_target":"src/main.go"`) {
		t.Fatalf("file read activity not projected: %v", err)
	}
}

func TestClassifiedMCPPlanReplaysIntoTranscript(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	state := StableProjectionState{CodexThread: &thread}
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"plan","type":"mcpToolCall","tool":"todo_write","arguments":{"title":"Update plan"}}}}}}`)}
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, events, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, state)
	blocks := string(session["transcript_blocks"])
	if err != nil || !strings.Contains(blocks, `"kind":"plan"`) || !strings.Contains(blocks, `"title":"Update plan"`) {
		t.Fatalf("plan activity not projected: %v", err)
	}
}

func TestClassifiedMCPCommandReplaysIntoTranscript(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	state := StableProjectionState{CodexThread: &thread}
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"cmd","type":"mcpToolCall","tool":"shell","arguments":{"command":"echo hello"},"result":{"content":[{"type":"text","text":"hello"}]}}}}}}`)}
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, events, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, state)
	blocks := string(session["transcript_blocks"])
	if err != nil || !strings.Contains(blocks, `"kind":"command"`) || !strings.Contains(blocks, `"arguments":"echo hello"`) || !strings.Contains(blocks, `"output":"hello"`) {
		t.Fatalf("command activity not projected: %v", err)
	}
}

func TestMCPPatchReplaysAndUsesAdditionalFileMetadata(t *testing.T) {
	command := "apply_patch\n*** Begin Patch\n*** Add File: file.txt\n+hello\n*** End Patch"
	item, _ := json.Marshal(map[string]any{"id": "patch", "type": "mcpToolCall", "tool": "shell", "arguments": map[string]any{"command": command}})
	event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":` + string(item) + `}}}}`)
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, StableProjectionState{CodexThread: &thread})
	blocks := string(session["transcript_blocks"])
	if err != nil || !strings.Contains(blocks, `"kind":"fileChange"`) || !strings.Contains(blocks, `"path":"file.txt"`) {
		t.Fatalf("patch activity not projected: %v", err)
	}
	extraMetadata, _ := json.Marshal(map[string]any{"id": "patch", "type": "mcpToolCall", "tool": "shell", "arguments": map[string]any{"command": command, "path": "another.txt"}})
	activity, err := codexMCPActivity(extraMetadata, true)
	if err != nil {
		t.Fatal(err)
	}
	changes := activity["file_changes"].([]map[string]any)
	if len(changes) != 1 || changes[0]["path"] != "another.txt" {
		t.Fatal("source file metadata did not replace patch")
	}
}

func TestMCPFileWriteReplaysIntoTranscript(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"write","type":"mcpToolCall","tool":"write_file","arguments":{"path":"file.txt","content":"hello"}}}}}}`)
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, StableProjectionState{CodexThread: &thread})
	blocks := string(session["transcript_blocks"])
	if err != nil || !strings.Contains(blocks, `"kind":"fileChange"`) || !strings.Contains(blocks, `"path":"file.txt"`) {
		t.Fatalf("file write activity not projected: %v", err)
	}
}

func TestMCPFileChangeCollectionReplaysIntoTranscript(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"changes":[{"path":"first","type":"add","content":"one"},{"path":"second","type":"add","content":"two"}]}}}}}}`)
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, StableProjectionState{CodexThread: &thread})
	blocks := string(session["transcript_blocks"])
	if err != nil || !strings.Contains(blocks, `"path":"first"`) || !strings.Contains(blocks, `"path":"second"`) {
		t.Fatalf("file change collection not projected: %v", err)
	}
}

func TestMCPMappedFileChangesReplayInOrder(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"changes":{"z.txt":{"content":"one"},"a.txt":{"content":"two"}}}}}}}}`)
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, StableProjectionState{CodexThread: &thread})
	blocks := string(session["transcript_blocks"])
	z, a := strings.Index(blocks, `"path":"z.txt"`), strings.Index(blocks, `"path":"a.txt"`)
	if err != nil || z < 0 || a <= z {
		t.Fatalf("mapped changes were not projected in order: %v", err)
	}
}

func TestMCPNestedFileChangeReplaysIntoTranscript(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"input":{"args":{"path":"nested.txt","content":"hello"}}}}}}}}`)
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, StableProjectionState{CodexThread: &thread})
	if err != nil || !strings.Contains(string(session["transcript_blocks"]), `"path":"nested.txt"`) {
		t.Fatalf("nested file change not projected: %v", err)
	}
}

func TestMCPNestedArrayFileChangesReplay(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"edit","type":"mcpToolCall","tool":"edit_file","arguments":{"input":[{"path":"one","content":"a"},{"input":{"path":"two","content":"b"}}]}}}}}}`)
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, StableProjectionState{CodexThread: &thread})
	blocks := string(session["transcript_blocks"])
	if err != nil || !strings.Contains(blocks, `"path":"one"`) || !strings.Contains(blocks, `"path":"two"`) {
		t.Fatalf("nested array file changes not projected: %v", err)
	}
}

func TestMCPEventFileMetadataReplaysIntoTranscript(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread"
	item, _ := json.Marshal(map[string]any{"id": "edit", "type": "mcpToolCall", "tool": "edit_file", "path": "root", "content": "first", "arguments": map[string]any{"path": "nested", "content": "second"}})
	event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":` + string(item) + `}}}}`)
	_, session, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }, StableProjectionState{CodexThread: &thread})
	blocks := string(session["transcript_blocks"])
	if err != nil || !strings.Contains(blocks, `"path":"root"`) || !strings.Contains(blocks, `"path":"nested"`) {
		t.Fatalf("event file metadata not projected: %v", err)
	}
}
