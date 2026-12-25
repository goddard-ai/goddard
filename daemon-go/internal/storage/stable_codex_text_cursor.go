package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// A text cursor belongs to one host turn and is committed with its transcript.
// It includes incomplete citation markers, which have not yet been emitted.
type stableCodexTextCursor struct {
	Thread      string            `json:"thread"`
	NativeTurn  string            `json:"nativeTurn"`
	MessageItem *string           `json:"messageItem"`
	Citations   map[string]string `json:"citations"`
	Numbers     map[string]uint64 `json:"numbers"`
	Buffer      string            `json:"buffer"`
	Next        uint64            `json:"next"`
}

const stableCodexTextCursorSchema = `CREATE TABLE IF NOT EXISTS go_stable_codex_text_cursors (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL, turn_id TEXT NOT NULL, cursor_json TEXT NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation,turn_id)
)`

func loadStableCodexTextCursors(ctx context.Context, conn *sql.Conn, row StableLink) (map[string]stableCodexTextCursor, error) {
	out := make(map[string]stableCodexTextCursor)
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_codex_text_cursors')`).Scan(&exists); err != nil || !exists {
		return out, err
	}
	rows, err := conn.QueryContext(ctx, `SELECT turn_id,cursor_json FROM go_stable_codex_text_cursors WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	for rows.Next() {
		var turn, raw string
		var cursor stableCodexTextCursor
		if err := rows.Scan(&turn, &raw); err != nil {
			return nil, err
		}
		id, err := wireuuid.Normalize(turn)
		if err != nil || id != turn || json.Unmarshal([]byte(raw), &cursor) != nil || !cursor.valid() {
			return nil, errors.New("invalid saved Codex text cursor")
		}
		out[turn] = cursor
	}
	return out, rows.Err()
}

func (c stableCodexTextCursor) valid() bool {
	if c.Thread == "" || c.NativeTurn == "" || c.Next == 0 {
		return false
	}
	for ref, number := range c.Numbers {
		if ref == "" || number == 0 || number >= c.Next {
			return false
		}
	}
	return true
}

func recordStableCodexTextCursors(ctx context.Context, conn *sql.Conn, row StableLink, changes map[string]*stableCodexTextCursor, observed map[string]bool) error {
	if len(changes) == 0 {
		return nil
	}
	if _, err := conn.ExecContext(ctx, stableCodexTextCursorSchema); err != nil {
		return err
	}
	for turn, cursor := range changes {
		id, err := wireuuid.Normalize(turn)
		if err != nil || id != turn {
			return errors.New("invalid Codex text cursor turn")
		}
		if cursor == nil {
			if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_codex_text_cursors WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND turn_id=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, turn); err != nil {
				return err
			}
			continue
		}
		if !cursor.valid() {
			return errors.New("invalid Codex text cursor")
		}
		var qualified bool
		if !observed[turn] {
			var exists bool
			if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_runtime_turn_products')`).Scan(&exists); err != nil {
				return err
			}
			if exists {
				if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_runtime_turn_products WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND runtime_turn_id=?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, turn).Scan(&qualified); err != nil {
					return err
				}
			}
		}
		if !qualified && !observed[turn] {
			return errors.New("Codex text cursor lacks turn evidence")
		}
		raw, err := json.Marshal(cursor)
		if err != nil {
			return err
		}
		result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_codex_text_cursors(task_id,runtime_instance,runtime_session_id,generation,turn_id,cursor_json) VALUES(?,?,?,?,?,?) ON CONFLICT(task_id,runtime_instance,runtime_session_id,generation,turn_id) DO UPDATE SET cursor_json=excluded.cursor_json WHERE json_extract(cursor_json,'$.thread')=json_extract(excluded.cursor_json,'$.thread') AND json_extract(cursor_json,'$.nativeTurn')=json_extract(excluded.cursor_json,'$.nativeTurn')`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, turn, string(raw))
		if err != nil {
			return err
		}
		if changed, err := result.RowsAffected(); err != nil || changed != 1 {
			return errors.New("Codex text cursor owner changed")
		}
	}
	return nil
}

// Late text uses only the settled turn's saved parser, never the active turn's.
func projectHistoricalCodexText(raw json.RawMessage, state *StableProjectionState, turn string) (string, bool, error) {
	fields, err := strictFields(raw, "id", "method", "params")
	if err != nil {
		return "", false, err
	}
	if jsonString(fields["method"]) != "item/agentMessage/delta" {
		return "", false, nil
	}
	if fields["id"] != nil || state == nil || state.CodexThread == nil {
		return "", true, errors.New("late Codex text requires reconciliation")
	}
	cursor, ok := state.CodexTextCursors[turn]
	params, err := strictFields(fields["params"], "threadId", "turnId", "itemId", "delta")
	if err != nil || !ok || cursor.Thread != *state.CodexThread || jsonString(params["threadId"]) != cursor.Thread || jsonString(params["turnId"]) != cursor.NativeTurn || jsonString(params["itemId"]) == "" {
		return "", true, errors.New("late Codex text ownership is unavailable")
	}
	local := StableProjectionState{CodexThread: &cursor.Thread, CodexTurn: &cursor.NativeTurn, CodexMessageItem: cursor.MessageItem, CodexCitations: cursor.Citations, CodexCitationNumbers: cursor.Numbers, CodexCitationBuffer: cursor.Buffer, CodexCitationNext: cursor.Next}
	projected, err := projectCodexText(raw, &local)
	if err != nil {
		return "", true, err
	}
	if projected.kind != "ignore" && projected.kind != "text" {
		return "", true, errors.New("invalid late Codex text")
	}
	cursor.MessageItem, cursor.Citations, cursor.Numbers, cursor.Buffer, cursor.Next = local.CodexMessageItem, local.CodexCitations, local.CodexCitationNumbers, local.CodexCitationBuffer, local.CodexCitationNext
	state.CodexTextCursors[turn] = cursor
	state.CodexTextCursorChanges[turn] = &cursor
	if projected.boundary {
		return "\n\n" + projected.text, true, nil
	}
	return projected.text, true, nil
}
