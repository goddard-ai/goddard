package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"maps"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// TurnCheckpointIdentity fences a capture against rewinds and replaced turns.
type TurnCheckpointIdentity struct {
	TurnID            string `json:"turn_id"`
	HistoryGeneration uint64 `json:"history_generation"`
}

var ErrObsoleteCheckpoint = errors.New("checkpoint belongs to obsolete task history or turn")

// LoadTurnCheckpoint reads a cold task's checkpoint without hydrating its
// message history. A missing session, turn, or checkpoint returns nil.
// Detail validation is limited to the schemas implemented by this port.
func LoadTurnCheckpoint(ctx context.Context, conn *sql.Conn, sessionKey string, turnCount uint64) (json.RawMessage, error) {
	id, err := wireuuid.Normalize(sessionKey)
	if err != nil {
		return nil, err
	}
	var data string
	err = conn.QueryRowContext(ctx, `SELECT d.data FROM session_details d JOIN sessions s ON s.id=d.session_id WHERE s.id=?`, id).Scan(&data)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	fields, err := decodeDetailFields([]byte(data))
	if err != nil {
		return nil, err
	}
	var turns []json.RawMessage
	if err = json.Unmarshal(fields["turns"], &turns); err != nil {
		return nil, err
	}
	for _, raw := range turns {
		turn, valid := decodeSessionTurn(raw)
		if !valid {
			return nil, errors.New("invalid session turn")
		}
		if turn["turn_count"].(uint64) == turnCount {
			if turn["checkpoint"] == nil {
				return nil, nil
			}
			return json.Marshal(turn["checkpoint"])
		}
	}
	return nil, nil
}

// SaveTurnCheckpoint stores a capture without loading messages. It owns its
// immediate transaction; callers must coordinate it with live state and use
// the daemon's exclusive data-directory lock. A nil result means the session
// disappeared. A previously terminal checkpoint wins over a later capture.
// Detail validation remains limited to the schemas implemented by this port.
func SaveTurnCheckpoint(ctx context.Context, conn *sql.Conn, sessionKey string, turnCount uint64, identity TurnCheckpointIdentity, checkpoint json.RawMessage) (json.RawMessage, error) {
	return saveTurnCheckpoint(ctx, conn, sessionKey, turnCount, identity, checkpoint, nil)
}

func saveTurnCheckpoint(ctx context.Context, conn *sql.Conn, sessionKey string, turnCount uint64, identity TurnCheckpointIdentity, checkpoint json.RawMessage, publish func() error) (json.RawMessage, error) {
	id, err := wireuuid.Normalize(sessionKey)
	if err != nil {
		return nil, err
	}
	turnID, err := wireuuid.Normalize(identity.TurnID)
	if err != nil {
		return nil, err
	}
	decoded, ok := decodeCheckpoint(checkpoint)
	if !ok {
		return nil, errors.New("invalid checkpoint")
	}
	if decoded["turn_count"].(uint64) != turnCount {
		return nil, errors.New("checkpoint turn count does not match its storage key")
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return nil, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	var data string
	err = conn.QueryRowContext(ctx, `SELECT d.data FROM session_details d JOIN sessions s ON s.id=d.session_id WHERE s.id=?`, id).Scan(&data)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	fields, err := decodeDetailFields([]byte(data))
	if err != nil {
		return nil, err
	}
	storedID, err := sessionID(fields)
	if err != nil || storedID != id {
		return nil, errors.New("stored checkpoint session id does not match its row")
	}
	var generation uint64
	if raw, exists := fields["history_generation"]; exists {
		if err = json.Unmarshal(raw, &generation); err != nil {
			return nil, fmt.Errorf("invalid history generation: %w", err)
		}
	}
	if generation != identity.HistoryGeneration {
		return nil, ErrObsoleteCheckpoint
	}
	// Retain original fields and turns so fields not yet modeled by Go survive.
	var original map[string]json.RawMessage
	if err = json.Unmarshal([]byte(data), &original); err != nil {
		return nil, err
	}
	var turns []json.RawMessage
	if err = json.Unmarshal(fields["turns"], &turns); err != nil {
		return nil, err
	}
	var originalTurns []json.RawMessage
	if raw, exists := original["turns"]; exists {
		if err = json.Unmarshal(raw, &originalTurns); err != nil {
			return nil, err
		}
	}
	for i, raw := range turns {
		turn, valid := decodeSessionTurn(raw)
		if !valid {
			return nil, errors.New("invalid session turn")
		}
		if turn["turn_count"].(uint64) != turnCount || turn["id"].(string) != turnID {
			continue
		}
		if existing, ok := turn["checkpoint"].(map[string]any); ok && (existing["status"] == "ready" || existing["status"] == "unavailable") {
			result, err := json.Marshal(existing)
			return result, err
		}
		var target map[string]json.RawMessage
		if err = json.Unmarshal(originalTurns[i], &target); err != nil {
			return nil, err
		}
		canonical, err := json.Marshal(decoded)
		if err != nil {
			return nil, err
		}
		target["checkpoint"] = canonical
		originalTurns[i], err = json.Marshal(target)
		if err != nil {
			return nil, err
		}
		original["turns"], err = json.Marshal(originalTurns)
		if err != nil {
			return nil, err
		}
		updated, err := json.Marshal(original)
		if err != nil {
			return nil, err
		}
		res, err := conn.ExecContext(ctx, `UPDATE session_details SET data=? WHERE session_id=? AND EXISTS (SELECT 1 FROM sessions WHERE id=?)`, string(updated), id, id)
		if err != nil {
			return nil, err
		}
		n, err := res.RowsAffected()
		if err != nil {
			return nil, err
		}
		if n == 0 {
			return nil, nil
		}
		if publish != nil {
			if err := publish(); err != nil {
				return nil, err
			}
		}
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			return nil, err
		}
		return canonical, nil
	}
	return nil, ErrObsoleteCheckpoint
}

