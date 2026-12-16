package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ConvertTranscript builds a missing transcript index from persisted detail and
// message rows in one immediate transaction. The caller must own the daemon
// data-directory lock. Unsupported legacy shapes fail without modifying data.
func ConvertTranscript(ctx context.Context, db *sql.DB, sessionID string) (bool, error) {
	id, err := wireuuid.Normalize(sessionID)
	if err != nil {
		return false, err
	}
	if db == nil {
		return false, errors.New("transcript database is unavailable")
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return false, err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return false, err
	}
	committed := false
	defer func() {
		if !committed {
			_, _ = conn.ExecContext(context.Background(), "ROLLBACK")
		}
	}()
	var exists int
	err = conn.QueryRowContext(ctx, `SELECT 1 FROM transcript_heads WHERE session_id=?`, id).Scan(&exists)
	if err == nil {
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			return false, err
		}
		committed = true
		return true, nil
	}
	if !errors.Is(err, sql.ErrNoRows) {
		return false, err
	}
	rows, err := loadDetailRowsInTransaction(ctx, conn, id)
	if err != nil {
		return false, err
	}
	if rows == nil {
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			return false, err
		}
		committed = true
		return false, nil
	}
	restored, err := RestoreDetailText(rows)
	if err != nil {
		return false, err
	}
	session, err := decodeDetailFields(restored)
	if err != nil {
		return false, err
	}
	if rows.SpawnGroupRoot == nil {
		delete(session, "spawn_group_root")
	} else {
		root, e := wireuuid.Normalize(*rows.SpawnGroupRoot)
		if e == nil {
			session["spawn_group_root"], _ = json.Marshal(root)
		} else {
			delete(session, "spawn_group_root")
		}
	}
	session["messages"], err = json.Marshal(DecodeStoredMessages(rows.Messages))
	if err != nil {
		return false, err
	}
	index, err := prepareStoredTranscriptIndex(session)
	if err != nil {
		return false, err
	}
	if _, err = index.Write(ctx, conn); err != nil {
		return false, err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return false, err
	}
	committed = true
	return true, nil
}
