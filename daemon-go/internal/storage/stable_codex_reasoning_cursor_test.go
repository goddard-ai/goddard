package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
)

func TestLateCodexReasoningUsesSavedTurnCursor(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	const runtime = "10000000-0000-4000-8000-000000000003"
	thread, nextNative, nextItem := "thread", "successor-native", "successor-item"
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}, CodexThread: &thread, CodexTurn: &nextNative, CodexReasoningItem: &nextItem, CodexReasoningIndex: 9, CodexReasoningCursors: map[string]stableCodexReasoningCursor{runtime: {Thread: thread, NativeTurn: "old-native", Item: "old-item", Index: 1}}}
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + old + `","status":"completed"},{"id":"` + successor + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[{"after_message":0,"turn_id":"` + old + `","content":{"kind":"activities","data":[{"id":"10000000-0000-4000-8000-000000000004","kind":"reasoning","complete":true,"reasoning":{"content":"before","started_at_ms":1,"finished_at_ms":2}}]}},{"after_message":0,"turn_id":"` + successor + `","content":{"kind":"activities","data":[]}}]`)}
	makeEvent := func(item string, index string, text string) json.RawMessage {
		return json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"method":"item/reasoning/textDelta","params":{"threadId":"thread","turnId":"old-native","itemId":"` + item + `",` + index + `"delta":"` + text + `"}}}}`)
	}
	events := []json.RawMessage{makeEvent("old-item", `"contentIndex":1,`, " same"), makeEvent("old-item", `"contentIndex":2,`, "next")}
	var emitted []StableDriverEvent
	_, got, err := projectStablePage(SessionColumns{Provider: "codex"}, session, events, 3, 3000, func() (string, error) { return "10000000-0000-4000-8000-000000000005", nil }, &state, &emitted, nil)
	if err != nil || !strings.Contains(string(got["transcript_blocks"]), `before same\n\nnext`) || state.CodexReasoningCursors[runtime].Index != 2 || state.CodexReasoningCursorChanges[runtime].Index != 2 {
		t.Fatalf("historical cursor: %s %+v %v", got["transcript_blocks"], state, err)
	}
	if *state.CodexTurn != nextNative || *state.CodexReasoningItem != nextItem || state.CodexReasoningIndex != 9 || len(emitted) != 1 || emitted[0].Kind != "historicalTranscriptSnapshot" {
		t.Fatalf("successor parser changed: %+v events=%+v", state, emitted)
	}
	for _, tc := range []struct {
		name   string
		cursor map[string]stableCodexReasoningCursor
		event  json.RawMessage
	}{
		{"missing cursor", nil, events[0]},
		{"foreign native turn", map[string]stableCodexReasoningCursor{runtime: {Thread: thread, NativeTurn: "different", Item: "old-item", Index: 1}}, events[0]},
		{"foreign thread", map[string]stableCodexReasoningCursor{runtime: {Thread: "different", NativeTurn: "old-native", Item: "old-item", Index: 1}}, events[0]},
		{"unindexed different item", map[string]stableCodexReasoningCursor{runtime: {Thread: thread, NativeTurn: "old-native", Item: "old-item", Index: 1}}, makeEvent("other", "", "bad")},
		{"null indexed different item", map[string]stableCodexReasoningCursor{runtime: {Thread: thread, NativeTurn: "old-native", Item: "old-item", Index: 1}}, makeEvent("other", `"contentIndex":null,`, "bad")},
	} {
		t.Run(tc.name, func(t *testing.T) {
			copyState := state
			copyState.CodexReasoningCursors = tc.cursor
			_, rejected, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{tc.event}, 3, 3000, func() (string, error) { return "", nil }, copyState)
			if err == nil || rejected != nil {
				t.Fatal("unqualified reasoning was acknowledged")
			}
		})
	}
}

func TestCodexReasoningCursorFencesOwnershipAndDeletesWithTask(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "10000000-0000-4000-8000-000000000001", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: "10000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	const turn = "10000000-0000-4000-8000-000000000004"
	const product = "10000000-0000-4000-8000-000000000005"
	value := stableCodexReasoningCursor{Thread: "thread", NativeTurn: "native", Item: "item", Index: 1}
	if err := recordStableRuntimeTurnProducts(ctx, conn, row, map[string]string{turn: product}); err != nil {
		t.Fatal(err)
	}
	if err := recordStableCodexReasoningCursors(ctx, conn, row, map[string]stableCodexReasoningCursor{turn: value}); err != nil {
		t.Fatal(err)
	}
	changed := value
	changed.NativeTurn = "other"
	if err := recordStableCodexReasoningCursors(ctx, conn, row, map[string]stableCodexReasoningCursor{turn: changed}); err == nil {
		t.Fatal("different native owner replaced cursor")
	}
	cursors, err := loadStableCodexReasoningCursors(ctx, conn, row, map[string]string{turn: product})
	if err != nil || cursors[turn] != value {
		t.Fatalf("saved cursor: %+v %v", cursors, err)
	}
	if _, err = loadStableCodexReasoningCursors(ctx, conn, row, nil); err == nil {
		t.Fatal("unbound cursor was accepted")
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err = deleteStoredSessionRows(ctx, conn, row.SessionID); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	var count int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_codex_reasoning_cursors WHERE task_id=?`, row.SessionID).Scan(&count); err != nil || count != 0 {
		t.Fatalf("deleted task cursor: %d %v", count, err)
	}
}

func TestActiveCodexReasoningRestoresCursorForSameTurn(t *testing.T) {
	const product = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	thread := "thread"
	state := StableProjectionState{RuntimeTurnProducts: map[string]string{runtime: product}, CodexThread: &thread, CodexReasoningCursors: map[string]stableCodexReasoningCursor{runtime: {Thread: thread, NativeTurn: "native", Item: "item", Index: 1}}}
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + product + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[{"after_message":0,"turn_id":"` + product + `","content":{"kind":"activities","data":[{"id":"10000000-0000-4000-8000-000000000003","kind":"reasoning","complete":false,"reasoning":{"content":"earlier","started_at_ms":1,"finished_at_ms":0}}]}}]`)}
	event := json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"method":"item/reasoning/textDelta","params":{"threadId":"thread","turnId":"native","itemId":"item","contentIndex":2,"delta":"later"}}}}`)
	_, got, next, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 3, 3000, func() (string, error) { return "10000000-0000-4000-8000-000000000004", nil }, state)
	if err != nil || !strings.Contains(string(got["transcript_blocks"]), `earlier\n\nlater`) || next.CodexReasoningCursorChanges[runtime].Index != 2 {
		t.Fatalf("active cursor restoration: %s %+v %v", got["transcript_blocks"], next, err)
	}
}
