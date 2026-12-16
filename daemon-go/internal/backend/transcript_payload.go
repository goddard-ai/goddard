package backend

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// TranscriptPayloadBackend adds indexed payload-range reads. Convert must
// implement the daemon's legacy index conversion; without it an unconverted
// session returns an error rather than pretending its transcript is absent.
type TranscriptPayloadBackend struct {
	DB       *sql.DB
	Convert  func(context.Context, string) (bool, error)
	Fallback transport.RequestBackend
}

func exactObject(raw []byte, names ...string) (map[string]json.RawMessage, error) {
	if !utf8.Valid(raw) || !wirejson.ValidSurrogates(raw) {
		return nil, errors.New("invalid JSON Unicode")
	}
	known := map[string]bool{}
	for _, name := range names {
		known[name] = true
	}
	d := json.NewDecoder(bytes.NewReader(raw))
	token, err := d.Token()
	if err != nil || token != json.Delim('{') {
		return nil, errors.New("expected JSON object")
	}
	fields := map[string]json.RawMessage{}
	for d.More() {
		token, err = d.Token()
		if err != nil {
			return nil, err
		}
		key, ok := token.(string)
		if !ok {
			return nil, errors.New("invalid JSON key")
		}
		var value json.RawMessage
		if err = d.Decode(&value); err != nil {
			return nil, err
		}
		if known[key] {
			if _, exists := fields[key]; exists {
				return nil, errors.New("duplicate JSON field")
			}
			fields[key] = value
		}
	}
	if _, err = d.Token(); err != nil {
		return nil, err
	}
	var extra any
	if err = d.Decode(&extra); err != io.EOF {
		return nil, errors.New("trailing JSON")
	}
	return fields, nil
}
func parseTranscriptPayloadCommand(raw json.RawMessage) (storage.TranscriptPayloadRequest, error) {
	var req storage.TranscriptPayloadRequest
	command, err := exactObject(raw, "type", "request")
	if err != nil {
		return req, err
	}
	fields, err := exactObject(command["request"], "sessionId", "entryId", "field", "expectedRevision", "offset", "limit")
	if err != nil {
		return req, err
	}
	for _, field := range []struct {
		name string
		dest *string
	}{{"sessionId", &req.SessionID}, {"entryId", &req.EntryID}, {"field", &req.Field}} {
		raw, ok := fields[field.name]
		if !ok || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, field.dest) != nil {
			return req, errors.New("invalid transcript payload request")
		}
	}
	for _, field := range []struct {
		name string
		dest *uint64
	}{{"offset", &req.Offset}, {"limit", &req.Limit}} {
		if raw, ok := fields[field.name]; ok {
			if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, field.dest) != nil {
				return req, errors.New("invalid transcript payload range")
			}
		}
	}
	if raw, ok := fields["expectedRevision"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		var revision uint64
		if json.Unmarshal(raw, &revision) != nil {
			return req, errors.New("invalid transcript revision")
		}
		req.ExpectedRevision = &revision
	}
	req.SessionID, err = wireuuid.Normalize(req.SessionID)
	if err != nil {
		return req, err
	}
	req.EntryID, err = wireuuid.Normalize(req.EntryID)
	if err != nil {
		return req, err
	}
	return req, nil
}
func (b *TranscriptPayloadBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "readTranscriptPayload" {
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
	req, err := parseTranscriptPayloadCommand(request.Command)
	if err != nil {
		return nil, err
	}
	read := func() (*storage.TranscriptPayload, error) {
		conn, e := b.DB.Conn(ctx)
		if e != nil {
			return nil, e
		}
		defer conn.Close()
		return storage.ReadTranscriptPayload(ctx, conn, req)
	}
	payload, err := read()
	if err != nil {
		return nil, err
	}
	if payload == nil {
		if b.Convert == nil {
			return nil, errors.New("transcript index conversion is unavailable")
		}
		if _, err = b.Convert(ctx, req.SessionID); err != nil {
			return nil, err
		}
		payload, err = read()
		if err != nil {
			return nil, err
		}
	}
	if payload == nil {
		reason := "session has no retained transcript"
		payload = &storage.TranscriptPayload{EntryID: req.EntryID, Field: req.Field, Offset: req.Offset, Complete: true, Unavailable: &reason}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "transcriptPayload", "payload": payload}})
}
