package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// TranscriptIndexEntry and related types are an already flattened, validated
// projection of a session. Fingerprints must use the Rust store's algorithms;
// this low-level writer does not yet build the projection from an AgentSession.
type TranscriptIndexEntry struct {
	ID, Kind                  string
	TurnID                    *string
	AfterMessage              uint32
	BlockIndex, ActivityIndex *uint32
	Fingerprint               uint64
	Compact                   *string
	Payloads                  []TranscriptIndexPayload
}
type TranscriptIndexPayload struct {
	Field       string
	Fingerprint uint64
	Truncated   bool
	Content     []byte
}
type TranscriptIndexTurn struct {
	ID    string
	Count uint64
	Data  string
}
type TranscriptIndexInput struct {
	SessionID      string
	Entries        []TranscriptIndexEntry
	Turns          []TranscriptIndexTurn
	MessageCount   uint32
	QueuedMessages string
	SessionHeader  string
	DetailsPruned  bool
}

// TranscriptIndexBatch is detached from caller-owned buffers and must be
// written in the same transaction as the detail and messages it describes.
type TranscriptIndexBatch struct{ input TranscriptIndexInput }

func PrepareTranscriptIndex(in TranscriptIndexInput) (*TranscriptIndexBatch, error) {
	id, err := wireuuid.Normalize(in.SessionID)
	if err != nil {
		return nil, err
	}
	in.SessionID = id
	if !json.Valid([]byte(in.QueuedMessages)) || !json.Valid([]byte(in.SessionHeader)) {
		return nil, errors.New("invalid transcript index JSON")
	}
	in.Entries = append([]TranscriptIndexEntry(nil), in.Entries...)
	in.Turns = append([]TranscriptIndexTurn(nil), in.Turns...)
	seenPayload := map[string]bool{}
	seenTurn := map[string]bool{}
	for i := range in.Entries {
		e := &in.Entries[i]
		e.ID, err = wireuuid.Normalize(e.ID)
		if err != nil {
			return nil, err
		}
		if e.Kind != "message" && e.Kind != "activity" {
			return nil, errors.New("invalid transcript entry kind")
		}
		if e.TurnID != nil {
			id, err := wireuuid.Normalize(*e.TurnID)
			if err != nil {
				return nil, err
			}
			e.TurnID = &id
		}
		e.BlockIndex = clonePtr(e.BlockIndex)
		e.ActivityIndex = clonePtr(e.ActivityIndex)
		e.Compact = clonePtr(e.Compact)
		if e.Compact != nil && !json.Valid([]byte(*e.Compact)) {
			return nil, errors.New("invalid compact activity")
		}
		e.Payloads = append([]TranscriptIndexPayload(nil), e.Payloads...)
		for j := range e.Payloads {
			p := &e.Payloads[j]
			switch p.Field {
			case "output", "arguments", "detail", "reasoning", "file_changes", "image_urls":
			default:
				return nil, errors.New("invalid activity payload field")
			}
			if e.Kind != "activity" {
				return nil, errors.New("message entry cannot own activity payload")
			}
			key := e.ID + "/" + p.Field
			if seenPayload[key] {
				return nil, errors.New("duplicate activity payload")
			}
			seenPayload[key] = true
			p.Content = append([]byte{}, p.Content...)
		}
	}
	for i := range in.Turns {
		turn := &in.Turns[i]
		turn.ID, err = wireuuid.Normalize(turn.ID)
		if err != nil {
			return nil, err
		}
		if seenTurn[turn.ID] {
			return nil, errors.New("duplicate transcript turn")
		}
		seenTurn[turn.ID] = true
		if !json.Valid([]byte(turn.Data)) {
			return nil, errors.New("invalid transcript turn")
		}
	}
	return &TranscriptIndexBatch{input: in}, nil
}

type storedIndexEntry struct {
	id          string
	fingerprint int64
}
type indexPayloadKey struct{ id, field string }
type storedIndexPayload struct {
	fingerprint int64
	truncated   bool
	content     []byte
}
type storedIndexTurn struct {
	position int64
	data     string
}

