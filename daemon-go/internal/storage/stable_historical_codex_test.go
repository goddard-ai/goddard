package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestLateCodexMCPCompletionUpdatesOnlyOwnedActivity(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	const runtime = "10000000-0000-4000-8000-000000000003"
	const oldActivity = "10000000-0000-4000-8000-000000000004"
	const nextActivity = "10000000-0000-4000-8000-000000000005"
	oldBlock := `{"after_message":0,"turn_id":"` + old + `","content":{"kind":"activities","data":[{"id":"` + oldActivity + `","source_id":"shared","kind":"tool","title":"Original","complete":false,"failed":false}]}}`
	nextBlock := `{"after_message":0,"turn_id":"` + successor + `","content":{"kind":"activities","data":[{"id":"` + nextActivity + `","source_id":"shared","kind":"tool","title":"Successor","complete":false,"failed":false}]}}`
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + old + `","status":"completed"},{"id":"` + successor + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[` + oldBlock + `,` + nextBlock + `]`)}
	thread, nextNative := "thread", "successor-native"
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}, CodexThread: &thread, CodexTurn: &nextNative, CodexTextCursors: map[string]stableCodexTextCursor{runtime: {Thread: thread, NativeTurn: "old-native", Next: 1}}}
	event := json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"old-native","item":{"id":"shared","type":"mcpToolCall","tool":"search","arguments":{"query":"q"},"result":{"content":[{"type":"text","text":"result"}]}}}}}}`)
	var emitted []StableDriverEvent
	_, got, err := projectStablePage(SessionColumns{Provider: "codex", Status: "working"}, session, []json.RawMessage{event}, 4, 4000, func() (string, error) { t.Fatal("completion invented activity identity"); return "", nil }, &state, &emitted, nil)
	if err != nil {
		t.Fatal(err)
	}
	var blocks []map[string]json.RawMessage
	if json.Unmarshal(got["transcript_blocks"], &blocks) != nil || len(blocks) != 2 {
		t.Fatalf("blocks: %s", got["transcript_blocks"])
	}
	oldItems, err := stableBlockActivities(blocks[0])
	if err != nil || len(oldItems) != 1 || jsonString(oldItems[0]["id"]) != oldActivity || string(oldItems[0]["complete"]) != "true" || !strings.Contains(string(oldItems[0]["output"]), "result") {
		t.Fatalf("old activity: %s %v", blocks[0]["content"], err)
	}
	nextItems, err := stableBlockActivities(blocks[1])
	if err != nil || len(nextItems) != 1 || jsonString(nextItems[0]["id"]) != nextActivity || jsonString(nextItems[0]["title"]) != "Successor" || string(nextItems[0]["complete"]) != "false" || *state.CodexTurn != nextNative {
		t.Fatalf("successor changed: %s %v", blocks[1]["content"], err)
	}
	if len(emitted) != 1 || emitted[0].Kind != "historicalTranscriptSnapshot" || !strings.Contains(string(emitted[0].Payload), `"historicalUpdates":null`) {
		t.Fatalf("historical notification: %+v", emitted)
	}
	if strings.Contains(string(session["transcript_blocks"]), "result") {
		t.Fatal("projection mutated source")
	}
	for _, tc := range []struct{ name, blocks, payload string }{
		{"ambiguous activity", `[` + oldBlock + `,` + oldBlock + `]`, string(event)},
		{"foreign thread", `[` + oldBlock + `]`, strings.Replace(string(event), `"threadId":"thread"`, `"threadId":"foreign"`, 1)},
		{"foreign native turn", `[` + oldBlock + `]`, strings.Replace(string(event), `"turnId":"old-native"`, `"turnId":"foreign-native"`, 1)},
		{"missing native turn", `[` + oldBlock + `]`, strings.Replace(string(event), `"turnId":"old-native",`, ``, 1)},
		{"unknown item", `[` + oldBlock + `]`, strings.Replace(string(event), `"mcpToolCall"`, `"unknown"`, 1)},
	} {
		t.Run(tc.name, func(t *testing.T) {
			candidate := map[string]json.RawMessage{"turns": session["turns"], "messages": session["messages"], "transcript_blocks": json.RawMessage(tc.blocks)}
			_, rejected, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, candidate, []json.RawMessage{json.RawMessage(tc.payload)}, 4, 4000, func() (string, error) { return "", nil }, state)
			if err == nil || rejected != nil {
				t.Fatal("unqualified late activity was acknowledged")
			}
		})
	}
}

