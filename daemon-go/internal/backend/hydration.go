// Package backend contains experimental command handlers for the Go daemon.
package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// HydrationBackend adds the hydrateSession command to an experimental backend.
// Projection must apply the owning daemon's Boss employee selection before a
// session is returned. Remaining commands are delegated to Fallback; this is
// not a complete daemon backend or a shipping entry point.
type HydrationBackend struct {
	Sessions   *storage.LiveSessions
	Projection func(context.Context, string, map[string]json.RawMessage) (map[string]json.RawMessage, error)
	Fallback   transport.RequestBackend
}

func (b *HydrationBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil || bytes.Equal(bytes.TrimSpace(fields["type"]), []byte("null")) {
		return nil, errors.New("invalid command type")
	}
	if kind != "hydrateSession" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	fields, err = commandFields(request.Command, true)
	if err != nil {
		return nil, err
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if b.Sessions == nil || b.Projection == nil {
		return nil, errors.New("session hydration backend is not initialized")
	}
	var id string
	if json.Unmarshal(fields["sessionId"], &id) != nil {
		return nil, errors.New("invalid session ID")
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return nil, errors.New("invalid session ID")
	}
	session, err := b.Sessions.Hydrate(ctx, id)
	if err != nil {
		return nil, err
	}
	if session != nil {
		session, err = b.Projection(ctx, id, session)
		if err != nil {
			return nil, err
		}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "session", "session": session}})
}

// commandFields checks the exact fields relevant to hydrateSession. Unknown
// fields are ignored; duplicate known fields must not be silently overwritten.
func commandFields(raw []byte, hydration bool) (map[string]json.RawMessage, error) {
	if !utf8.Valid(raw) || !wirejson.ValidSurrogates(raw) {
		return nil, errors.New("invalid command")
	}
	decoder := json.NewDecoder(bytes.NewReader(raw))
	token, err := decoder.Token()
	if err != nil || token != json.Delim('{') {
		return nil, errors.New("invalid command")
	}
	fields := make(map[string]json.RawMessage)
	for decoder.More() {
		token, err := decoder.Token()
		if err != nil {
			return nil, err
		}
		key, ok := token.(string)
		if !ok {
			return nil, errors.New("invalid command field")
		}
		var value json.RawMessage
		if err := decoder.Decode(&value); err != nil {
			return nil, err
		}
		if key == "type" || (hydration && key == "sessionId") {
			if _, exists := fields[key]; exists {
				return nil, errors.New("duplicate command field")
			}
			fields[key] = value
		}
	}
	if _, err := decoder.Token(); err != nil {
		return nil, err
	}
	var extra any
	if err := decoder.Decode(&extra); err != io.EOF {
		return nil, errors.New("trailing command JSON")
	}
	return fields, nil
}
