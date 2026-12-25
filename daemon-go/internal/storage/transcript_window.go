package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type TranscriptCursor struct {
	Seq     int64  `json:"seq"`
	EntryID string `json:"entryId"`
}
type TranscriptWindowTarget struct {
	Kind    string            `json:"kind"`
	Cursor  *TranscriptCursor `json:"cursor,omitempty"`
	EntryID *string           `json:"entryId,omitempty"`
	TurnID  *string           `json:"turnId,omitempty"`
	After   *int64            `json:"after,omitempty"`
}
type TranscriptWindowRequest struct {
	SessionID       string                 `json:"sessionId"`
	Target          TranscriptWindowTarget `json:"target"`
	MaxEntries      *uint32                `json:"maxEntries,omitempty"`
	MaxBytes        *uint32                `json:"maxBytes,omitempty"`
	KnownRevision   *uint64                `json:"knownRevision,omitempty"`
	DeferNavigation bool                   `json:"deferNavigation,omitempty"`
	MetadataBudget  *uint64                `json:"-"`
}
type TranscriptNavigationEntry struct {
	MessageID    string `json:"messageId"`
	MessageIndex uint32 `json:"messageIndex"`
	Prompt       string `json:"prompt"`
}
type TranscriptWindow struct {
	SessionID      string                       `json:"sessionId"`
	Revision       uint64                       `json:"revision"`
	Unchanged      bool                         `json:"unchanged,omitempty"`
	InvalidCursor  bool                         `json:"invalidCursor,omitempty"`
	Entries        []windowEntry                `json:"entries"`
	Previous       *TranscriptCursor            `json:"previous,omitempty"`
	Next           *TranscriptCursor            `json:"next,omitempty"`
	HasMoreBefore  bool                         `json:"hasMoreBefore"`
	HasMoreAfter   bool                         `json:"hasMoreAfter"`
	MessageBase    uint32                       `json:"messageBase"`
	MessageCount   uint32                       `json:"messageCount"`
	EntryCount     int64                        `json:"entryCount"`
	Converted      bool                         `json:"converted"`
	LegacyRead     bool                         `json:"legacyRead"`
	Turns          []map[string]any             `json:"turns"`
	Navigation     *[]TranscriptNavigationEntry `json:"navigation,omitempty"`
	QueuedMessages []map[string]any             `json:"queuedMessages"`
	SessionHeader  map[string]json.RawMessage   `json:"sessionHeader,omitempty"`
	EventCursor    json.RawMessage              `json:"eventCursor,omitempty"`
}
type windowDescriptor struct {
	Field     string `json:"field"`
	Revision  uint64 `json:"revision"`
	Bytes     uint64 `json:"bytes"`
	Truncated bool   `json:"truncated,omitempty"`
	Available bool   `json:"available"`
}
type windowEntryData struct {
	Kind          string             `json:"kind"`
	Message       map[string]any     `json:"message,omitempty"`
	Activity      map[string]any     `json:"activity,omitempty"`
	ContentWindow map[string]uint64  `json:"contentWindow,omitempty"`
	Payloads      []windowDescriptor `json:"payloads"`
}
type windowEntry struct {
	Seq           int64           `json:"seq"`
	Revision      uint64          `json:"revision"`
	TurnID        *string         `json:"turnId"`
	AfterMessage  uint32          `json:"afterMessage"`
	BlockIndex    *uint32         `json:"blockIndex,omitempty"`
	ActivityIndex *uint32         `json:"activityIndex,omitempty"`
	Data          windowEntryData `json:"data"`
	id            string
	size          int
}
type windowRow struct {
	seq             int64
	id, kind        string
	turn            *string
	after           uint32
	block, activity *uint32
	revision        uint64
	compact         *string
}

func emptyWindow(id string) *TranscriptWindow {
	return &TranscriptWindow{SessionID: id, Entries: []windowEntry{}, Turns: []map[string]any{}, QueuedMessages: []map[string]any{}}
}

