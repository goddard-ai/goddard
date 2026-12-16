package storage

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"math"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type TranscriptPayloadRequest struct {
	SessionID        string  `json:"sessionId"`
	EntryID          string  `json:"entryId"`
	Field            string  `json:"field"`
	ExpectedRevision *uint64 `json:"expectedRevision,omitempty"`
	Offset           uint64  `json:"offset"`
	Limit            uint64  `json:"limit"`
}
type TranscriptPayload struct {
	EntryID     string  `json:"entryId"`
	Field       string  `json:"field"`
	Revision    uint64  `json:"revision"`
	Stale       bool    `json:"stale,omitempty"`
	TotalBytes  uint64  `json:"totalBytes"`
	Offset      uint64  `json:"offset"`
	Content     string  `json:"content"`
	Complete    bool    `json:"complete"`
	Unavailable *string `json:"unavailable,omitempty"`
}

var transcriptPayloadFields = map[string]string{"output": "output", "arguments": "arguments", "detail": "detail", "reasoning": "reasoning", "fileChanges": "file_changes", "imageUrls": "image_urls", "content": "content", "displayContent": "display_content", "attachments": "attachments", "atoms": "atoms", "notice": "notice"}

func payloadUnavailable(req TranscriptPayloadRequest, revision uint64, reason string) *TranscriptPayload {
	return &TranscriptPayload{EntryID: req.EntryID, Field: req.Field, Revision: revision, Offset: req.Offset, Complete: true, Unavailable: &reason}
}

// ReadTranscriptPayload reads a bounded byte range from an existing index in
// one SQLite snapshot. A nil result means the index has not been converted;
// the caller must run the legacy conversion or report it unavailable.
func ReadTranscriptPayload(ctx context.Context, conn *sql.Conn, req TranscriptPayloadRequest) (*TranscriptPayload, error) {
	id, err := wireuuid.Normalize(req.SessionID)
	if err != nil {
		return nil, err
	}
	entry, err := wireuuid.Normalize(req.EntryID)
	if err != nil {
		return nil, err
	}
	req.SessionID = id
	req.EntryID = entry
	field, ok := transcriptPayloadFields[req.Field]
	if !ok {
		return nil, errors.New("invalid transcript payload field")
	}
	if req.Offset > math.MaxInt64-1 {
		return nil, errors.New("transcript offset exceeds SQLite range")
	}
	if _, err = conn.ExecContext(ctx, "BEGIN"); err != nil {
		return nil, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	result, err := readTranscriptPayloadInTransaction(ctx, conn, req, field)
	if err != nil {
		return nil, err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return nil, err
	}
	return result, nil
}
func readTranscriptPayloadInTransaction(ctx context.Context, conn *sql.Conn, req TranscriptPayloadRequest, field string) (*TranscriptPayload, error) {
	var exists int
	err := conn.QueryRowContext(ctx, `SELECT 1 FROM transcript_heads WHERE session_id=?`, req.SessionID).Scan(&exists)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var kind string
	var entryRev int64
	err = conn.QueryRowContext(ctx, `SELECT kind,revision FROM transcript_entries WHERE session_id=? AND entry_id=?`, req.SessionID, req.EntryID).Scan(&kind, &entryRev)
	if errors.Is(err, sql.ErrNoRows) {
		return payloadUnavailable(req, 0, "entry no longer exists"), nil
	}
	if err != nil {
		return nil, err
	}
	revision := uint64(entryRev)
	limit := req.Limit
	if limit < 1 {
		limit = 1
	}
	if limit > 65536 {
		limit = 65536
	}
	pad := uint64(0)
	if req.Offset > 4 {
		pad = req.Offset - 4
	}
	var blob []byte
	var total sql.NullInt64
	if kind == "message" {
		switch field {
		case "content", "display_content", "attachments", "atoms", "notice":
		default:
			return payloadUnavailable(req, revision, "field does not exist on messages"), nil
		}
		query := fmt.Sprintf(`SELECT CAST(substr(CAST(%s AS BLOB),?,?) AS BLOB),octet_length(%s) FROM messages WHERE session_id=? AND id=?`, field, field)
		err = conn.QueryRowContext(ctx, query, int64(pad)+1, int64(limit)+8, req.SessionID, req.EntryID).Scan(&blob, &total)
		if errors.Is(err, sql.ErrNoRows) {
			return payloadUnavailable(req, revision, "field is absent"), nil
		}
		if err != nil {
			return nil, err
		}
		if !total.Valid {
			return nil, fmt.Errorf("Invalid column type Null at index: 0, name: CAST(substr(CAST(%s AS BLOB), ?2, ?3) AS BLOB)", field)
		}
	} else {
		var truncated int64
		var payloadRev int64
		err = conn.QueryRowContext(ctx, `SELECT CAST(substr(content,?,?) AS BLOB),bytes,truncated,revision FROM transcript_payloads WHERE session_id=? AND entry_id=? AND field=?`, int64(pad)+1, int64(limit)+8, req.SessionID, req.EntryID, field).Scan(&blob, &total, &truncated, &payloadRev)
		if errors.Is(err, sql.ErrNoRows) {
			return payloadUnavailable(req, revision, "payload was pruned"), nil
		}
		if err != nil {
			return nil, err
		}
		revision = uint64(payloadRev)
	}
	content, actualOffset := transcriptUTF8Range(blob, req.Offset, limit)
	length := uint64(total.Int64)
	return &TranscriptPayload{EntryID: req.EntryID, Field: req.Field, Revision: revision, Stale: req.ExpectedRevision != nil && *req.ExpectedRevision != revision, TotalBytes: length, Offset: actualOffset, Content: content, Complete: actualOffset+uint64(len(content)) >= length}, nil
}
func transcriptUTF8Range(blob []byte, offset, limit uint64) (string, uint64) {
	pad := uint64(0)
	if offset > 4 {
		pad = offset - 4
	}
	lo := offset - pad
	if lo > uint64(len(blob)) {
		lo = uint64(len(blob))
	}
	hi := offset + limit - pad
	if hi > uint64(len(blob)) {
		hi = uint64(len(blob))
	}
	for lo < hi && blob[lo]&0xc0 == 0x80 {
		lo++
	}
	for hi > lo && hi < uint64(len(blob)) && blob[hi]&0xc0 == 0x80 {
		hi--
	}
	return strings.ToValidUTF8(string(blob[lo:hi]), "\ufffd"), pad + lo
}