// Write reconciles the index on a caller-owned transaction. It returns the
// committed head revision only after the transaction owner successfully
// commits. Caller must fence stale session batches and keep canonical detail,
// messages and detached tool payloads synchronized with this projection.
func (b *TranscriptIndexBatch) Write(ctx context.Context, conn *sql.Conn) (uint64, error) {
	if b == nil || conn == nil {
		return 0, errors.New("transcript index batch is not initialized")
	}
	in := b.input
	var revision, entryCount, messageCount int64
	var queued string
	var pruned bool
	var header sql.NullString
	err := conn.QueryRowContext(ctx, `SELECT revision,entry_count,message_count,queued_messages,details_pruned,session_header FROM transcript_heads WHERE session_id=?`, in.SessionID).Scan(&revision, &entryCount, &messageCount, &queued, &pruned, &header)
	hasHead := err == nil
	if err != nil && err != sql.ErrNoRows {
		return 0, err
	}
	if hasHead && (revision < 0 || revision == math.MaxInt64) {
		return 0, errors.New("invalid transcript revision")
	}
	next := revision + 1
	rows, err := conn.QueryContext(ctx, `SELECT entry_id,fingerprint FROM transcript_entries WHERE session_id=? ORDER BY seq`, in.SessionID)
	if err != nil {
		return 0, err
	}
	var entries []storedIndexEntry
	for rows.Next() {
		var e storedIndexEntry
		if err = rows.Scan(&e.id, &e.fingerprint); err != nil {
			rows.Close()
			return 0, err
		}
		entries = append(entries, e)
	}
	if err = rows.Err(); err != nil {
		rows.Close()
		return 0, err
	}
	if err = rows.Close(); err != nil {
		return 0, err
	}
	rows, err = conn.QueryContext(ctx, `SELECT entry_id,field,fingerprint,truncated,content FROM transcript_payloads WHERE session_id=?`, in.SessionID)
	if err != nil {
		return 0, err
	}
	payloads := map[indexPayloadKey]storedIndexPayload{}
	for rows.Next() {
		var k indexPayloadKey
		var p storedIndexPayload
		if err = rows.Scan(&k.id, &k.field, &p.fingerprint, &p.truncated, &p.content); err != nil {
			rows.Close()
			return 0, err
		}
		payloads[k] = p
	}
	if err = rows.Err(); err != nil {
		rows.Close()
		return 0, err
	}
	if err = rows.Close(); err != nil {
		return 0, err
	}
	rows, err = conn.QueryContext(ctx, `SELECT turn_id,position,data FROM transcript_turns WHERE session_id=?`, in.SessionID)
	if err != nil {
		return 0, err
	}
	turns := map[string]storedIndexTurn{}
	for rows.Next() {
		var id string
		var v storedIndexTurn
		if err = rows.Scan(&id, &v.position, &v.data); err != nil {
			rows.Close()
			return 0, err
		}
		turns[id] = v
	}
	if err = rows.Err(); err != nil {
		rows.Close()
		return 0, err
	}
	if err = rows.Close(); err != nil {
		return 0, err
	}
	changed := false
	for seq, e := range in.Entries {
		if seq >= len(entries) || entries[seq] != (storedIndexEntry{e.ID, int64(e.Fingerprint)}) {
			changed = true
			var compactBytes int
			if e.Compact != nil {
				compactBytes = len(*e.Compact)
			}
			_, err = conn.ExecContext(ctx, `INSERT INTO transcript_entries(session_id,seq,entry_id,kind,turn_id,after_message,block_index,activity_index,revision,fingerprint,compact,compact_bytes) VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(session_id,seq) DO UPDATE SET entry_id=excluded.entry_id,kind=excluded.kind,turn_id=excluded.turn_id,after_message=excluded.after_message,block_index=excluded.block_index,activity_index=excluded.activity_index,revision=excluded.revision,fingerprint=excluded.fingerprint,compact=excluded.compact,compact_bytes=excluded.compact_bytes`, in.SessionID, seq, e.ID, e.Kind, e.TurnID, e.AfterMessage, e.BlockIndex, e.ActivityIndex, next, int64(e.Fingerprint), e.Compact, compactBytes)
			if err != nil {
				return 0, err
			}
		}
		for _, p := range e.Payloads {
			k := indexPayloadKey{e.ID, p.Field}
			old, ok := payloads[k]
			delete(payloads, k)
			if ok && old.fingerprint == int64(p.Fingerprint) && old.truncated == p.Truncated && bytes.Equal(old.content, p.Content) {
				continue
			}
			changed = true
			_, err = conn.ExecContext(ctx, `INSERT INTO transcript_payloads(session_id,entry_id,field,revision,fingerprint,bytes,truncated,content) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(session_id,entry_id,field) DO UPDATE SET revision=excluded.revision,fingerprint=excluded.fingerprint,bytes=excluded.bytes,truncated=excluded.truncated,content=excluded.content`, in.SessionID, e.ID, p.Field, next, int64(p.Fingerprint), len(p.Content), p.Truncated, p.Content)
			if err != nil {
				return 0, err
			}
		}
	}
	if len(entries) > len(in.Entries) {
		changed = true
		if _, err = conn.ExecContext(ctx, `DELETE FROM transcript_entries WHERE session_id=? AND seq>=?`, in.SessionID, len(in.Entries)); err != nil {
			return 0, err
		}
	}
	for k := range payloads {
		changed = true
		if _, err = conn.ExecContext(ctx, `DELETE FROM transcript_payloads WHERE session_id=? AND entry_id=? AND field=?`, in.SessionID, k.id, k.field); err != nil {
			return 0, err
		}
	}
	for pos, t := range in.Turns {
		old, ok := turns[t.ID]
		delete(turns, t.ID)
		if ok && old == (storedIndexTurn{int64(pos), t.Data}) {
			continue
		}
		changed = true
		if _, err = conn.ExecContext(ctx, `INSERT INTO transcript_turns(session_id,turn_id,turn_count,position,data) VALUES(?,?,?,?,?) ON CONFLICT(session_id,turn_id) DO UPDATE SET turn_count=excluded.turn_count,position=excluded.position,data=excluded.data`, in.SessionID, t.ID, int64(t.Count), pos, t.Data); err != nil {
			return 0, err
		}
	}
	for id := range turns {
		changed = true
		if _, err = conn.ExecContext(ctx, `DELETE FROM transcript_turns WHERE session_id=? AND turn_id=?`, in.SessionID, id); err != nil {
			return 0, err
		}
	}
	if !changed && hasHead && entryCount == int64(len(in.Entries)) && messageCount == int64(in.MessageCount) && queued == in.QueuedMessages && pruned == in.DetailsPruned && header.Valid && header.String == in.SessionHeader {
		return uint64(revision), nil
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO transcript_heads(session_id,revision,entry_count,message_count,queued_messages,details_pruned,session_header) VALUES(?,?,?,?,?,?,?) ON CONFLICT(session_id) DO UPDATE SET revision=excluded.revision,entry_count=excluded.entry_count,message_count=excluded.message_count,queued_messages=excluded.queued_messages,details_pruned=excluded.details_pruned,session_header=excluded.session_header`, in.SessionID, next, len(in.Entries), in.MessageCount, in.QueuedMessages, in.DetailsPruned, in.SessionHeader)
	if err != nil {
		return 0, fmt.Errorf("write transcript head: %w", err)
	}
	return uint64(next), nil
}
