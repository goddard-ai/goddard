package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"hash"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ErrSessionWriteConflict means the persisted session changed since the
// captured snapshot. Reload and merge before preparing another write.
var ErrSessionWriteConflict = errors.New("session changed since snapshot")

type SessionWriteBaseline struct {
	id                    string
	generation            uint64
	digest                [32]byte
	detail                string
	hasDetail             bool
	transcriptRevision    uint64
	hasTranscriptRevision bool
}

func hashBytes(h hash.Hash, tag byte, data []byte) {
	_, _ = h.Write([]byte{tag})
	var length [8]byte
	binary.BigEndian.PutUint64(length[:], uint64(len(data)))
	_, _ = h.Write(length[:])
	_, _ = h.Write(data)
}
func hashSQLValue(h hash.Hash, value any) error {
	switch v := value.(type) {
	case nil:
		hashBytes(h, 'n', nil)
	case string:
		hashBytes(h, 's', []byte(v))
	case []byte:
		hashBytes(h, 'b', v)
	case int64:
		var buf [8]byte
		binary.BigEndian.PutUint64(buf[:], uint64(v))
		hashBytes(h, 'i', buf[:])
	case float64:
		var buf [8]byte
		binary.BigEndian.PutUint64(buf[:], math.Float64bits(v))
		hashBytes(h, 'f', buf[:])
	default:
		return fmt.Errorf("unsupported SQLite snapshot type %T", value)
	}
	return nil
}

// sessionBaselineInTransaction captures every canonical and derived row that a
// session write may replace. A same-transaction recheck prevents lost changes
// even when a checkpoint, transcript payload, or index changes independently.
func sessionBaselineInTransaction(ctx context.Context, conn *sql.Conn, id string) (*SessionWriteBaseline, error) {
	var generation int64
	var detail sql.NullString
	if err := conn.QueryRowContext(ctx, `SELECT s.history_generation,d.data FROM sessions s LEFT JOIN session_details d ON d.session_id=s.id WHERE s.id=?`, id).Scan(&generation, &detail); err != nil {
		return nil, err
	}
	if generation < 0 {
		return nil, errors.New("invalid session history generation")
	}
	queries := []string{
		`SELECT * FROM sessions WHERE id=?`, `SELECT * FROM session_details WHERE session_id=?`,
		`SELECT * FROM messages WHERE session_id=? ORDER BY id`, `SELECT * FROM transcript_heads WHERE session_id=?`,
		`SELECT * FROM transcript_entries WHERE session_id=? ORDER BY seq`, `SELECT * FROM transcript_payloads WHERE session_id=? ORDER BY entry_id,field`, `SELECT * FROM transcript_turns WHERE session_id=? ORDER BY turn_id`,
	}
	h := sha256.New()
	for _, query := range queries {
		hashBytes(h, 'q', []byte(query))
		rows, err := conn.QueryContext(ctx, query, id)
		if err != nil {
			return nil, err
		}
		cols, err := rows.Columns()
		if err != nil {
			rows.Close()
			return nil, err
		}
		for rows.Next() {
			values := make([]any, len(cols))
			targets := make([]any, len(cols))
			for i := range values {
				targets[i] = &values[i]
			}
			if err = rows.Scan(targets...); err != nil {
				rows.Close()
				return nil, err
			}
			hashBytes(h, 'r', nil)
			for _, v := range values {
				if err = hashSQLValue(h, v); err != nil {
					rows.Close()
					return nil, err
				}
			}
		}
		if err = rows.Err(); err != nil {
			rows.Close()
			return nil, err
		}
		if err = rows.Close(); err != nil {
			return nil, err
		}
	}
	var sum [32]byte
	copy(sum[:], h.Sum(nil))
	return &SessionWriteBaseline{id: id, generation: uint64(generation), digest: sum, detail: detail.String, hasDetail: detail.Valid}, nil
}

// LoadSessionForUpdate hydrates a validated list skeleton and captures its
// persistence baseline from the same SQLite snapshot. The caller must mutate
// this returned session, coordinate live in-memory state and own the daemon
// data-directory lock; a separate or older session snapshot is not safe input.
func LoadSessionForUpdate(ctx context.Context, conn *sql.Conn, skeleton map[string]json.RawMessage) (map[string]json.RawMessage, *SessionWriteBaseline, error) {
	hydrated, _, baseline, err := loadSessionForUpdate(ctx, conn, skeleton)
	return hydrated, baseline, err
}

