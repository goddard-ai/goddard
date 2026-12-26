package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type newMessage struct {
	ID               string          `json:"id"`
	TurnID           *string         `json:"turn_id"`
	Role             string          `json:"role"`
	Content          string          `json:"content"`
	DisplayContent   *string         `json:"display_content"`
	Attachments      json.RawMessage `json:"attachments"`
	Atoms            json.RawMessage `json:"atoms"`
	CreatedAt        uint64          `json:"created_at"`
	Streaming        bool            `json:"streaming"`
	SentByTask       *string         `json:"sent_by_task"`
	Hidden           bool            `json:"hidden"`
	Notice           json.RawMessage `json:"notice"`
	ReportTrigger    json.RawMessage `json:"report_trigger"`
	ReferenceContext json.RawMessage `json:"reference_context"`
}

// NewSessionWrite is a detached, insert-only session. Its transcript is stored
// inline. PrepareIndexedNewSessionWrite adds an index to the same transaction;
// the unindexed form remains available for Rust's legacy conversion path.
type NewSessionWrite struct {
	columns        *SessionColumnBatch
	id             string
	detail         string
	messages       []newMessage
	index          *TranscriptIndexBatch
	toolTextFields int
}

// PrepareNewSessionWrite prepares a validated, non-incognito AgentSession for
// initial persistence. columns must be its corresponding validated list
// projection. The caller remains responsible for full AgentSession schema
// validation, blob externalization, eligibility, and in-memory publication.
func PrepareNewSessionWrite(columns SessionColumns, session map[string]json.RawMessage) (*NewSessionWrite, error) {
	fields := cloneSession(session)
	id, err := sessionID(fields)
	if err != nil {
		return nil, err
	}
	normalized, err := wireuuid.Normalize(columns.ID)
	if err != nil || id != normalized {
		return nil, errors.New("session identity mismatch")
	}
	var project string
	if json.Unmarshal(fields["project_id"], &project) != nil {
		return nil, errors.New("invalid session project")
	}
	project, err = wireuuid.Normalize(project)
	if err != nil {
		return nil, err
	}
	normalized, err = wireuuid.Normalize(columns.ProjectID)
	if err != nil || project != normalized {
		return nil, errors.New("session project mismatch")
	}
	var generation uint64
	if raw, exists := fields["history_generation"]; exists {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &generation) != nil {
			return nil, errors.New("invalid history generation")
		}
	}
	if generation != columns.HistoryGeneration {
		return nil, errors.New("session history generation mismatch")
	}
	var incognito bool
	if raw, exists := fields["incognito"]; exists {
		if json.Unmarshal(raw, &incognito) != nil {
			return nil, errors.New("invalid incognito flag")
		}
	}
	if incognito {
		return nil, errors.New("incognito session cannot be persisted")
	}
	var messages []json.RawMessage
	if raw, exists := fields["messages"]; exists {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &messages) != nil {
			return nil, errors.New("invalid messages")
		}
	}
	prepared := &NewSessionWrite{id: id, messages: make([]newMessage, 0, len(messages))}
	seen := map[string]bool{}
	for _, raw := range messages {
		var m newMessage
		if err := json.Unmarshal(raw, &m); err != nil {
			return nil, fmt.Errorf("invalid message: %w", err)
		}
		m.ID, err = wireuuid.Normalize(m.ID)
		if err != nil {
			return nil, fmt.Errorf("invalid message ID: %w", err)
		}
		if seen[m.ID] {
			return nil, errors.New("duplicate message ID")
		}
		seen[m.ID] = true
		if m.Role != "user" && m.Role != "assistant" && m.Role != "system" {
			return nil, errors.New("invalid message role")
		}
		for _, value := range []**string{&m.TurnID, &m.SentByTask} {
			if *value != nil {
				v, e := wireuuid.Normalize(**value)
				if e != nil {
					return nil, e
				}
				*value = &v
			}
		}
		if len(m.Attachments) == 0 {
			m.Attachments = json.RawMessage(`[]`)
		}
		if len(m.Atoms) == 0 {
			m.Atoms = json.RawMessage(`[]`)
		}
		prepared.messages = append(prepared.messages, m)
	}
	delete(fields, "messages")
	encoded, err := json.Marshal(fields)
	if err != nil {
		return nil, err
	}
	prepared.detail = string(encoded)
	prepared.columns, err = PrepareSessionColumnBatch([]SessionColumnWrite{{Columns: columns, DetailLoaded: false}}, true)
	if err != nil {
		return nil, err
	}
	return prepared, nil
}