// WorkspaceCheckpointTarget resolves the persisted turn and its generation
// without hydrating the task. Terminal checkpoints deduplicate repeated RPCs.
func (s *LiveSessions) WorkspaceCheckpointTarget(ctx context.Context, session string, count uint64) (TurnCheckpointIdentity, json.RawMessage, error) {
	var identity TurnCheckpointIdentity
	var turns string
	err := s.db.QueryRowContext(ctx, `SELECT s.history_generation, json_extract(d.data, '$.turns')
		FROM sessions s JOIN session_details d ON s.id=d.session_id WHERE s.id=?`, session).
		Scan(&identity.HistoryGeneration, &turns)
	if errors.Is(err, sql.ErrNoRows) {
		return identity, nil, ErrObsoleteCheckpoint
	}
	if err != nil {
		return identity, nil, err
	}
	var rows []struct {
		ID         string          `json:"id"`
		Count      uint64          `json:"turn_count"`
		Checkpoint json.RawMessage `json:"checkpoint"`
	}
	if err := json.Unmarshal([]byte(turns), &rows); err != nil {
		return identity, nil, err
	}
	for _, row := range rows {
		if row.Count == count {
			identity.TurnID, err = wireuuid.Normalize(row.ID)
			if err != nil {
				return identity, nil, err
			}
			var checkpoint struct{ Status string }
			_ = json.Unmarshal(row.Checkpoint, &checkpoint)
			if checkpoint.Status == "ready" || checkpoint.Status == "unavailable" {
				return identity, row.Checkpoint, nil
			}
			return identity, nil, nil
		}
	}
	return identity, nil, ErrObsoleteCheckpoint
}

// SaveWorkspaceTurnCheckpoint fences the ref publication against turn
// replacement and mirrors the winning checkpoint into resident state.
func (s *LiveSessions) SaveWorkspaceTurnCheckpoint(ctx context.Context, session string, count uint64, identity TurnCheckpointIdentity, checkpoint json.RawMessage, publish func() error) (json.RawMessage, error) {
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	saved, err := saveTurnCheckpoint(ctx, conn, session, count, identity, checkpoint, publish)
	if err != nil {
		return nil, err
	}
	if saved == nil {
		return nil, ErrObsoleteCheckpoint
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if live := s.sessions[session]; live != nil && sessionDetailLoaded(live) {
		generation, err := metadataUint(live, "history_generation")
		if err != nil || generation != identity.HistoryGeneration {
			return saved, nil
		}
		var turns []map[string]json.RawMessage
		if json.Unmarshal(live["turns"], &turns) == nil {
			for _, turn := range turns {
				var turnID string
				if json.Unmarshal(turn["id"], &turnID) != nil {
					continue
				}
				normalized, err := wireuuid.Normalize(turnID)
				if err == nil && normalized == identity.TurnID {
					turn["checkpoint"] = saved
					next := maps.Clone(live)
					next["turns"], _ = json.Marshal(turns)
					s.sessions[session] = next
					break
				}
			}
		}
	}
	return saved, nil
}