// loadSessionForUpdate also captures the columns used for the eventual write
// within the same SQLite snapshot as the hydrated detail and baseline.
func loadSessionForUpdate(ctx context.Context, conn *sql.Conn, skeleton map[string]json.RawMessage) (map[string]json.RawMessage, SessionColumns, *SessionWriteBaseline, error) {
	id, err := sessionID(skeleton)
	if err != nil {
		return nil, SessionColumns{}, nil, err
	}
	if _, err = conn.ExecContext(ctx, "BEGIN"); err != nil {
		return nil, SessionColumns{}, nil, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	rows, err := loadDetailRowsInTransaction(ctx, conn, id)
	if err != nil {
		return nil, SessionColumns{}, nil, err
	}
	columns, err := querySessionColumns(ctx, conn, id)
	if err != nil {
		return nil, SessionColumns{}, nil, err
	}
	if len(columns) != 1 {
		return nil, SessionColumns{}, nil, sql.ErrNoRows
	}
	baseline, err := sessionBaselineInTransaction(ctx, conn, id)
	if err != nil {
		return nil, SessionColumns{}, nil, err
	}
	if rows == nil {
		hydrated := cloneSession(skeleton)
		delete(hydrated, "detail_loaded")
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			return nil, SessionColumns{}, nil, err
		}
		return hydrated, columns[0], baseline, nil
	}
	restored, err := RestoreDetailText(rows)
	if err != nil {
		return nil, SessionColumns{}, nil, err
	}
	detail, err := decodeDetailFields(restored)
	if err != nil {
		return nil, SessionColumns{}, nil, err
	}
	hydrated, err := mergeSessionDetail(skeleton, detail, DecodeStoredMessages(rows.Messages))
	if err != nil {
		return nil, SessionColumns{}, nil, err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return nil, SessionColumns{}, nil, err
	}
	return hydrated, columns[0], baseline, nil
}

// preserveTerminalCheckpoints carries forward durable completed checkpoints on
// turns that still exist. A concurrent checkpoint after the capture conflicts.
func preserveTerminalCheckpoints(session map[string]json.RawMessage, stored string) (map[string]json.RawMessage, error) {
	var previous map[string]json.RawMessage
	if err := json.Unmarshal([]byte(stored), &previous); err != nil {
		return nil, err
	}
	var oldTurns, newTurns []json.RawMessage
	if raw := previous["turns"]; len(raw) > 0 {
		if err := json.Unmarshal(raw, &oldTurns); err != nil {
			return nil, err
		}
	}
	if raw := session["turns"]; len(raw) > 0 {
		if err := json.Unmarshal(raw, &newTurns); err != nil {
			return nil, err
		}
	}
	terminal := map[uint64]json.RawMessage{}
	seenTurns := map[uint64]bool{}
	for _, raw := range oldTurns {
		turn, ok := decodeSessionTurn(raw)
		if !ok {
			return nil, errors.New("invalid stored turn")
		}
		count := turn["turn_count"].(uint64)
		if seenTurns[count] {
			continue
		}
		seenTurns[count] = true
		cp, ok := turn["checkpoint"].(map[string]any)
		if !ok {
			continue
		}
		status, _ := cp["status"].(string)
		if status == "ready" || status == "unavailable" {
			data, err := json.Marshal(cp)
			if err != nil {
				return nil, err
			}
			terminal[count] = data
		}
	}
	for i, raw := range newTurns {
		turn, ok := decodeSessionTurn(raw)
		if !ok {
			return nil, errors.New("invalid session turn")
		}
		cp, ok := terminal[turn["turn_count"].(uint64)]
		if !ok {
			continue
		}
		var fields map[string]json.RawMessage
		if err := json.Unmarshal(raw, &fields); err != nil {
			return nil, err
		}
		fields["checkpoint"] = cp
		updated, err := json.Marshal(fields)
		if err != nil {
			return nil, err
		}
		newTurns[i] = updated
	}
	result := cloneSession(session)
	if len(newTurns) > 0 {
		data, err := json.Marshal(newTurns)
		if err != nil {
			return nil, err
		}
		result["turns"] = data
	}
	return result, nil
}

// ExistingSessionWrite updates one captured hydrated session and its index.
// It is not the Rust batch scheduler: callers must retry conflicts after
// reloading and must still implement generation-changing rewinds separately.
type ExistingSessionWrite struct {
	baseline SessionWriteBaseline
	prepared *NewSessionWrite
	session  map[string]json.RawMessage
}

func PrepareExistingSessionWrite(columns SessionColumns, session map[string]json.RawMessage, baseline *SessionWriteBaseline) (*ExistingSessionWrite, error) {
	return prepareExistingSessionWrite(columns, session, baseline, false)
}

