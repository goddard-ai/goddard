package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"reflect"
)

// CommitResponseRewind replaces the transcript and advances its history
// generation in one transaction, after the old stable route stops.
func (s *LiveSessions) CommitResponseRewind(ctx context.Context, source, candidate map[string]json.RawMessage) error {
	id, err := sessionID(source)
	if err != nil {
		return err
	}
	columns, err := sessionColumnsForSave(candidate)
	if err != nil {
		return err
	}
	generation, err := metadataUint(source, "history_generation")
	if err != nil {
		return err
	}
	if columns.ID != id || columns.HistoryGeneration != generation+1 {
		return ErrSessionWriteConflict
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	matches := reflect.DeepEqual(s.sessions[id], sessionFields(source))
	s.mu.Unlock()
	if !matches {
		return ErrSessionWriteConflict
	}
	publication := sessionFields(candidate)
	if !metadataBool(source, "incognito") {
		prepared, err := PrepareIndexedNewSessionWrite(columns, candidate)
		if err != nil {
			return err
		}
		prepared.columns.allowCreate = false
		conn, err := s.db.Conn(ctx)
		if err != nil {
			return err
		}
		defer conn.Close()
		if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			return err
		}
		defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
		link, err := LoadStableLink(ctx, conn, id)
		if err != nil {
			return err
		}
		if link != nil {
			return errors.New("the provider runtime did not confirm it stopped")
		}
		if err := ensureNoPendingSwitchStop(ctx, conn, id); err != nil {
			return err
		}
		if err := ensureSwitchCanRetireIntents(ctx, conn, id, nil); err != nil {
			return err
		}
		result, err := conn.ExecContext(ctx, `UPDATE sessions SET history_generation=? WHERE id=? AND history_generation=?`, columns.HistoryGeneration, id, generation)
		if err != nil {
			return err
		}
		rows, err := result.RowsAffected()
		if err != nil {
			return err
		}
		if rows != 1 {
			return ErrSessionWriteConflict
		}
		// Reuse the ordinary indexed replacement writer after fencing the
		// old generation. Its baseline now reflects this transaction.
		baseline, err := sessionBaselineInTransaction(ctx, conn, id)
		if err != nil {
			return err
		}
		write := ExistingSessionWrite{baseline: *baseline, prepared: prepared}
		if err := write.Write(ctx, conn); err != nil {
			return err
		}
		// Publish the canonical stored list projection. The next start can
		// hydrate it against the newly committed generation and index.
		publication, err = persistedResponseProjection(ctx, conn, id)
		if err != nil {
			return err
		}
		if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
			return err
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.sessions[id] = cloneSession(publication)
	delete(s.updates, id)
	return nil
}

func persistedResponseProjection(ctx context.Context, conn *sql.Conn, id string) (sessionFields, error) {
	columns, err := querySessionColumns(ctx, conn, id)
	if err != nil {
		return nil, err
	}
	if len(columns) != 1 {
		return nil, ErrSessionWriteConflict
	}
	projected, err := ProjectSession(columns[0])
	if err != nil {
		return nil, err
	}
	raw, err := json.Marshal(projected)
	if err != nil {
		return nil, err
	}
	var result sessionFields
	err = json.Unmarshal(raw, &result)
	return result, err
}