func TestLateCodexFileChangePreservesTurnAndActivityIdentity(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	const runtime = "10000000-0000-4000-8000-000000000003"
	const activityID = "10000000-0000-4000-8000-000000000004"
	const successorID = "10000000-0000-4000-8000-000000000005"
	oldBlock := `{"after_message":0,"turn_id":"` + old + `","content":{"kind":"activities","data":[{"id":"` + activityID + `","source_id":"patch","kind":"fileChange","title":"File Change","complete":true,"failed":false}]}}`
	nextBlock := `{"after_message":0,"turn_id":"` + successor + `","content":{"kind":"activities","data":[{"id":"` + successorID + `","source_id":"patch","kind":"fileChange","title":"Successor","complete":false,"failed":false}]}}`
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + old + `","status":"completed"},{"id":"` + successor + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[` + oldBlock + `,` + nextBlock + `]`)}
	thread, nextNative := "thread", "successor-native"
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}, CodexThread: &thread, CodexTurn: &nextNative, CodexTextCursors: map[string]stableCodexTextCursor{runtime: {Thread: thread, NativeTurn: "old-native", Next: 1}}}
	event := json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"old-native","item":{"id":"patch","type":"fileChange","status":"completed","changes":[{"path":"src/a.go","kind":"update","diff":"@@ -1 +1 @@\n-old\n+late\n"}]}}}}}`)
	var emitted []StableDriverEvent
	_, got, err := projectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 4, 4000, func() (string, error) { t.Fatal("completion invented identity"); return "", nil }, &state, &emitted, nil)
	if err != nil {
		t.Fatal(err)
	}
	var blocks []map[string]json.RawMessage
	if json.Unmarshal(got["transcript_blocks"], &blocks) != nil || len(blocks) != 2 {
		t.Fatalf("blocks: %s", got["transcript_blocks"])
	}
	items, err := stableBlockActivities(blocks[0])
	if err != nil || len(items) != 1 || jsonString(items[0]["id"]) != activityID || !strings.Contains(string(items[0]["file_changes"]), "+late") || string(items[0]["complete"]) != "true" {
		t.Fatalf("old change: %s %v", blocks[0]["content"], err)
	}
	next, err := stableBlockActivities(blocks[1])
	if err != nil || len(next) != 1 || jsonString(next[0]["id"]) != successorID || jsonString(next[0]["title"]) != "Successor" || *state.CodexTurn != nextNative {
		t.Fatalf("successor changed: %s %v", blocks[1]["content"], err)
	}
	if len(emitted) != 1 || emitted[0].Kind != "historicalTranscriptSnapshot" || !strings.Contains(string(emitted[0].Payload), `"historicalUpdates":null`) {
		t.Fatalf("notification: %+v", emitted)
	}
	for _, tc := range []struct{ name, blocks, payload string }{
		{"wrong kind", `[` + strings.Replace(oldBlock, `"kind":"fileChange"`, `"kind":"tool"`, 1) + `]`, string(event)},
		{"unsupported metadata", `[` + oldBlock + `]`, strings.Replace(string(event), `"path":"src/a.go"`, `"unknown":true,"path":"src/a.go"`, 1)},
	} {
		t.Run(tc.name, func(t *testing.T) {
			input := map[string]json.RawMessage{"turns": session["turns"], "messages": session["messages"], "transcript_blocks": json.RawMessage(tc.blocks)}
			_, rejected, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, input, []json.RawMessage{json.RawMessage(tc.payload)}, 4, 4000, func() (string, error) { return "", nil }, state)
			if err == nil || rejected != nil {
				t.Fatal("unqualified late file change was acknowledged")
			}
		})
	}
}

