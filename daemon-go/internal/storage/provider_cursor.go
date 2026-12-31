package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// decodeProviderCursor validates the tagged provider cursor stored in a
// session. It returns the canonical wire representation, including aliases.
func decodeProviderCursor(raw []byte) (map[string]any, bool) {
	tag, err := strictFields(raw, "provider")
	if err != nil {
		return nil, false
	}
	var provider string
	if json.Unmarshal(tag["provider"], &provider) != nil {
		return nil, false
	}
	canonical, ok := canonicalProvider(provider)
	if !ok {
		return nil, false
	}
	var idField, optional string
	switch canonical {
	case "antigravity":
		idField = "conversationId"
	case "amp":
		idField, optional = "threadId", "forkContext"
	case "codex":
		idField = "threadId"
	case "claude":
		idField, optional = "sessionId", "resumeAt"
	case "cursor":
		idField, optional = "sessionId", "forkContext"
	case "openCode":
		idField, optional = "sessionId", "directory"
	case "muse":
		idField, optional = "sessionId", "viewCursor"
	case "ohMyPi", "pi":
		idField, optional = "sessionId", "sessionFile"
	default:
		idField = "sessionId"
	}
	specs := []fieldSpec{{"provider", "string", false}, {idField, "string", false}}
	if optional != "" {
		specs = append(specs, fieldSpec{optional, "string", true})
	}
	value, ok := decodeObject(raw, specs...)
	if !ok {
		return nil, false
	}
	value["provider"] = canonical
	return value, true
}

// LaunchCursor validates the original tagged cursor before dropping a
// previous provider's resume state. Old saves can retain that state across
// a provider switch. Never pass it to the new provider or rewrite history.
func LaunchCursor(provider string, raw json.RawMessage) (json.RawMessage, error) {
	if !saveNonNull(raw) {
		return nil, nil
	}
	cursor, ok := decodeProviderCursor(raw)
	if !ok {
		return nil, errors.New("daemon received an invalid provider cursor")
	}
	if cursor["provider"] != provider {
		return nil, nil
	}
	return json.Marshal(cursor)
}

func decodeSuspendedProvider(raw []byte) (map[string]any, bool) {
	fields, err := strictFields(raw, "provider", "cursor", "boundary")
	if err != nil {
		return nil, false
	}
	var provider string
	if json.Unmarshal(fields["provider"], &provider) != nil {
		return nil, false
	}
	provider, ok := canonicalProvider(provider)
	if !ok {
		return nil, false
	}
	cursor, ok := decodeProviderCursor(fields["cursor"])
	if !ok {
		return nil, false
	}
	boundary, ok := decodeObject(fields["boundary"], fieldSpec{"messages", "uint", false}, fieldSpec{"blocks", "uint", false})
	if !ok {
		return nil, false
	}
	return map[string]any{"provider": provider, "cursor": cursor, "boundary": boundary}, true
}

// normalizeProviderCursors enforces the cursor portion of the AgentSession
// schema. Other session fields still require their own validation.
func normalizeProviderCursors(detail map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	result := make(map[string]json.RawMessage, len(detail))
	for key, value := range detail {
		result[key] = value
	}
	if raw, ok := detail["provider_cursor"]; ok && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		cursor, ok := decodeProviderCursor(raw)
		if !ok {
			return nil, errors.New("invalid provider cursor")
		}
		result["provider_cursor"], _ = json.Marshal(cursor)
	}
	if raw, ok := detail["suspended_provider_sessions"]; ok {
		values, ok := decodeArray(string(raw), decodeSuspendedProvider)
		if !ok {
			return nil, errors.New("invalid suspended provider sessions")
		}
		if len(values) == 0 {
			delete(result, "suspended_provider_sessions")
		} else {
			result["suspended_provider_sessions"], _ = json.Marshal(values)
		}
	}
	return result, nil
}

// ImportedProviderIDs reads only resident cursors. Opening the native session
// picker must not hydrate every stored transcript.
func (s *LiveSessions) ImportedProviderIDs(provider string) map[string]bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	ids := map[string]bool{}
	for _, row := range s.sessions {
		var cursor struct{ Provider, SessionID, ThreadID, ConversationID string }
		if json.Unmarshal(row["provider_cursor"], &cursor) != nil || cursor.Provider != provider {
			continue
		}
		switch provider {
		case "amp", "codex":
			ids[cursor.ThreadID] = true
		case "antigravity":
			ids[cursor.ConversationID] = true
		default:
			ids[cursor.SessionID] = true
		}
	}
	return ids
}

func nativeIDField(provider string) string {
	if provider == "antigravity" {
		return "conversationId"
	}
	return "sessionId"
}

func validACPSessionID(id string) bool {
	return strings.TrimSpace(id) != "" && !strings.ContainsRune(id, 0)
}