// EmptyTranscriptWindow is the daemon response for a session with no retained transcript.
func EmptyTranscriptWindow(id string) *TranscriptWindow { return emptyWindow(id) }
func intPtr(n sql.NullInt64) *uint32 {
	if !n.Valid {
		return nil
	}
	v := uint32(n.Int64)
	return &v
}
func windowLimit(p *uint32, def, min, max uint32) uint32 {
	v := def
	if p != nil {
		v = *p
	}
	if v < min {
		return min
	}
	if v > max {
		return max
	}
	return v
}
func normalizeCursor(c *TranscriptCursor) error {
	if c == nil {
		return errors.New("missing transcript cursor")
	}
	id, err := wireuuid.Normalize(c.EntryID)
	if err != nil {
		return err
	}
	c.EntryID = id
	return nil
}
func normalizeWindowRequest(req *TranscriptWindowRequest) error {
	id, err := wireuuid.Normalize(req.SessionID)
	if err != nil {
		return err
	}
	req.SessionID = id
	switch req.Target.Kind {
	case "latest", "navigation":
	case "before", "after":
		return normalizeCursor(req.Target.Cursor)
	case "around":
		if req.Target.EntryID == nil {
			return errors.New("missing transcript entry")
		}
		id, err = wireuuid.Normalize(*req.Target.EntryID)
		if err != nil {
			return err
		}
		req.Target.EntryID = &id
	case "turn":
		if req.Target.TurnID == nil {
			return errors.New("missing transcript turn")
		}
		id, err = wireuuid.Normalize(*req.Target.TurnID)
		if err != nil {
			return err
		}
		req.Target.TurnID = &id
	default:
		return errors.New("invalid transcript window target")
	}
	return nil
}

