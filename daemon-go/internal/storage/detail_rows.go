package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StoredMessageColumns holds the unparsed message columns. Optional JSON and
// UUID fields must be decoded using the Rust model's rules before use.
type StoredMessageColumns struct {
	ID, Role, Content, Attachments, Atoms                                                    string
	TurnID, DisplayContent, SentByTask, Notice, ContextMark, ReportTrigger, ReferenceContext *string
	CreatedAt, Streaming, Hidden                                                             int64
}

// StoredToolText is one externalized detail, arguments, or output field.
type StoredToolText struct {
	EntryID, Field, Content string
}

// StoredDetailRows is an untrusted snapshot, not a hydrated session. The
// consumer must decode the detail and message schemas, check the history
// generation and tool-text count, and merge with the live session skeleton.
type StoredDetailRows struct {
	Data                              string
	HistoryGeneration, ToolTextFields uint64
	SpawnGroupRoot                    *string
	Messages                          []StoredMessageColumns
	ToolText                          []StoredToolText
}

// LoadDetailRows reads the rows needed for a task's detail on one WAL snapshot.
// A nil result means there is no joined session/detail row. Message rows with
// incompatible SQLite types are skipped. Model decoding and semantic validation
// remain the consumer's responsibility; the returned data is not validated.
func LoadDetailRows(ctx context.Context, conn *sql.Conn, sessionID string) (*StoredDetailRows, error) {
	if _, err := conn.ExecContext(ctx, "BEGIN"); err != nil {
		return nil, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	result, err := loadDetailRowsInTransaction(ctx, conn, sessionID)
	if err != nil {
		return nil, err
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		return nil, err
	}
	return result, nil
}

func loadDetailRowsInTransaction(ctx context.Context, conn *sql.Conn, sessionID string) (*StoredDetailRows, error) {
	var result StoredDetailRows
	var data, generation, toolFields, root any
	err := conn.QueryRowContext(ctx, `SELECT d.data, s.history_generation, d.tool_text_fields, s.spawn_group_root
		FROM session_details d INNER JOIN sessions s ON s.id = d.session_id WHERE s.id = ?`, sessionID).
		Scan(&data, &generation, &toolFields, &root)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var ok bool
	result.Data, ok = data.(string)
	history, historyOK := generation.(int64)
	count, countOK := toolFields.(int64)
	if !ok || !utf8.ValidString(result.Data) || !historyOK || history < 0 || !countOK || count < 0 {
		return nil, errors.New("invalid stored detail header")
	}
	result.HistoryGeneration, result.ToolTextFields = uint64(history), uint64(count)
	if root != nil {
		value, ok := root.(string)
		if !ok || !utf8.ValidString(value) {
			return nil, errors.New("invalid stored detail header")
		}
		result.SpawnGroupRoot = &value
	}
	result.Messages = make([]StoredMessageColumns, 0)
	rows, err := conn.QueryContext(ctx, `SELECT id, turn_id, role, content, display_content, attachments, atoms,
		created_at, streaming, sent_by_task, hidden, notice, context_mark, report_trigger, reference_context
		FROM messages WHERE session_id = ? ORDER BY position`, sessionID)
	if err != nil {
		return nil, err
	}
	for rows.Next() {
		var values [15]any
		args := make([]any, len(values))
		for i := range values {
			args[i] = &values[i]
		}
		if rows.Scan(args...) != nil {
			continue
		}
		m, ok := storedMessageColumns(values)
		if ok {
			result.Messages = append(result.Messages, m)
		}
	}
	if err := rows.Err(); err != nil {
		rows.Close()
		return nil, err
	}
	if err := rows.Close(); err != nil {
		return nil, err
	}
	result.ToolText = make([]StoredToolText, 0)
	if result.ToolTextFields > 0 {
		// Rust uses the ID inside the stored detail, which can differ from
		// the lookup key in a damaged database.
		fields, err := strictFields([]byte(result.Data), "id")
		if err != nil {
			return nil, fmt.Errorf("invalid detail ID: %w", err)
		}
		var id string
		if json.Unmarshal(fields["id"], &id) != nil {
			return nil, errors.New("invalid detail ID")
		}
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, fmt.Errorf("invalid detail ID: %w", err)
		}
		rows, err = conn.QueryContext(ctx, `SELECT entry_id, field, CAST(content AS TEXT) FROM transcript_payloads
			WHERE session_id = ? AND field IN ('detail', 'arguments', 'output')`, id)
		if err != nil {
			return nil, err
		}
		for rows.Next() {
			var id, field, content any
			if err := rows.Scan(&id, &field, &content); err != nil {
				rows.Close()
				return nil, err
			}
			entryID, idOK := id.(string)
			fieldName, fieldOK := field.(string)
			text, contentOK := content.(string)
			if !idOK || !fieldOK || !contentOK || !utf8.ValidString(entryID) || !utf8.ValidString(fieldName) || !utf8.ValidString(text) {
				rows.Close()
				return nil, errors.New("invalid stored tool text")
			}
			result.ToolText = append(result.ToolText, StoredToolText{EntryID: entryID, Field: fieldName, Content: text})
		}
		if err := rows.Err(); err != nil {
			rows.Close()
			return nil, err
		}
		if err := rows.Close(); err != nil {
			return nil, err
		}
	}
	return &result, nil
}

// SQLite's dynamic types matter here: database/sql otherwise converts numbers
// and blobs to strings, whereas rusqlite skips rows with mismatched types.
func storedMessageColumns(v [15]any) (StoredMessageColumns, bool) {
	text := func(i int, optional bool) (*string, bool) {
		if v[i] == nil && optional {
			return nil, true
		}
		s, ok := v[i].(string)
		if !ok || !utf8.ValidString(s) {
			return nil, false
		}
		return &s, true
	}
	strings := make([]*string, 15)
	for _, i := range []int{0, 1, 2, 3, 4, 5, 6, 9, 11, 12, 13, 14} {
		optional := i == 1 || i == 4 || i == 9 || i >= 11
		var ok bool
		if strings[i], ok = text(i, optional); !ok {
			return StoredMessageColumns{}, false
		}
	}
	created, a := v[7].(int64)
	streaming, b := v[8].(int64)
	hidden, c := v[10].(int64)
	if !a || !b || !c {
		return StoredMessageColumns{}, false
	}
	return StoredMessageColumns{
		ID: *strings[0], TurnID: strings[1], Role: *strings[2], Content: *strings[3],
		DisplayContent: strings[4], Attachments: *strings[5], Atoms: *strings[6],
		CreatedAt: created, Streaming: streaming, SentByTask: strings[9], Hidden: hidden,
		Notice: strings[11], ContextMark: strings[12], ReportTrigger: strings[13], ReferenceContext: strings[14],
	}, true
}
