package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
)

func TestCodexTextCursorOwnershipAndDeletion(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "10000000-0000-4000-8000-000000000001", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: "10000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	const turn = "10000000-0000-4000-8000-000000000004"
	const product = "10000000-0000-4000-8000-000000000005"
	cursor := stableCodexTextCursor{Thread: "thread", NativeTurn: "native", Citations: map[string]string{"r": "https://example.test"}, Numbers: map[string]uint64{"r": 1}, Buffer: "partial", Next: 2}
	if err := recordStableCodexTextCursors(ctx, conn, row, map[string]*stableCodexTextCursor{turn: &cursor}, nil); err == nil {
		t.Fatal("unowned cursor accepted")
	}
	if err := recordStableCodexTextCursors(ctx, conn, row, map[string]*stableCodexTextCursor{turn: &cursor}, map[string]bool{turn: true}); err != nil {
		t.Fatalf("host-observed cursor before association: %v", err)
	}
	beforeAssociation, err := loadStableCodexTextCursors(ctx, conn, row)
	if err != nil || beforeAssociation[turn].Buffer != "partial" {
		t.Fatalf("unassociated cursor not recovered: %+v %v", beforeAssociation, err)
	}
	if err := recordStableRuntimeTurnProducts(ctx, conn, row, map[string]string{turn: product}); err != nil {
		t.Fatal(err)
	}
	if err := recordStableCodexTextCursors(ctx, conn, row, map[string]*stableCodexTextCursor{turn: &cursor}, nil); err != nil {
		t.Fatal(err)
	}
	changed := cursor
	changed.NativeTurn = "other"
	if err := recordStableCodexTextCursors(ctx, conn, row, map[string]*stableCodexTextCursor{turn: &changed}, nil); err == nil {
		t.Fatal("different native owner replaced cursor")
	}
	saved, err := loadStableCodexTextCursors(ctx, conn, row)
	if err != nil || saved[turn].Buffer != "partial" || saved[turn].Numbers["r"] != 1 {
		t.Fatalf("saved cursor: %+v %v", saved, err)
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
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_codex_text_cursors`).Scan(&count); err != nil || count != 0 {
		t.Fatalf("deleted task cursor: %d %v", count, err)
	}
}

func TestCodexTextCursorRestoresCitationAndMessageBoundary(t *testing.T) {
	const product = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	thread := "thread"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + product + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	state := StableProjectionState{CodexThread: &thread, RuntimeTurnProducts: map[string]string{runtime: product}}
	newID := func() (string, error) { return "10000000-0000-4000-8000-000000000003", nil }
	event := func(method string, params map[string]any) json.RawMessage {
		params["threadId"] = "thread"
		raw, _ := json.Marshal(map[string]any{"event": map[string]any{"kind": "turnDelta", "turnId": runtime, "delta": map[string]any{"method": method, "params": params}}})
		return raw
	}
	first := []json.RawMessage{
		event("turn/started", map[string]any{"turn": map[string]any{"id": "native"}}),
		event("item/completed", map[string]any{"turnId": "native", "item": map[string]any{"type": "webSearch", "id": "s", "results": []any{map[string]any{"ref_id": "a", "url": "https://a.test"}, map[string]any{"ref_id": "b", "url": "https://b.test"}}}}),
		event("item/agentMessage/delta", map[string]any{"turnId": "native", "itemId": "m1", "delta": "one \ue200cite\ue202a\ue201 partial \ue200ci"}),
	}
	cols, saved, firstState, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, first, 3, 3000, newID, state)
	if err != nil || firstState.CodexTextCursors[runtime].Buffer != "\ue200ci" {
		t.Fatalf("first checkpoint: %+v %v", firstState, err)
	}
	restored := StableProjectionState{CodexThread: &thread, RuntimeTurnProducts: map[string]string{runtime: product}, CodexTextCursors: firstState.CodexTextCursors}
	next := []json.RawMessage{event("item/agentMessage/delta", map[string]any{"turnId": "native", "itemId": "m1", "delta": "te\ue202b\ue201"}), event("item/agentMessage/delta", map[string]any{"turnId": "native", "itemId": "m2", "delta": "next"})}
	_, got, final, err := ProjectStablePage(cols, saved, next, 4, 4000, newID, restored)
	if err != nil || !strings.Contains(string(got["messages"]), `one [1](https://a.test) partial [2](https://b.test)\n\nnext`) || final.CodexCitationNumbers["b"] != 2 {
		t.Fatalf("restored citation: %s %+v %v", got["messages"], final, err)
	}
}
