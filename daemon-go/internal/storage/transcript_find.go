package storage

import (
	"context"
	"database/sql"
	"errors"
	"math"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type TranscriptFindCursor struct {
	Seq         int64   `json:"seq"`
	Field       *string `json:"field,omitempty"`
	FieldOffset uint64  `json:"fieldOffset"`
}
type TranscriptFindRequest struct {
	SessionID     string                `json:"sessionId"`
	Query         string                `json:"query"`
	Scopes        []string              `json:"scopes,omitempty"`
	Cursor        *TranscriptFindCursor `json:"cursor,omitempty"`
	After         *TranscriptCursor     `json:"after,omitempty"`
	KnownRevision *uint64               `json:"knownRevision,omitempty"`
}
type TranscriptFindMatch struct {
	EntryID              string `json:"entryId"`
	Seq                  int64  `json:"seq"`
	Field                string `json:"field"`
	Offset               uint64 `json:"offset"`
	Len                  uint64 `json:"len"`
	Snippet              string `json:"snippet"`
	MatchOffsetInSnippet uint64 `json:"matchOffsetInSnippet"`
	Revision             uint64 `json:"revision"`
}
type TranscriptFindResult struct {
	SessionID     string                `json:"sessionId"`
	Revision      uint64                `json:"revision"`
	Matches       []TranscriptFindMatch `json:"matches"`
	Count         uint64                `json:"count"`
	Complete      bool                  `json:"complete"`
	Cursor        *TranscriptFindCursor `json:"cursor,omitempty"`
	IndexComplete bool                  `json:"indexComplete"`
}

var findFieldRank = map[string]int{"output": 0, "arguments": 1, "detail": 2, "reasoning": 3, "fileChanges": 4, "imageUrls": 5, "content": 6, "displayContent": 7, "attachments": 8, "atoms": 9, "notice": 10}

func asciiLower(value string) string {
	data := []byte(value)
	for i, c := range data {
		if c >= 'A' && c <= 'Z' {
			data[i] = c + ('a' - 'A')
		}
	}
	return string(data)
}

// FindTranscript scans matching fields in bounded pages of indexed transcript
// data. A result with IndexComplete=false requires legacy conversion.
func FindTranscript(ctx context.Context, conn *sql.Conn, request TranscriptFindRequest) (*TranscriptFindResult, error) {
	id, err := wireuuid.Normalize(request.SessionID)
	if err != nil {
		return nil, err
	}
	request.SessionID = id
	scopes := map[string]bool{}
	for _, scope := range request.Scopes {
		switch scope {
		case "conversation", "outputs", "arguments", "reasoning", "details":
			scopes[scope] = true
		default:
			return nil, errors.New("invalid transcript search scope")
		}
	}
	if len(scopes) == 0 {
		scopes["conversation"] = true
		scopes["outputs"] = true
	}
	if request.Cursor != nil && request.Cursor.Field != nil {
		if _, ok := findFieldRank[*request.Cursor.Field]; !ok {
			return nil, errors.New("invalid transcript search field")
		}
	}
	if _, err = conn.ExecContext(ctx, "BEGIN"); err != nil {
		return nil, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	result, err := findTranscriptInTransaction(ctx, conn, request, scopes)
	if err != nil {
		return nil, err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return nil, err
	}
	return result, nil
}
func findTranscriptInTransaction(ctx context.Context, conn *sql.Conn, req TranscriptFindRequest, scopes map[string]bool) (*TranscriptFindResult, error) {
	result := &TranscriptFindResult{SessionID: req.SessionID, Matches: []TranscriptFindMatch{}}
	var revision, entryCount int64
	err := conn.QueryRowContext(ctx, `SELECT revision,entry_count FROM transcript_heads WHERE session_id=?`, req.SessionID).Scan(&revision, &entryCount)
	if errors.Is(err, sql.ErrNoRows) {
		return result, nil
	}
	if err != nil {
		return nil, err
	}
	result.Revision = uint64(revision)
	result.IndexComplete = true
	needle := asciiLower(req.Query)
	after := int64(-1)
	if req.After != nil {
		after = req.After.Seq
	}
	lo := int64(0)
	if req.Cursor != nil && req.Cursor.Seq > 0 {
		lo = req.Cursor.Seq
	}
	var examined uint64
	var end *TranscriptFindCursor
	for {
		hi := lo + 512
		if hi < lo || hi > entryCount {
			hi = entryCount
		}
		rows, err := readWindowRows(ctx, conn, TranscriptWindowRequest{SessionID: req.SessionID, Target: TranscriptWindowTarget{Kind: "latest"}}, lo, hi)
		if err != nil {
			return nil, err
		}
		if len(rows) == 0 {
			result.Complete = true
			break
		}
		hits, err := findFieldHits(ctx, conn, req.SessionID, lo, hi, needle, scopes)
		if err != nil {
			return nil, err
		}
		for _, row := range rows {
			fields := []string{}
			if row.kind == "message" {
				if scopes["conversation"] {
					fields = append(fields, "content")
				}
			} else {
				for _, pair := range []struct{ scope, field string }{{"outputs", "output"}, {"arguments", "arguments"}, {"reasoning", "reasoning"}, {"details", "detail"}} {
					if scopes[pair.scope] {
						fields = append(fields, pair.field)
					}
				}
			}
			for _, field := range fields {
				resuming := req.Cursor != nil && req.Cursor.Seq == row.seq
				if resuming && req.Cursor.Field != nil && findFieldRank[field] < findFieldRank[*req.Cursor.Field] {
					continue
				}
				if !hits[findHit{row.seq, field}] {
					continue
				}
				offset := uint64(0)
				if resuming && req.Cursor.Field != nil && *req.Cursor.Field == field {
					offset = req.Cursor.FieldOffset
				}
				for {
					text, total, found, err := readFindChunk(ctx, conn, req.SessionID, row, field, offset)
					if err != nil {
						return nil, err
					}
					if !found {
						break
					}
					examined += uint64(len(text))
					folded := asciiLower(text)
					indexes := matchIndexes(folded, needle)
					for _, index := range indexes {
						if row.seq >= after {
							snippet, within := findSnippet(text, index, len(needle))
							result.Matches = append(result.Matches, TranscriptFindMatch{EntryID: row.id, Seq: row.seq, Field: field, Offset: offset + uint64(index), Len: uint64(len(needle)), Snippet: snippet, MatchOffsetInSnippet: uint64(within), Revision: result.Revision})
						}
					}
					offset += uint64(len(text))
					if len(result.Matches) >= 200 || examined >= 256*1024 {
						f := field
						end = &TranscriptFindCursor{Seq: row.seq, Field: &f, FieldOffset: offset}
						result.Cursor = end
						result.Count = uint64(len(result.Matches))
						return result, nil
					}
					if offset >= total {
						break
					}
					if len(text) == 0 {
						return nil, errors.New("transcript search made no progress")
					}
				}
			}
			end = &TranscriptFindCursor{Seq: row.seq + 1}
		}
		last := rows[len(rows)-1].seq
		if last+1 >= entryCount {
			result.Complete = true
			break
		}
		lo = last + 1
	}
	if !result.Complete {
		result.Cursor = end
	}
	result.Count = uint64(len(result.Matches))
	return result, nil
}

type findHit struct {
	seq   int64
	field string
}

func findFieldHits(ctx context.Context, conn *sql.Conn, id string, lo, hi int64, needle string, scopes map[string]bool) (map[findHit]bool, error) {
	opt := func(scope, field string) any {
		if scopes[scope] {
			return field
		}
		return nil
	}
	rows, err := conn.QueryContext(ctx, `SELECT e.seq,'content' FROM transcript_entries e JOIN messages m ON m.id=e.entry_id AND m.session_id=e.session_id WHERE ? AND e.session_id=? AND e.seq>=? AND e.seq<? AND e.kind='message' AND instr(lower(m.content),?)>0 UNION ALL SELECT e.seq,p.field FROM transcript_entries e JOIN transcript_payloads p ON p.session_id=e.session_id AND p.entry_id=e.entry_id WHERE e.session_id=? AND e.seq>=? AND e.seq<? AND e.kind='activity' AND p.field IN (?,?,?,?) AND instr(lower(CAST(p.content AS TEXT)),?)>0`, scopes["conversation"], id, lo, hi, needle, id, lo, hi, opt("outputs", "output"), opt("arguments", "arguments"), opt("reasoning", "reasoning"), opt("details", "detail"), needle)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	hits := map[findHit]bool{}
	for rows.Next() {
		var hit findHit
		if err = rows.Scan(&hit.seq, &hit.field); err != nil {
			return nil, err
		}
		hits[hit] = true
	}
	return hits, rows.Err()
}
func readFindChunk(ctx context.Context, conn *sql.Conn, id string, row windowRow, field string, offset uint64) (string, uint64, bool, error) {
	if offset > math.MaxInt64-1 {
		return "", 0, false, errors.New("transcript search offset exceeds SQLite range")
	}
	var blob []byte
	var total int64
	var err error
	if row.kind == "message" {
		err = conn.QueryRowContext(ctx, `SELECT CAST(substr(CAST(content AS BLOB),?,?) AS BLOB),octet_length(content) FROM messages WHERE session_id=? AND id=?`, int64(offset)+1, 65536, id, row.id).Scan(&blob, &total)
	} else {
		err = conn.QueryRowContext(ctx, `SELECT CAST(substr(content,?,?) AS BLOB),bytes FROM transcript_payloads WHERE session_id=? AND entry_id=? AND field=?`, int64(offset)+1, 65536, id, row.id, transcriptPayloadFields[field]).Scan(&blob, &total)
	}
	if errors.Is(err, sql.ErrNoRows) {
		return "", 0, false, nil
	}
	if err != nil {
		return "", 0, false, err
	}
	if blob == nil {
		return "", 0, false, errors.New("invalid null transcript search content")
	}
	return strings.ToValidUTF8(string(blob), "\ufffd"), uint64(total), true, nil
}
func matchIndexes(text, needle string) []int {
	out := []int{}
	if needle == "" {
		out = append(out, 0)
		for i := range text {
			if i > 0 {
				out = append(out, i)
			}
		}
		if len(text) > 0 {
			out = append(out, len(text))
		}
		return out
	}
	for start := 0; start <= len(text); {
		i := strings.Index(text[start:], needle)
		if i < 0 {
			break
		}
		i += start
		out = append(out, i)
		start = i + len(needle)
	}
	return out
}
func findSnippet(text string, offset, length int) (string, int) {
	start := offset - 60
	if start < 0 {
		start = 0
	}
	for start > 0 && !utf8.RuneStart(text[start]) {
		start--
	}
	end := offset + length + 60
	if end > len(text) {
		end = len(text)
	}
	for end < len(text) && !utf8.RuneStart(text[end]) {
		end++
	}
	return text[start:end], offset - start
}
