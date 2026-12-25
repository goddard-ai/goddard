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

// TranscriptWindowBackend serves indexed transcript windows. Flush must
// persist pending live transcript changes for targets that require it;
// Convert must create an index for supported legacy detail rows.
type TranscriptWindowBackend struct {
	DB       *sql.DB
	Flush    func(context.Context, string) error
	Convert  func(context.Context, string) (bool, error)
	Fallback transport.RequestBackend
}

func parseWindowCommand(raw json.RawMessage) (storage.TranscriptWindowRequest, error) {
	var req storage.TranscriptWindowRequest
	command, err := exactObject(raw, "type", "request")
	if err != nil {
		return req, err
	}
	fields, err := exactObject(command["request"], "sessionId", "target", "maxEntries", "maxBytes", "knownRevision", "deferNavigation")
	if err != nil {
		return req, err
	}
	if raw, ok := fields["sessionId"]; !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &req.SessionID) != nil {
		return req, errors.New("invalid transcript session")
	}
	target, err := exactObject(fields["target"], "kind", "cursor", "entryId", "turnId", "after")
	if err != nil {
		return req, err
	}
	if raw, ok := target["kind"]; !ok || json.Unmarshal(raw, &req.Target.Kind) != nil {
		return req, errors.New("invalid transcript target")
	}
	switch req.Target.Kind {
	case "latest", "navigation":
	case "before", "after":
		c, err := exactObject(target["cursor"], "seq", "entryId")
		if err != nil {
			return req, err
		}
		cursor := &storage.TranscriptCursor{}
		if raw, ok := c["seq"]; !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &cursor.Seq) != nil {
			return req, errors.New("invalid transcript cursor")
		}
		if raw, ok := c["entryId"]; !ok || json.Unmarshal(raw, &cursor.EntryID) != nil {
			return req, errors.New("invalid transcript cursor")
		}
		req.Target.Cursor = cursor
	case "around":
		var id string
		if raw, ok := target["entryId"]; !ok || json.Unmarshal(raw, &id) != nil {
			return req, errors.New("invalid transcript entry")
		}
		req.Target.EntryID = &id
	case "turn":
		var id string
		if raw, ok := target["turnId"]; !ok || json.Unmarshal(raw, &id) != nil {
			return req, errors.New("invalid transcript turn")
		}
		req.Target.TurnID = &id
		if raw, ok := target["after"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			var n int64
			if json.Unmarshal(raw, &n) != nil {
				return req, errors.New("invalid transcript turn cursor")
			}
			req.Target.After = &n
		}
	default:
		return req, errors.New("invalid transcript target")
	}
	for _, p := range []struct {
		name string
		dest **uint32
	}{{"maxEntries", &req.MaxEntries}, {"maxBytes", &req.MaxBytes}} {
		if raw, ok := fields[p.name]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			var n uint32
			if json.Unmarshal(raw, &n) != nil {
				return req, errors.New("invalid transcript limit")
			}
			*p.dest = &n
		}
	}
	if raw, ok := fields["knownRevision"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		var n uint64
		if json.Unmarshal(raw, &n) != nil {
			return req, errors.New("invalid transcript revision")
		}
		req.KnownRevision = &n
	}
	if raw, ok := fields["deferNavigation"]; ok {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &req.DeferNavigation) != nil {
			return req, errors.New("invalid navigation flag")
		}
	}
	req.SessionID, err = wireuuid.Normalize(req.SessionID)
	if err != nil {
		return req, err
	}
	return req, nil
}
func (b *TranscriptWindowBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "readTranscriptWindow" {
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
	req, err := parseWindowCommand(request.Command)
	if err != nil {
		return nil, err
	}
	window, err := b.ReadWindow(ctx, req)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "transcriptWindow", "window": window}})
}

// ReadWindow flushes and reads a consistent indexed page. A caller that
// needs ordering against runtime events must also hold the task route gate.
func (b *TranscriptWindowBackend) ReadWindow(ctx context.Context, req storage.TranscriptWindowRequest) (*storage.TranscriptWindow, error) {
	if b.DB == nil {
		return nil, errors.New("transcript database is unavailable")
	}
	var err error
	if req.Target.Kind != "before" && req.Target.Kind != "navigation" {
		if b.Flush == nil {
			return nil, errors.New("transcript flush is unavailable")
		}
		if err = b.Flush(ctx, req.SessionID); err != nil {
			return nil, err
		}
	}
	read := func() (*storage.TranscriptWindow, error) {
		conn, e := b.DB.Conn(ctx)
		if e != nil {
			return nil, e
		}
		defer conn.Close()
		return storage.ReadTranscriptWindow(ctx, conn, req)
	}
	window, err := read()
	if err != nil {
		return nil, err
	}
	if window == nil {
		if b.Convert == nil {
			return nil, errors.New("transcript index conversion is unavailable")
		}
		if _, err = b.Convert(ctx, req.SessionID); err != nil {
			return nil, err
		}
		window, err = read()
		if err != nil {
			return nil, err
		}
	}
	if window == nil {
		window = storage.EmptyTranscriptWindow(req.SessionID)
	}
	return window, nil
}
