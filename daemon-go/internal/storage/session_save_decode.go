package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/wirejson"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type SessionSaveTail struct {
	SessionID                          string
	MessagesFrom, TranscriptBlocksFrom uint32
	PrefixSignature                    uint64
}

type SessionSaveInput struct {
	Projects       []Project
	Sessions       []map[string]json.RawMessage
	LiveSessionIDs []string
	Tails          []SessionSaveTail
}

func requiredSaveArray(raw json.RawMessage, name string) ([]json.RawMessage, error) {
	if len(raw) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return nil, errors.New("missing " + name)
	}
	var rows []json.RawMessage
	if json.Unmarshal(raw, &rows) != nil || rows == nil {
		return nil, errors.New("invalid " + name)
	}
	return rows, nil
}

func decodeSaveProject(raw json.RawMessage) (Project, error) {
	fields, err := strictFields(raw, "id", "name", "path", "bookmark", "created_at", "temporary", "starred", "submissions_enabled", "qa_branch", "friend_peer_id", "kind")
	if err != nil {
		return Project{}, err
	}
	var p Project
	for key, dst := range map[string]*string{"id": &p.ID, "name": &p.Name, "path": &p.Path} {
		v := fields[key]
		if len(v) == 0 || bytes.Equal(bytes.TrimSpace(v), []byte("null")) || json.Unmarshal(v, dst) != nil {
			return Project{}, errors.New("invalid project " + key)
		}
	}
	p.ID, err = wireuuid.Normalize(p.ID)
	if err != nil {
		return Project{}, err
	}
	for key, dst := range map[string]*bool{"temporary": &p.Temporary, "starred": &p.Starred, "submissions_enabled": &p.SubmissionsEnabled} {
		if v, ok := fields[key]; ok && (bytes.Equal(bytes.TrimSpace(v), []byte("null")) || json.Unmarshal(v, dst) != nil) {
			return Project{}, errors.New("invalid project " + key)
		}
	}
	if value, ok := fields["created_at"]; ok && (bytes.Equal(bytes.TrimSpace(value), []byte("null")) || json.Unmarshal(value, &p.CreatedAt) != nil) {
		return Project{}, errors.New("invalid project created_at")
	}
	for key, dst := range map[string]**string{"qa_branch": &p.QABranch, "friend_peer_id": &p.FriendPeerID, "kind": &p.Kind} {
		if v := fields[key]; saveNonNull(v) {
			var value string
			if json.Unmarshal(v, &value) != nil {
				return Project{}, errors.New("invalid project " + key)
			}
			*dst = &value
		}
	}
	if value := fields["bookmark"]; saveNonNull(value) {
		var bookmark []int
		if json.Unmarshal(value, &bookmark) != nil || bookmark == nil {
			return Project{}, errors.New("invalid project bookmark")
		}
		p.Bookmark = &bookmark
	}
	if err := validateProjectSave(p); err != nil {
		return Project{}, err
	}
	return p, nil
}

func decodeSaveTail(raw json.RawMessage) (SessionSaveTail, error) {
	fields, err := strictFields(raw, "sessionId", "messagesFrom", "transcriptBlocksFrom", "prefixSignature")
	if err != nil {
		return SessionSaveTail{}, err
	}
	var tail SessionSaveTail
	for key, dst := range map[string]any{"sessionId": &tail.SessionID, "messagesFrom": &tail.MessagesFrom, "transcriptBlocksFrom": &tail.TranscriptBlocksFrom, "prefixSignature": &tail.PrefixSignature} {
		value := fields[key]
		if len(value) == 0 || bytes.Equal(bytes.TrimSpace(value), []byte("null")) || json.Unmarshal(value, dst) != nil {
			return SessionSaveTail{}, errors.New("invalid tail " + key)
		}
	}
	tail.SessionID, err = wireuuid.Normalize(tail.SessionID)
	return tail, err
}

// DecodeSessionSaveInput parses the whole save envelope before mutation. Its
// AgentSession decoding shares the current stored-detail decoder; callers must
// account for that decoder's remaining compatibility limitations.
func DecodeSessionSaveInput(raw json.RawMessage) (*SessionSaveInput, error) {
	if !wirejson.ValidSurrogates(raw) {
		return nil, errors.New("invalid Unicode")
	}
	fields, err := strictFields(raw, "type", "projects", "liveSessionIds", "sessions", "sessionTails")
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil || kind != "saveTaskState" {
		return nil, errors.New("invalid state save command")
	}
	projectRows, err := requiredSaveArray(fields["projects"], "projects")
	if err != nil {
		return nil, err
	}
	sessionRows, err := requiredSaveArray(fields["sessions"], "sessions")
	if err != nil {
		return nil, err
	}
	liveRows, err := requiredSaveArray(fields["liveSessionIds"], "liveSessionIds")
	if err != nil {
		return nil, err
	}
	result := &SessionSaveInput{Projects: make([]Project, 0, len(projectRows)), Sessions: make([]map[string]json.RawMessage, 0, len(sessionRows)), LiveSessionIDs: make([]string, 0, len(liveRows)), Tails: []SessionSaveTail{}}
	for i, row := range projectRows {
		p, err := decodeSaveProject(row)
		if err != nil {
			return nil, fmt.Errorf("project %d: %w", i, err)
		}
		result.Projects = append(result.Projects, p)
	}
	for i, row := range sessionRows {
		s, err := decodeDetailFields(row)
		if err != nil {
			return nil, fmt.Errorf("session %d: %w", i, err)
		}
		// Storage hydration backfills legacy worktree names; serde decoding a
		// client save does not run that migration.
		fields, err := strictFields(row, "workspace")
		if err != nil {
			return nil, fmt.Errorf("session %d: %w", i, err)
		}
		if raw, exists := fields["workspace"]; exists {
			workspace, ok := decodeWorkspaceValue(raw, false)
			if !ok {
				return nil, fmt.Errorf("session %d: invalid workspace", i)
			}
			if workspace["kind"] == "local" {
				delete(s, "workspace")
			} else {
				s["workspace"], _ = json.Marshal(workspace)
			}
		}
		result.Sessions = append(result.Sessions, s)
	}
	for i, row := range liveRows {
		var id string
		if json.Unmarshal(row, &id) != nil {
			return nil, fmt.Errorf("invalid live session %d", i)
		}
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, err
		}
		result.LiveSessionIDs = append(result.LiveSessionIDs, id)
	}
	if value, ok := fields["sessionTails"]; ok {
		rows, err := requiredSaveArray(value, "sessionTails")
		if err != nil {
			return nil, err
		}
		for i, row := range rows {
			tail, err := decodeSaveTail(row)
			if err != nil {
				return nil, fmt.Errorf("tail %d: %w", i, err)
			}
			result.Tails = append(result.Tails, tail)
		}
	}
	return result, nil
}