// ReadTranscriptWindow reads bounded indexed rows from a consistent SQLite
// snapshot. A nil result means no index head exists and conversion is needed.
func ReadTranscriptWindow(ctx context.Context, conn *sql.Conn, req TranscriptWindowRequest) (*TranscriptWindow, error) {
	if err := normalizeWindowRequest(&req); err != nil {
		return nil, err
	}
	if _, err := conn.ExecContext(ctx, "BEGIN"); err != nil {
		return nil, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	result, err := readTranscriptWindow(ctx, conn, req)
	if err != nil {
		return nil, err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return nil, err
	}
	return result, nil
}
func readTranscriptWindow(ctx context.Context, conn *sql.Conn, req TranscriptWindowRequest) (*TranscriptWindow, error) {
	w := emptyWindow(req.SessionID)
	var metadataUsed uint64
	consumeMetadata := func(size int64) error {
		if req.MetadataBudget == nil {
			return nil
		}
		if size < 0 || uint64(size) > *req.MetadataBudget-metadataUsed {
			return errors.New("transcript recovery metadata exceeds the byte budget")
		}
		metadataUsed += uint64(size)
		return nil
	}
	if req.MetadataBudget != nil {
		// Measure large columns in the same SQLite snapshot before copying
		// their contents into Go. The final encoded-payload limit still applies.
		var size int64
		header := req.Target.Kind == "latest" || req.Target.Kind == "around"
		err := conn.QueryRowContext(ctx, `SELECT octet_length(queued_messages) + CASE WHEN ? THEN COALESCE(octet_length(session_header),0) ELSE 0 END FROM transcript_heads WHERE session_id=?`, header, req.SessionID).Scan(&size)
		if errors.Is(err, sql.ErrNoRows) {
			return nil, nil
		}
		if err != nil {
			return nil, err
		}
		if err = consumeMetadata(size); err != nil {
			return nil, err
		}
		if header {
			err = conn.QueryRowContext(ctx, `SELECT COALESCE(octet_length(id),0) + COALESCE(octet_length(project_id),0) + COALESCE(octet_length(title),0) + COALESCE(octet_length(auto_title),0) + COALESCE(octet_length(provider),0) + COALESCE(octet_length(model),0) + COALESCE(octet_length(status),0) + COALESCE(octet_length(workspace),0) + COALESCE(octet_length(side_chat_of),0) + COALESCE(octet_length(planning),0) + COALESCE(octet_length(runtime_event_cursor),0) + COALESCE(octet_length(friend_peer_id),0) + COALESCE(octet_length(friend_peer_name),0) + COALESCE(octet_length(reasoning_effort),0) + COALESCE(octet_length(config_activation),0) + COALESCE(octet_length(task_configuration),0) + COALESCE(octet_length(work_activity),0) + COALESCE(octet_length(spawn_group_root),0) FROM sessions WHERE id=?`, req.SessionID).Scan(&size)
			if err != nil && !errors.Is(err, sql.ErrNoRows) {
				return nil, err
			}
			if err == nil {
				if err = consumeMetadata(size); err != nil {
					return nil, err
				}
			}
		}
	}
	var rev, entries, messages int64
	var queued string
	var pruned bool
	var header sql.NullString
	err := conn.QueryRowContext(ctx, `SELECT revision,entry_count,message_count,queued_messages,details_pruned,session_header FROM transcript_heads WHERE session_id=?`, req.SessionID).Scan(&rev, &entries, &messages, &queued, &pruned, &header)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	w.Revision = uint64(rev)
	w.EntryCount = entries
	w.MessageCount = uint32(messages)
	w.Converted = true
	if list, ok := decodeArray(queued, decodeQueuedMessage); ok {
		for _, q := range list {
			var exists int
			e := conn.QueryRowContext(ctx, `SELECT 1 FROM messages WHERE id=? AND session_id=?`, q["id"], req.SessionID).Scan(&exists)
			if errors.Is(e, sql.ErrNoRows) {
				w.QueuedMessages = append(w.QueuedMessages, q)
			} else if e != nil {
				return nil, e
			}
		}
	}
	if (req.Target.Kind == "latest" || req.Target.Kind == "around") && header.Valid {
		rows, e := querySessionColumns(ctx, conn, req.SessionID)
		if e != nil {
			return nil, e
		}
		if len(rows) > 0 {
			skeleton, e := ProjectSession(rows[0])
			if e != nil {
				return nil, e
			}
			raw, e := json.Marshal(skeleton)
			if e != nil {
				return nil, e
			}
			var sk map[string]json.RawMessage
			if e = json.Unmarshal(raw, &sk); e != nil {
				return nil, e
			}
			detail, e := decodeDetailFields([]byte(header.String))
			if e != nil {
				return nil, e
			}
			var generation uint64
			if raw, ok := detail["history_generation"]; ok {
				if e = json.Unmarshal(raw, &generation); e != nil {
					return nil, e
				}
			}
			if generation == rows[0].HistoryGeneration {
				detail["details_pruned"], _ = json.Marshal(pruned)
				merged, e := mergeSessionDetail(sk, detail, nil)
				if e != nil {
					return nil, e
				}
				w.SessionHeader = merged
				if cursor, ok := merged["runtime_event_cursor"]; ok && string(cursor) != "null" {
					w.EventCursor = cursor
				}
			}
		}
	}
	if req.KnownRevision != nil && *req.KnownRevision == w.Revision {
		w.Unchanged = true
		return w, nil
	}
	if req.Target.Kind == "navigation" {
		nav, e := readTranscriptNavigation(ctx, conn, req.SessionID)
		if e != nil {
			return nil, e
		}
		w.Navigation = &nav
		return w, nil
	}
	limit := int64(windowLimit(req.MaxEntries, 200, 1, 500))
	byteLimit := int(windowLimit(req.MaxBytes, 256*1024, 4096, 512*1024))
	lo, hi := int64(0), entries
	invalid := false
	switch req.Target.Kind {
	case "latest":
		var start sql.NullInt64
		err = conn.QueryRowContext(ctx, `SELECT min(seq) FROM transcript_entries WHERE session_id=? AND turn_id=(SELECT turn_id FROM transcript_turns WHERE session_id=? ORDER BY position DESC LIMIT 1)`, req.SessionID, req.SessionID).Scan(&start)
		if err != nil {
			return nil, err
		}
		if start.Valid {
			lo = start.Int64
		}
		if entries-limit > lo {
			lo = entries - limit
		}
	case "before", "after":
		c := req.Target.Cursor
		var id string
		err = conn.QueryRowContext(ctx, `SELECT entry_id FROM transcript_entries WHERE session_id=? AND seq=?`, req.SessionID, c.Seq).Scan(&id)
		if errors.Is(err, sql.ErrNoRows) || err == nil && id != c.EntryID {
			invalid = true
		} else if err != nil {
			return nil, err
		} else if req.Target.Kind == "before" {
			hi = c.Seq
			lo = hi - limit
			if lo < 0 {
				lo = 0
			}
		} else {
			lo = c.Seq + 1
			hi = lo + limit
			if hi > entries {
				hi = entries
			}
		}
	case "around":
		var seq int64
		err = conn.QueryRowContext(ctx, `SELECT seq FROM transcript_entries WHERE session_id=? AND entry_id=?`, req.SessionID, *req.Target.EntryID).Scan(&seq)
		if errors.Is(err, sql.ErrNoRows) {
			invalid = true
		} else if err != nil {
			return nil, err
		} else {
			half := limit / 2
			lo = seq - half
			if lo < 0 {
				lo = 0
			}
			hi = seq + half
			if half == 0 {
				hi = seq + 1
			}
			if hi > entries {
				hi = entries
			}
		}
	case "turn":
		if req.Target.After != nil {
			lo = *req.Target.After + 1
		} else {
			var first sql.NullInt64
			err = conn.QueryRowContext(ctx, `SELECT min(seq) FROM transcript_entries WHERE session_id=? AND turn_id=?`, req.SessionID, *req.Target.TurnID).Scan(&first)
			if err != nil {
				return nil, err
			}
			if !first.Valid {
				invalid = true
			} else {
				lo = first.Int64
			}
		}
		hi = lo + limit
		if hi > entries {
			hi = entries
		}
	}
	if invalid {
		w.InvalidCursor = true
		return w, nil
	}
	if req.MetadataBudget != nil && req.Target.Kind == "latest" {
		// Keep the newest suffix that fits the remaining raw-data budget.
		// Older entries remain accessible via the normal previous cursor.
		sizes, e := conn.QueryContext(ctx, `SELECT e.seq,
            COALESCE(octet_length(e.entry_id),0) + COALESCE(octet_length(e.kind),0) + COALESCE(octet_length(e.turn_id),0) + COALESCE(octet_length(e.compact),0) +
            COALESCE(octet_length(m.id),0) + COALESCE(octet_length(m.turn_id),0) + COALESCE(octet_length(m.role),0) +
            MIN(COALESCE(octet_length(m.content),0),32776) + MIN(COALESCE(octet_length(m.display_content),0),32776) +
            COALESCE(octet_length(m.attachments),0) + COALESCE(octet_length(m.atoms),0) + COALESCE(octet_length(m.sent_by_task),0) +
            COALESCE(octet_length(m.notice),0) + COALESCE(octet_length(m.context_mark),0) + COALESCE(octet_length(m.report_trigger),0) + COALESCE(octet_length(m.reference_context),0)
            FROM transcript_entries e LEFT JOIN messages m ON e.kind='message' AND m.session_id=e.session_id AND m.position=e.after_message
            WHERE e.session_id=? AND e.seq>=? AND e.seq<? ORDER BY e.seq DESC`, req.SessionID, lo, hi)
		if e != nil {
			return nil, e
		}
		count := 0
		for sizes.Next() {
			var seq, size int64
			if e = sizes.Scan(&seq, &size); e != nil {
				sizes.Close()
				return nil, e
			}
			if e = consumeMetadata(size); e != nil {
				if count == 0 {
					sizes.Close()
					return nil, e
				}
				lo = seq + 1
				break
			}
			count++
		}
		if e = sizes.Err(); e != nil {
			sizes.Close()
			return nil, e
		}
		if e = sizes.Close(); e != nil {
			return nil, e
		}
	}
	rows, err := readWindowRows(ctx, conn, req, lo, hi)
	if err != nil {
		return nil, err
	}
	assembled, err := assembleWindowEntries(ctx, conn, req.SessionID, rows)
	if err != nil {
		return nil, err
	}
	total := 1 // enclosing array bracket; each row contributes a separator
	for i := range assembled {
		encoded, err := json.Marshal(assembled[i])
		if err != nil {
			return nil, err
		}
		assembled[i].size = len(encoded) + 1
		total += assembled[i].size
	}
	front := req.Target.Kind == "latest" || req.Target.Kind == "before" || req.Target.Kind == "around"
	for total > byteLimit && len(assembled) > 0 {
		if front {
			total -= assembled[0].size
			assembled = assembled[1:]
		} else {
			last := len(assembled) - 1
			total -= assembled[last].size
			assembled = assembled[:last]
		}
	}
	if req.Target.Kind == "around" {
		found := false
		for _, e := range assembled {
			if e.id == *req.Target.EntryID {
				found = true
			}
		}
		if !found {
			for _, row := range rows {
				if row.id == *req.Target.EntryID {
					assembled, err = assembleWindowEntries(ctx, conn, req.SessionID, []windowRow{row})
					if err != nil {
						return nil, err
					}
					if len(assembled) == 1 {
						if err = fitWindowAnchor(&assembled[0], byteLimit); err != nil {
							return nil, err
						}
					}
					break
				}
			}
		}
	}
	if req.Target.Kind != "around" && len(assembled) == 0 && len(rows) > 0 {
		// Keep the entry nearest the requested edge so an oversized message
		// cannot prevent paging. Its descriptors expose the remaining text.
		index := 0
		if front {
			index = len(rows) - 1
		}
		assembled, err = assembleWindowEntries(ctx, conn, req.SessionID, rows[index:index+1])
		if err != nil {
			return nil, err
		}
		if len(assembled) == 1 {
			if err = fitWindowAnchor(&assembled[0], byteLimit); err != nil {
				return nil, err
			}
		}
	}
	if len(assembled) > 0 {
		lo = assembled[0].Seq
		hi = assembled[len(assembled)-1].Seq + 1
		w.HasMoreBefore = lo > 0
		w.HasMoreAfter = hi < entries
		if w.HasMoreBefore {
			w.Previous = &TranscriptCursor{Seq: lo, EntryID: assembled[0].id}
		}
		if w.HasMoreAfter {
			w.Next = &TranscriptCursor{Seq: hi - 1, EntryID: assembled[len(assembled)-1].id}
		}
		w.MessageBase = assembled[0].AfterMessage
		for _, e := range assembled {
			if e.Data.Kind == "message" {
				w.MessageBase = e.AfterMessage
				break
			}
		}
	}
	w.Entries = assembled
	ids := map[string]bool{}
	for _, e := range assembled {
		if e.TurnID != nil {
			ids[*e.TurnID] = true
		}
	}
	var latest string
	err = conn.QueryRowContext(ctx, `SELECT turn_id FROM transcript_turns WHERE session_id=? ORDER BY position DESC LIMIT 1`, req.SessionID).Scan(&latest)
	if err == nil {
		ids[latest] = true
	} else if !errors.Is(err, sql.ErrNoRows) {
		return nil, err
	}
	if len(ids) > 0 {
		args := []any{req.SessionID}
		holders := make([]string, 0, len(ids))
		for id := range ids {
			holders = append(holders, "?")
			args = append(args, id)
		}
		if req.MetadataBudget != nil {
			var size int64
			e := conn.QueryRowContext(ctx, `SELECT COALESCE(SUM(octet_length(data)),0) FROM transcript_turns WHERE session_id=? AND turn_id IN (`+strings.Join(holders, ",")+`)`, args...).Scan(&size)
			if e != nil {
				return nil, e
			}
			if e = consumeMetadata(size); e != nil {
				return nil, e
			}
		}
		rs, e := conn.QueryContext(ctx, `SELECT data FROM transcript_turns WHERE session_id=? AND turn_id IN (`+strings.Join(holders, ",")+`)`, args...)
		if e != nil {
			return nil, e
		}
		for rs.Next() {
			var raw string
			if rs.Scan(&raw) == nil {
				if value, ok := decodeSessionTurn([]byte(raw)); ok {
					w.Turns = append(w.Turns, value)
				}
			}
		}
		if e = rs.Err(); e != nil {
			rs.Close()
			return nil, e
		}
		rs.Close()
	}
	if !req.DeferNavigation && (req.Target.Kind == "latest" || req.Target.Kind == "around") {
		nav, e := readTranscriptNavigation(ctx, conn, req.SessionID)
		if e != nil {
			return nil, e
		}
		w.Navigation = &nav
	}
	return w, nil
}
func readTranscriptNavigation(ctx context.Context, conn *sql.Conn, id string) ([]TranscriptNavigationEntry, error) {
	rows, err := conn.QueryContext(ctx, `SELECT id,position,substr(COALESCE(display_content,content),1,400) FROM messages WHERE session_id=? AND role='user' AND hidden=0 ORDER BY position`, id)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := []TranscriptNavigationEntry{}
	for rows.Next() {
		var e TranscriptNavigationEntry
		if err = rows.Scan(&e.MessageID, &e.MessageIndex, &e.Prompt); err != nil {
			return nil, err
		}
		e.MessageID, err = wireuuid.Normalize(e.MessageID)
		if err != nil {
			return nil, err
		}
		out = append(out, e)
	}
	return out, rows.Err()
}
func readWindowRows(ctx context.Context, conn *sql.Conn, req TranscriptWindowRequest, lo, hi int64) ([]windowRow, error) {
	query := `SELECT seq,entry_id,kind,turn_id,after_message,block_index,activity_index,revision,compact FROM transcript_entries WHERE session_id=? AND seq>=? AND seq<? ORDER BY seq`
	args := []any{req.SessionID, lo, hi}
	if req.Target.Kind == "turn" {
		query = `SELECT seq,entry_id,kind,turn_id,after_message,block_index,activity_index,revision,compact FROM transcript_entries WHERE session_id=? AND turn_id=? AND seq>=? ORDER BY seq LIMIT ?`
		args = []any{req.SessionID, *req.Target.TurnID, lo, hi - lo}
	}
	rows, err := conn.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := []windowRow{}
	for rows.Next() {
		var r windowRow
		var turn, compact sql.NullString
		var after, rev int64
		var block, activity sql.NullInt64
		if err = rows.Scan(&r.seq, &r.id, &r.kind, &turn, &after, &block, &activity, &rev, &compact); err != nil {
			return nil, err
		}
		r.id, err = wireuuid.Normalize(r.id)
		if err != nil {
			r.id = "00000000-0000-0000-0000-000000000000"
		}
		if turn.Valid {
			id, e := wireuuid.Normalize(turn.String)
			if e == nil {
				r.turn = &id
			}
		}
		r.compact = nullableString(compact)
		r.after = uint32(after)
		r.revision = uint64(rev)
		r.block = intPtr(block)
		r.activity = intPtr(activity)
		out = append(out, r)
	}
	return out, rows.Err()
}

type windowMessage struct {
	message      map[string]any
	contentBytes uint64
	displayBytes *uint64
	clipped      bool
}

func clipWindowText(blob []byte) string {
	end := len(blob)
	if end > 32768 {
		end = 32768
		for end > 0 && blob[end]&0xc0 == 0x80 {
			end--
		}
	}
	return strings.ToValidUTF8(string(blob[:end]), "\ufffd")
}
func queryWindowMessages(ctx context.Context, conn *sql.Conn, id string, positions []uint32) (map[uint32]windowMessage, error) {
	result := map[uint32]windowMessage{}
	if len(positions) == 0 {
		return result, nil
	}
	args := []any{id}
	holders := make([]string, len(positions))
	for i, p := range positions {
		holders[i] = "?"
		args = append(args, p)
	}
	query := `SELECT position,id,turn_id,role,` + transcriptContentPrefixSQL + `,octet_length(content),` + transcriptDisplayPrefixSQL + `,CASE WHEN display_content IS NULL THEN NULL ELSE octet_length(display_content) END,attachments,atoms,created_at,streaming,sent_by_task,hidden,notice,context_mark,report_trigger,reference_context FROM messages WHERE session_id=? AND position IN (` + strings.Join(holders, ",") + `)`
	rows, err := conn.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	for rows.Next() {
		var v [18]any
		args := make([]any, len(v))
		for i := range v {
			args[i] = &v[i]
		}
		if err = rows.Scan(args...); err != nil {
			return nil, err
		}
		position, ok := v[0].(int64)
		if !ok {
			return nil, errors.New("invalid message position")
		}
		content, ok := v[4].([]byte)
		if !ok {
			return nil, errors.New("invalid message content")
		}
		contentLength, ok := v[5].(int64)
		if !ok {
			return nil, errors.New("invalid message length")
		}
		var cols [15]any
		cols[0] = v[1]
		cols[1] = v[2]
		cols[2] = v[3]
		cols[3] = clipWindowText(content)
		if v[7] != nil {
			blob, _ := v[6].([]byte)
			cols[4] = clipWindowText(blob)
		}
		cols[5] = v[8]
		cols[6] = v[9]
		cols[7] = v[10]
		cols[8] = v[11]
		cols[9] = v[12]
		cols[10] = v[13]
		cols[11] = v[14]
		cols[12] = v[15]
		cols[13] = v[16]
		cols[14] = v[17]
		stored, ok := storedMessageColumns(cols)
		if !ok {
			continue
		}
		decoded := DecodeStoredMessages([]StoredMessageColumns{stored})
		if len(decoded) == 0 {
			continue
		}
		m := windowMessage{message: decoded[0], contentBytes: uint64(contentLength)}
		m.clipped = uint64(len(m.message["content"].(string))) < m.contentBytes
		if v[7] != nil {
			length, ok := v[7].(int64)
			if !ok {
				return nil, errors.New("invalid display content length")
			}
			n := uint64(length)
			m.displayBytes = &n
		}
		result[uint32(position)] = m
	}
	return result, rows.Err()
}
func queryWindowPayloads(ctx context.Context, conn *sql.Conn, id string, ids []string) (map[string][]windowDescriptor, error) {
	result := map[string][]windowDescriptor{}
	if len(ids) == 0 {
		return result, nil
	}
	args := []any{id}
	holders := make([]string, len(ids))
	for i, value := range ids {
		holders[i] = "?"
		args = append(args, value)
	}
	rows, err := conn.QueryContext(ctx, `SELECT entry_id,field,revision,bytes,truncated FROM transcript_payloads WHERE session_id=? AND field IN ('output','arguments','detail','reasoning','file_changes','image_urls') AND entry_id IN (`+strings.Join(holders, ",")+`)`, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	reverse := map[string]string{"output": "output", "arguments": "arguments", "detail": "detail", "reasoning": "reasoning", "file_changes": "fileChanges", "image_urls": "imageUrls"}
	for rows.Next() {
		var id, field string
		var revision, length int64
		var truncated bool
		if err = rows.Scan(&id, &field, &revision, &length, &truncated); err != nil {
			return nil, err
		}
		name, ok := reverse[field]
		if ok {
			result[id] = append(result[id], windowDescriptor{Field: name, Revision: uint64(revision), Bytes: uint64(length), Truncated: truncated, Available: true})
		}
	}
	return result, rows.Err()
}
func assembleWindowEntries(ctx context.Context, conn *sql.Conn, id string, rows []windowRow) ([]windowEntry, error) {
	positions := []uint32{}
	ids := []string{}
	for _, r := range rows {
		if r.kind == "message" {
			positions = append(positions, r.after)
		} else {
			ids = append(ids, r.id)
		}
	}
	messages, err := queryWindowMessages(ctx, conn, id, positions)
	if err != nil {
		return nil, err
	}
	payloads, err := queryWindowPayloads(ctx, conn, id, ids)
	if err != nil {
		return nil, err
	}
	out := make([]windowEntry, 0, len(rows))
	for _, r := range rows {
		e := windowEntry{Seq: r.seq, Revision: r.revision, TurnID: r.turn, AfterMessage: r.after, BlockIndex: r.block, ActivityIndex: r.activity, id: r.id}
		if r.kind == "message" {
			m, ok := messages[r.after]
			if !ok {
				continue
			}
			desc := []windowDescriptor{{Field: "content", Revision: r.revision, Bytes: m.contentBytes, Available: true}}
			if m.displayBytes != nil {
				desc = append(desc, windowDescriptor{Field: "displayContent", Revision: r.revision, Bytes: *m.displayBytes, Available: true})
			}
			e.Data = windowEntryData{Kind: "message", Message: m.message, Payloads: desc}
			if m.clipped {
				e.Data.ContentWindow = map[string]uint64{"offset": 0, "len": uint64(len(m.message["content"].(string))), "total": m.contentBytes}
			}
		} else {
			if r.compact == nil {
				return nil, errors.New("invalid activity index")
			}
			activity, ok := decodeActivity([]byte(*r.compact))
			if !ok {
				return nil, errors.New("invalid activity index")
			}
			desc := payloads[r.id]
			if desc == nil {
				desc = []windowDescriptor{}
			}
			e.Data = windowEntryData{Kind: "activity", Activity: activity, Payloads: desc}
		}
		out = append(out, e)
	}
	return out, nil
}