// A resumed session keeps its rewind checkpoint. Never rebind a saved
// task to an unexpected native session.
func activateNativeCursor(provider string, session map[string]json.RawMessage, effective json.RawMessage) error {
	var config struct {
		Options struct {
			NativeSessionID string `json:"nativeSessionId"`
		}
	}
	if json.Unmarshal(effective, &config) != nil {
		return errors.New("invalid native session configuration")
	}
	id := config.Options.NativeSessionID
	field := nativeIDField(provider)
	if genericACPProvider(provider) {
		if !validACPSessionID(id) {
			return errors.New("invalid ACP session identity")
		}
	} else if provider == "muse" {
		if id == "" {
			return errors.New("empty Muse session identity")
		}
	} else if provider == "openCode" {
		if !providers.ValidOpenCodeSession(id) {
			return errors.New("invalid OpenCode session")
		}
	} else {
		id, err := wireuuid.Normalize(config.Options.NativeSessionID)
		if err != nil || id != config.Options.NativeSessionID {
			return errors.New("invalid native session identity")
		}
	}
	raw := session["provider_cursor"]
	if saveNonNull(raw) {
		cursor, ok := decodeProviderCursor(raw)
		if !ok {
			return errors.New("invalid saved provider cursor")
		}
		if cursor["provider"] == provider {
			// A new Cursor branch has no native identity until session/new.
			// Keep its seed history until the first turn actually starts.
			if provider == "cursor" && cursor[field] == "" {
				cursor[field] = id
				session["provider_cursor"], _ = json.Marshal(cursor)
				return nil
			}
			if cursor[field] != id {
				return errors.New("native session identity changed")
			}
			return nil
		}
	}
	session["provider_cursor"], _ = json.Marshal(map[string]string{"provider": provider, field: id})
	return nil
}

func recordClaudeCheckpoint(session, turn map[string]json.RawMessage, raw json.RawMessage) error {
	var meta struct{ ClaudeSessionID, ClaudeResumeAt string }
	if json.Unmarshal(raw, &meta) != nil || meta.ClaudeResumeAt == "" {
		return nil
	}
	cursor, ok := decodeProviderCursor(session["provider_cursor"])
	id, err := wireuuid.Normalize(meta.ClaudeResumeAt)
	if !ok || cursor["provider"] != "claude" || cursor["sessionId"] != meta.ClaudeSessionID || err != nil {
		return errors.New("invalid Claude rewind checkpoint")
	}
	cursor["resumeAt"] = id
	session["provider_cursor"], _ = json.Marshal(cursor)
	turn["provider_resume_at"], _ = json.Marshal(id)
	return nil
}

func recordAmpThread(session map[string]json.RawMessage, raw json.RawMessage) error {
	var meta struct{ AmpThreadID string }
	if json.Unmarshal(raw, &meta) != nil || !providers.ValidAmpThread(meta.AmpThreadID) {
		return errors.New("invalid Amp thread identity")
	}
	saved, err := LaunchCursor("amp", session["provider_cursor"])
	if err != nil {
		return err
	}
	if saved != nil {
		cursor, _ := decodeProviderCursor(saved)
		if cursor["threadId"] != meta.AmpThreadID {
			return errors.New("Amp thread identity changed")
		}
		return nil
	}
	session["provider_cursor"], _ = json.Marshal(map[string]string{"provider": "amp", "threadId": meta.AmpThreadID})
	return nil
}

func providerForkContext(provider string, raw json.RawMessage) (map[string]any, string, error) {
	if !saveNonNull(raw) {
		return nil, "", nil
	}
	cursor, ok := decodeProviderCursor(raw)
	if !ok {
		return nil, "", errors.New("invalid provider cursor")
	}
	if cursor["provider"] != provider || cursor["forkContext"] == nil {
		return cursor, "", nil
	}
	context, _ := cursor["forkContext"].(string)
	var messages []json.RawMessage
	if json.Unmarshal([]byte(context), &messages) != nil || messages == nil {
		return nil, "", errors.New("invalid provider fork history")
	}
	return cursor, context, nil
}

func recordPiSession(session map[string]json.RawMessage, provider string, raw json.RawMessage) error {
	var meta struct{ PiSessionID, PiSessionFile string }
	if json.Unmarshal(raw, &meta) != nil || meta.PiSessionID == "" || !filepath.IsAbs(meta.PiSessionFile) || filepath.Ext(meta.PiSessionFile) != ".jsonl" {
		return errors.New("invalid Pi session identity")
	}
	saved, err := LaunchCursor(provider, session["provider_cursor"])
	if err != nil {
		return err
	}
	if saved != nil {
		cursor, _ := decodeProviderCursor(saved)
		if cursor["sessionId"] != meta.PiSessionID || cursor["sessionFile"] != meta.PiSessionFile {
			return errors.New("Pi session identity changed")
		}
		return nil
	}
	session["provider_cursor"], _ = json.Marshal(map[string]string{"provider": provider, "sessionId": meta.PiSessionID, "sessionFile": meta.PiSessionFile})
	return nil
}

func recordMuseCursor(session map[string]json.RawMessage, meta json.RawMessage) error {
	var state struct{ MuseSessionID, MuseViewCursor string }
	if json.Unmarshal(meta, &state) != nil || state.MuseViewCursor == "" {
		return nil
	}
	cursor, ok := decodeProviderCursor(session["provider_cursor"])
	if !ok || cursor["provider"] != "muse" || cursor["sessionId"] != state.MuseSessionID {
		return errors.New("Muse cursor does not belong to this runtime")
	}
	cursor["viewCursor"] = state.MuseViewCursor
	session["provider_cursor"], _ = json.Marshal(cursor)
	return nil
}
