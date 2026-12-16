package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// TurnCheckpointIdentity fences a capture against rewinds and replaced turns.
type TurnCheckpointIdentity struct {
	TurnID            string
	HistoryGeneration uint64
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
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			return nil, err
		}
		return canonical, nil
	}
	return nil, ErrObsoleteCheckpoint
}