// PrepareIndexedNewSessionWrite also prepares the transcript index so that
// canonical detail, messages and index are committed in the same transaction.
// The session must be hydrated and its nested JSON values normalized.
func PrepareIndexedNewSessionWrite(columns SessionColumns, session map[string]json.RawMessage) (*NewSessionWrite, error) {
	write, err := PrepareNewSessionWrite(columns, session)
	if err != nil {
		return nil, err
	}
	write.index, err = PrepareSessionTranscriptIndex(session)
	if err != nil {
		return nil, err
	}
	write.detail, write.toolTextFields, err = splitSessionToolText(write.detail, len(write.messages))
	if err != nil {
		return nil, err
	}
	return write, nil
}

func optionalJSON(raw json.RawMessage) any {
	if len(raw) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return nil
	}
	return string(raw)
}

// Write inserts the list row, detail and messages on a caller-owned SQLite
// transaction. Existing or orphaned data is never replaced. The caller must
// roll back on any error and may publish in-memory state only after commit.
func (p *NewSessionWrite) Write(ctx context.Context, conn *sql.Conn) error {
	if p == nil || conn == nil {
		return errors.New("new session write is not initialized")
	}
	var exists bool
	err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1 UNION ALL SELECT 1 FROM session_details WHERE session_id=?1 UNION ALL SELECT 1 FROM messages WHERE session_id=?1 UNION ALL SELECT 1 FROM transcript_heads WHERE session_id=?1 UNION ALL SELECT 1 FROM transcript_entries WHERE session_id=?1 UNION ALL SELECT 1 FROM transcript_payloads WHERE session_id=?1 UNION ALL SELECT 1 FROM transcript_turns WHERE session_id=?1)`, p.id).Scan(&exists)
	if err != nil {
		return err
	}
	if exists {
		return errors.New("session data already exists")
	}
	written, err := p.columns.Write(ctx, conn)
	if err != nil {
		return err
	}
	if len(written) != 1 {
		return errors.New("session column insert was skipped")
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO session_details(session_id,data,tool_text_fields) VALUES(?,?,?)`, p.id, p.detail, p.toolTextFields); err != nil {
		return err
	}
	for i, m := range p.messages {
		_, err = conn.ExecContext(ctx, `INSERT INTO messages(id,session_id,turn_id,position,role,content,display_content,attachments,atoms,created_at,streaming,sent_by_task,hidden,notice,report_trigger,reference_context) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)`, m.ID, p.id, m.TurnID, i, m.Role, m.Content, m.DisplayContent, string(m.Attachments), string(m.Atoms), int64(m.CreatedAt), m.Streaming, m.SentByTask, m.Hidden, optionalJSON(m.Notice), optionalJSON(m.ReportTrigger), optionalJSON(m.ReferenceContext))
		if err != nil {
			return err
		}
	}
	if p.index != nil {
		if _, err = p.index.Write(ctx, conn); err != nil {
			return err
		}
	}
	return nil
}

// CommitResponseFork records the detached transcript only while the source
// turn and its project still match the snapshot used for the native fork.
func (s *LiveSessions) CommitResponseFork(ctx context.Context, source, candidate map[string]json.RawMessage) error {
	sourceID, err := sessionID(source)
	if err != nil {
		return err
	}
	columns, err := sessionColumnsForSave(candidate)
	if err != nil {
		return err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	_, removed := s.removed[columns.ID]
	_, projectRemoved := s.removedProjects[columns.ProjectID]
	matches := reflect.DeepEqual(s.sessions[sourceID], sessionFields(source)) && s.sessions[columns.ID] == nil
	s.mu.Unlock()
	if removed || projectRemoved || !matches {
		return ErrSessionWriteConflict
	}
	publication := sessionFields(candidate)
	if !metadataBool(candidate, "incognito") {
		write, err := PrepareIndexedNewSessionWrite(columns, candidate)
		if err != nil {
			return err
		}
		conn, err := s.db.Conn(ctx)
		if err != nil {
			return err
		}
		defer conn.Close()
		if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			return err
		}
		defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
		if err := write.Write(ctx, conn); err != nil {
			return err
		}
		publication, err = persistedResponseProjection(ctx, conn, columns.ID)
		if err != nil {
			return err
		}
		if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
			return err
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.sessions[columns.ID] = cloneSession(publication)
	s.order = append(s.order, columns.ID)
	return nil
}