func prepareExistingSessionWrite(columns SessionColumns, session map[string]json.RawMessage, baseline *SessionWriteBaseline, allowMissingDetail bool) (*ExistingSessionWrite, error) {
	if baseline == nil {
		return nil, errors.New("session baseline is required")
	}
	if !baseline.hasDetail && !allowMissingDetail {
		return nil, errors.New("session detail is unavailable")
	}
	id, err := wireuuid.Normalize(columns.ID)
	if err != nil || id != baseline.id {
		return nil, errors.New("session baseline identity mismatch")
	}
	if columns.HistoryGeneration != baseline.generation {
		return nil, errors.New("history generation changes require a rewind transaction")
	}
	if baseline.hasDetail {
		session, err = preserveTerminalCheckpoints(session, baseline.detail)
		if err != nil {
			return nil, err
		}
	}
	prepared, err := PrepareIndexedNewSessionWrite(columns, session)
	if err != nil {
		return nil, err
	}
	prepared.columns.allowCreate = false
	return &ExistingSessionWrite{baseline: *baseline, prepared: prepared, session: cloneSession(session)}, nil
}

// Session returns the detached candidate, including retained terminal
// checkpoints. Publish it only after the transaction has committed.
func (w *ExistingSessionWrite) Session() map[string]json.RawMessage {
	if w == nil {
		return nil
	}
	return cloneSession(w.session)
}

// Write applies a captured update inside a caller-owned immediate transaction.
// The caller must roll back on any error and publish live state only after
// COMMIT. A conflict is returned before changing any rows.
func (w *ExistingSessionWrite) Write(ctx context.Context, conn *sql.Conn) error {
	if w == nil || conn == nil {
		return errors.New("existing session write is not initialized")
	}
	current, err := sessionBaselineInTransaction(ctx, conn, w.baseline.id)
	if errors.Is(err, sql.ErrNoRows) {
		return ErrSessionWriteConflict
	}
	if err != nil {
		return err
	}
	if current.digest != w.baseline.digest {
		return ErrSessionWriteConflict
	}
	p := w.prepared
	written, err := p.columns.Write(ctx, conn)
	if err != nil {
		return err
	}
	if len(written) != 1 {
		return ErrSessionWriteConflict
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO session_details(session_id,data,tool_text_fields) VALUES(?,?,?) ON CONFLICT(session_id) DO UPDATE SET data=excluded.data,tool_text_fields=excluded.tool_text_fields`, p.id, p.detail, p.toolTextFields); err != nil {
		return err
	}
	wanted := map[string]bool{}
	for i, m := range p.messages {
		wanted[m.ID] = true
		var owner string
		e := conn.QueryRowContext(ctx, `SELECT session_id FROM messages WHERE id=?`, m.ID).Scan(&owner)
		if e != nil && !errors.Is(e, sql.ErrNoRows) {
			return e
		}
		if e == nil && owner != p.id {
			return errors.New("message identity belongs to another session")
		}
		_, err = conn.ExecContext(ctx, `INSERT INTO messages(id,session_id,turn_id,position,role,content,display_content,attachments,atoms,created_at,streaming,sent_by_task,hidden,notice,report_trigger,reference_context) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET session_id=excluded.session_id,turn_id=excluded.turn_id,position=excluded.position,role=excluded.role,content=excluded.content,display_content=excluded.display_content,attachments=excluded.attachments,atoms=excluded.atoms,created_at=excluded.created_at,streaming=excluded.streaming,sent_by_task=excluded.sent_by_task,hidden=excluded.hidden,notice=excluded.notice,report_trigger=excluded.report_trigger,reference_context=excluded.reference_context`, m.ID, p.id, m.TurnID, i, m.Role, m.Content, m.DisplayContent, string(m.Attachments), string(m.Atoms), int64(m.CreatedAt), m.Streaming, m.SentByTask, m.Hidden, optionalJSON(m.Notice), optionalJSON(m.ReportTrigger), optionalJSON(m.ReferenceContext))
		if err != nil {
			return err
		}
	}
	rows, err := conn.QueryContext(ctx, `SELECT id FROM messages WHERE session_id=?`, p.id)
	if err != nil {
		return err
	}
	var removed []string
	for rows.Next() {
		var id string
		if err = rows.Scan(&id); err != nil {
			rows.Close()
			return err
		}
		if !wanted[id] {
			removed = append(removed, id)
		}
	}
	if err = rows.Err(); err != nil {
		rows.Close()
		return err
	}
	if err = rows.Close(); err != nil {
		return err
	}
	for _, id := range removed {
		if _, err = conn.ExecContext(ctx, `DELETE FROM messages WHERE session_id=? AND id=?`, p.id, id); err != nil {
			return err
		}
	}
	_, err = p.index.Write(ctx, conn)
	return err
}
