package backend

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// TranscriptFindBackend serves bounded literal searches of indexed sessions.
// The host must flush live transcript state and convert legacy detail rows.
type TranscriptFindBackend struct {
	DB       *sql.DB
	Flush    func(context.Context, string) error
	Convert  func(context.Context, string) (bool, error)
	Fallback transport.RequestBackend
}

func parseFindCommand(raw json.RawMessage) (storage.TranscriptFindRequest, error) {
	var req storage.TranscriptFindRequest
	command, err := exactObject(raw, "type", "request")
	if err != nil {
		return req, err
	}
	fields, err := exactObject(command["request"], "sessionId", "query", "scopes", "cursor", "after", "knownRevision")
	if err != nil {
		return req, err
	}
	for _, field := range []struct {
		name string
		dst  *string
	}{{"sessionId", &req.SessionID}, {"query", &req.Query}} {
		raw, ok := fields[field.name]
		if !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, field.dst) != nil {
			return req, errors.New("invalid transcript search request")
		}
	}
	req.SessionID, err = wireuuid.Normalize(req.SessionID)
	if err != nil {
		return req, err
	}
	if raw, ok := fields["scopes"]; ok {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &req.Scopes) != nil {
			return req, errors.New("invalid transcript search scopes")
		}
		for _, scope := range req.Scopes {
			switch scope {
			case "conversation", "outputs", "arguments", "reasoning", "details":
			default:
				return req, errors.New("invalid transcript search scope")
			}
		}
	}
	if raw, ok := fields["cursor"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		fields, e := exactObject(raw, "seq", "field", "fieldOffset")
		if e != nil {
			return req, e
		}
		cursor := &storage.TranscriptFindCursor{}
		if raw, ok := fields["seq"]; !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &cursor.Seq) != nil {
			return req, errors.New("invalid transcript search cursor")
		}
		if raw, ok := fields["field"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			var field string
			if json.Unmarshal(raw, &field) != nil {
				return req, errors.New("invalid transcript search field")
			}
			switch field {
			case "output", "arguments", "detail", "reasoning", "fileChanges", "imageUrls", "content", "displayContent", "attachments", "atoms", "notice":
			default:
				return req, errors.New("invalid transcript search field")
			}
			cursor.Field = &field
		}
		if raw, ok := fields["fieldOffset"]; ok {
			if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &cursor.FieldOffset) != nil {
				return req, errors.New("invalid transcript search offset")
			}
		}
		req.Cursor = cursor
	}
	if raw, ok := fields["after"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		fields, e := exactObject(raw, "seq", "entryId")
		if e != nil {
			return req, e
		}
		after := &storage.TranscriptCursor{}
		if raw, ok := fields["seq"]; !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &after.Seq) != nil {
			return req, errors.New("invalid transcript cursor")
		}
		if raw, ok := fields["entryId"]; !ok || json.Unmarshal(raw, &after.EntryID) != nil {
			return req, errors.New("invalid transcript cursor")
		}
		after.EntryID, e = wireuuid.Normalize(after.EntryID)
		if e != nil {
			return req, e
		}
		req.After = after
	}
	if raw, ok := fields["knownRevision"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		var n uint64
		if json.Unmarshal(raw, &n) != nil {
			return req, errors.New("invalid transcript revision")
		}
		req.KnownRevision = &n
	}
	return req, nil
}
func (b *TranscriptFindBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "findTranscript" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if b.DB == nil {
		return nil, errors.New("transcript database is unavailable")
	}
	req, err := parseFindCommand(request.Command)
	if err != nil {
		return nil, err
	}
	if b.Flush == nil {
		return nil, errors.New("transcript flush is unavailable")
	}
	if err = b.Flush(ctx, req.SessionID); err != nil {
		return nil, err
	}
	read := func() (*storage.TranscriptFindResult, error) {
		conn, e := b.DB.Conn(ctx)
		if e != nil {
			return nil, e
		}
		defer conn.Close()
		return storage.FindTranscript(ctx, conn, req)
	}
	result, err := read()
	if err != nil {
		return nil, err
	}
	if !result.IndexComplete {
		if b.Convert == nil {
			return nil, errors.New("transcript index conversion is unavailable")
		}
		converted, e := b.Convert(ctx, req.SessionID)
		if e != nil {
			return nil, e
		}
		if converted {
			result, err = read()
			if err != nil {
				return nil, err
			}
		}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "transcriptFind", "result": result}})
}