func TestLateCodexUnseenCompletionCreatesOneHistoricalActivity(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	const runtime = "10000000-0000-4000-8000-000000000003"
	const newID = "10000000-0000-4000-8000-000000000004"
	const successorID = "10000000-0000-4000-8000-000000000005"
	thread, nextNative := "thread", "next-native"
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}, CodexThread: &thread, CodexTurn: &nextNative, CodexTextCursors: map[string]stableCodexTextCursor{runtime: {Thread: thread, NativeTurn: "old-native", Next: 1}}}
	for _, tc := range []struct{ name, item, expectedKind string }{
		{"compaction", `{"id":"shared","type":"contextCompaction"}`, "tool"},
		{"generation", `{"id":"shared","type":"imageGeneration","status":"completed","result":"aGVsbG8="}`, "tool"},
		{"collaboration", `{"id":"shared","type":"collabAgentToolCall","tool":"wait","agentsStates":{"a":{"status":"completed"}}}`, "tool"},
		{"mcp", `{"id":"shared","type":"mcpToolCall","tool":"search","result":{"content":[{"type":"text","text":"answer"}]}}`, "search"},
		{"file", `{"id":"shared","type":"fileChange","changes":[{"path":"a.go","kind":"update","diff":"@@ -1 +1 @@\n-old\n+new\n"}]}`, "fileChange"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			session := map[string]json.RawMessage{
				"turns":             json.RawMessage(`[{"id":"` + old + `","status":"completed"},{"id":"` + successor + `","status":"running"}]`),
				"messages":          json.RawMessage(`[]`),
				"transcript_blocks": json.RawMessage(`[{"after_message":0,"turn_id":"` + successor + `","content":{"kind":"activities","data":[{"id":"` + successorID + `","source_id":"shared","kind":"tool","title":"Successor","complete":false,"failed":false}]}}]`),
			}
			event := json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"old-native","item":` + tc.item + `}}}}`)
			calls := 0
			_, got, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event, event}, 5, 5000, func() (string, error) { calls++; return newID, nil }, state)
			if err != nil || calls != 1 {
				t.Fatalf("new activity projection: calls=%d %v", calls, err)
			}
			var blocks []map[string]json.RawMessage
			if json.Unmarshal(got["transcript_blocks"], &blocks) != nil || len(blocks) != 2 || jsonString(blocks[0]["turn_id"]) != old || jsonString(blocks[1]["turn_id"]) != successor {
				t.Fatalf("block ownership: %s", got["transcript_blocks"])
			}
			items, err := stableBlockActivities(blocks[0])
			if err != nil || len(items) != 1 || jsonString(items[0]["id"]) != newID || jsonString(items[0]["kind"]) != tc.expectedKind || jsonString(items[0]["source_id"]) != "shared" {
				t.Fatalf("old activity: %s %v", blocks[0]["content"], err)
			}
			entries, err := FlattenTranscript(got)
			if err != nil || len(entries) != 2 || entries[0].ID != newID || entries[1].ID != successorID {
				t.Fatalf("transcript order: %+v %v", entries, err)
			}
			if *state.CodexTurn != nextNative || strings.Contains(string(session["transcript_blocks"]), newID) {
				t.Fatal("successor or source was changed")
			}
			if _, rejected, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 5, 5000, func() (string, error) { return successorID, nil }, state); err == nil || rejected != nil {
				t.Fatal("duplicate activity identity was accepted")
			}
		})
	}
}

func TestLateCodexUnseenActivityRejectsUnownedMessageBoundary(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	thread := "thread"
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}, CodexThread: &thread}
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + old + `","status":"completed"}]`), "messages": json.RawMessage(`[{"id":"10000000-0000-4000-8000-000000000003","role":"system","content":"unowned","created_at":1,"streaming":false}]`), "transcript_blocks": json.RawMessage(`[]`)}
	event := json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"method":"item/completed","params":{"threadId":"thread","item":{"id":"tool","type":"mcpToolCall","tool":"search"}}}}}`)
	_, got, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 1, 1000, func() (string, error) { return "10000000-0000-4000-8000-000000000004", nil }, state)
	if err == nil || got != nil {
		t.Fatal("ambiguous unowned message was assigned a historical activity")
	}
}

func TestLateCodexCommandCompletesBackgroundWithoutReplacingSuccessor(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	const runtime = "10000000-0000-4000-8000-000000000003"
	const activityID = "10000000-0000-4000-8000-000000000004"
	thread, nextNative := "thread", "next-native"
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}, CodexThread: &thread, CodexTurn: &nextNative, CodexTextCursors: map[string]stableCodexTextCursor{runtime: {Thread: thread, NativeTurn: "old-native", Next: 1}}, ReasoningPending: map[string]uint8{runtime: 1}}
	oldBlock := `{"after_message":0,"turn_id":"` + old + `","content":{"kind":"activities","data":[{"id":"` + activityID + `","source_id":"cmd","kind":"command","title":"pwd","complete":false,"failed":false}]}}`
	nextBlock := `{"after_message":0,"turn_id":"` + successor + `","content":{"kind":"activities","data":[{"id":"10000000-0000-4000-8000-000000000005","source_id":"next","kind":"command","title":"next","complete":false,"failed":false}]}}`
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + old + `","status":"completed"},{"id":"` + successor + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[` + oldBlock + `,` + nextBlock + `]`)}
	event := json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"old-native","item":{"id":"cmd","type":"commandExecution","command":"pwd","status":"completed","aggregatedOutput":"/tmp\n","exitCode":0}}}}}`)
	var emitted []StableDriverEvent
	_, got, err := projectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 4, 4000, func() (string, error) { t.Fatal("replaced command identity"); return "", nil }, &state, &emitted, nil)
	if err != nil {
		t.Fatal(err)
	}
	var blocks []map[string]json.RawMessage
	if json.Unmarshal(got["transcript_blocks"], &blocks) != nil || len(blocks) != 2 {
		t.Fatalf("blocks: %s", got["transcript_blocks"])
	}
	items, err := stableBlockActivities(blocks[0])
	if err != nil || len(items) != 1 || jsonString(items[0]["id"]) != activityID || string(items[0]["complete"]) != "true" || !strings.Contains(string(items[0]["output"]), "Exit code: 0") {
		t.Fatalf("command: %s %v", blocks[0]["content"], err)
	}
	if len(emitted) != 2 || emitted[0].Kind != "backgroundWork" || !strings.Contains(string(emitted[0].Payload), `"status":"completed"`) || !strings.Contains(string(emitted[0].Payload), `"providerId":"cmd"`) || emitted[1].Kind != "historicalTranscriptSnapshot" || *state.CodexTurn != nextNative || state.ReasoningPending[runtime] != 0 || state.ReasoningPendingChanges[runtime] != 0 {
		t.Fatalf("command events: %+v", emitted)
	}
	for _, tc := range []struct{ name, block string }{
		{"later source", strings.Replace(nextBlock, `"source_id":"next"`, `"source_id":"cmd"`, 1)},
		{"unowned source", strings.Replace(oldBlock, `"turn_id":"`+old+`"`, `"turn_id":null`, 1)},
	} {
		t.Run(tc.name, func(t *testing.T) {
			input := map[string]json.RawMessage{"turns": session["turns"], "messages": session["messages"], "transcript_blocks": json.RawMessage(`[` + oldBlock + `,` + tc.block + `]`)}
			_, rejected, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, input, []json.RawMessage{event}, 4, 4000, func() (string, error) { return "", nil }, state)
			if err == nil || rejected != nil {
				t.Fatal("ambiguous process completion was acknowledged")
			}
		})
	}
}

func TestLateCodexActivityRequiresNativeTurnEvidence(t *testing.T) {
	const product = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	thread := "thread"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + product + `","status":"completed"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	event := json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"method":"item/completed","params":{"threadId":"thread","turnId":"native","item":{"id":"tool","type":"mcpToolCall","tool":"search"}}}}}`)
	base := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: product}, CodexThread: &thread}
	newID := func() (string, error) { return "10000000-0000-4000-8000-000000000003", nil }
	if _, got, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 1, 1000, newID, base); err == nil || got != nil {
		t.Fatal("activity without native turn evidence accepted")
	}
	base.CodexReasoningCursors = map[string]stableCodexReasoningCursor{runtime: {Thread: thread, NativeTurn: "native", Item: "reason", Index: 0}}
	if _, _, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 1, 1000, newID, base); err != nil {
		t.Fatalf("reasoning cursor did not qualify activity: %v", err)
	}
	base.CodexTextCursors = map[string]stableCodexTextCursor{runtime: {Thread: thread, NativeTurn: "foreign", Next: 1}}
	if _, got, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 1, 1000, newID, base); err == nil || got != nil {
		t.Fatal("conflicting parser owners accepted")
	}
}
