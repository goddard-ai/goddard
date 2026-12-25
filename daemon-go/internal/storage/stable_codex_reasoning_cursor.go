package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type stableCodexReasoningCursor struct {
	Thread, NativeTurn, Item string
	Index                    uint64
}

const stableCodexReasoningCursorSchema = `CREATE TABLE IF NOT EXISTS go_stable_codex_reasoning_cursors (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL, turn_id TEXT NOT NULL, thread_id TEXT NOT NULL,
 native_turn_id TEXT NOT NULL, item_id TEXT NOT NULL, section_index TEXT NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation,turn_id)
)`

func loadStableCodexReasoningCursors(ctx context.Context, conn *sql.Conn, row StableLink, products map[string]string) (map[string]stableCodexReasoningCursor, error) {
	out := make(map[string]stableCodexReasoningCursor)
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_codex_reasoning_cursors')`).Scan(&exists); err != nil || !exists {
		return out, err
	}
	rows, err := conn.QueryContext(ctx, `SELECT turn_id,thread_id,native_turn_id,item_id,section_index FROM go_stable_codex_reasoning_cursors WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	for rows.Next() {
		var turn, index string
		var value stableCodexReasoningCursor
		if err := rows.Scan(&turn, &value.Thread, &value.NativeTurn, &value.Item, &index); err != nil {
			return nil, err
		}
		id, err := wireuuid.Normalize(turn)
		value.Index, _ = strconv.ParseUint(index, 10, 64)
		if err != nil || id != turn || products[turn] == "" || value.Thread == "" || value.NativeTurn == "" || value.Item == "" || strconv.FormatUint(value.Index, 10) != index {
			return nil, errors.New("invalid saved Codex reasoning cursor")
		}
		out[turn] = value
	}
	return out, rows.Err()
}

func recordStableCodexReasoningCursors(ctx context.Context, conn *sql.Conn, row StableLink, changes map[string]stableCodexReasoningCursor) error {
	if len(changes) == 0 {
		return nil
	}
	if _, err := conn.ExecContext(ctx, stableCodexReasoningCursorSchema); err != nil {
		return err
	}
	for turn, value := range changes {
		id, err := wireuuid.Normalize(turn)
		if err != nil || id != turn || value.Thread == "" || value.NativeTurn == "" || value.Item == "" {
			return errors.New("invalid Codex reasoning cursor")
		}
		var qualified bool
		err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_runtime_turn_products WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND runtime_turn_id=?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, turn).Scan(&qualified)
		if err != nil {
			return err
		}
		if !qualified {
			return errors.New("Codex reasoning cursor lacks turn ownership")
		}
		result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_codex_reasoning_cursors(task_id,runtime_instance,runtime_session_id,generation,turn_id,thread_id,native_turn_id,item_id,section_index) VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(task_id,runtime_instance,runtime_session_id,generation,turn_id) DO UPDATE SET item_id=excluded.item_id,section_index=excluded.section_index WHERE thread_id=excluded.thread_id AND native_turn_id=excluded.native_turn_id`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, turn, value.Thread, value.NativeTurn, value.Item, strconv.FormatUint(value.Index, 10))
		if err != nil {
			return err
		}
		if changed, err := result.RowsAffected(); err != nil || changed != 1 {
			return errors.New("Codex reasoning cursor owner changed")
		}
	}
	return nil
}

// projectHistoricalCodexReasoning uses the old turn's saved parser cursor,
// never the successor's live parser state.
func projectHistoricalCodexReasoning(raw json.RawMessage, state *StableProjectionState, turn string) (string, bool, bool, error) {
	fields, err := strictFields(raw, "id", "method", "params")
	if err != nil {
		return "", false, false, err
	}
	method := jsonString(fields["method"])
	if !oneOf(method, "item/reasoning/summaryTextDelta", "item/reasoning/textDelta") {
		return "", false, false, nil
	}
	if fields["id"] != nil || state == nil || state.CodexThread == nil {
		return "", false, true, errors.New("late Codex reasoning requires reconciliation")
	}
	cursor, ok := state.CodexReasoningCursors[turn]
	params, err := strictFields(fields["params"], "threadId", "turnId", "itemId", "delta", "summaryIndex", "contentIndex")
	if err != nil || !ok || cursor.Thread != *state.CodexThread || jsonString(params["threadId"]) != cursor.Thread || jsonString(params["turnId"]) != cursor.NativeTurn || jsonString(params["itemId"]) == "" {
		return "", false, true, errors.New("late Codex reasoning ownership is unavailable")
	}
	// Without an index the native projector keeps its previous item cursor.
	// A different item would otherwise be indistinguishable from a continuation.
	rawIndex, present := params["summaryIndex"]
	if !present {
		rawIndex = params["contentIndex"]
	}
	var index uint64
	indexValid := len(rawIndex) > 0 && !bytes.Equal(bytes.TrimSpace(rawIndex), []byte("null")) && json.Unmarshal(rawIndex, &index) == nil
	if !indexValid && jsonString(params["itemId"]) != cursor.Item {
		return "", false, true, errors.New("late Codex reasoning section is ambiguous")
	}
	local := StableProjectionState{CodexThread: &cursor.Thread, CodexTurn: &cursor.NativeTurn, CodexReasoningItem: &cursor.Item, CodexReasoningIndex: cursor.Index}
	projected, err := projectCodexText(raw, &local)
	if err != nil {
		return "", false, true, err
	}
	if projected.kind == "ignore" {
		return "", false, true, nil
	}
	if projected.kind != "reasoning" || local.CodexReasoningItem == nil || *local.CodexReasoningItem == "" {
		return "", false, true, errors.New("invalid late Codex reasoning")
	}
	cursor.Item, cursor.Index = *local.CodexReasoningItem, local.CodexReasoningIndex
	state.CodexReasoningCursors[turn] = cursor
	state.CodexReasoningCursorChanges[turn] = cursor
	return projected.text, projected.boundary, true, nil
}
