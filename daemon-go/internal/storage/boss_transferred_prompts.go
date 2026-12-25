package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ConsumeBossTransferredPrompts removes queue mirrors already copied into a
// Boss ticket and restores an archived shell. The caller holds the target
// lifecycle gate and Boss authority through commit; authorize must read only,
// verify the complete current Boss state, exact ticket generation and transfer
// IDs, and authorize restoring an archived task. It runs inside the same
// FULL-synchronous transaction as the session write. This does not deliver a
// prompt or publish a queue event. An error requires reconciliation before
// dispatch; the caller must not assume cleanup committed.
func (s *LiveSessions) ConsumeBossTransferredPrompts(ctx context.Context, task string, transferred []string, authorize func(context.Context, *sql.Conn) error) (bool, error) {
	if s == nil || ctx == nil || authorize == nil {
		return false, errors.New("Boss prompt cleanup authority is unavailable")
	}
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return false, err
	}
	ids := make(map[string]struct{}, len(transferred))
	for _, value := range transferred {
		normalized, err := wireuuid.Normalize(value)
		if err != nil {
			return false, err
		}
		ids[normalized] = struct{}{}
	}
	snapshot, columns, err := s.BeginSessionUpdate(ctx, id)
	if err != nil {
		return false, err
	}
	if !sessionDetailLoaded(snapshot) || !columns.BossManaged || metadataBool(snapshot, "incognito") {
		return false, errors.New("Boss task cleanup requires a persistent managed session")
	}
	queue, err := savedQueue(snapshot)
	if err != nil {
		return false, err
	}
	retained := make([]json.RawMessage, 0, len(queue))
	removed := false
	for _, entry := range queue {
		if _, found := ids[entry.id]; found {
			removed = true
			continue
		}
		retained = append(retained, entry.raw)
	}
	archived := columns.ArchivedAt != nil
	if !archived && !removed && len(ids) == 0 {
		return false, nil
	}
	candidate := cloneSession(snapshot)
	if len(retained) == 0 {
		delete(candidate, "queued_messages")
	} else {
		candidate["queued_messages"], err = json.Marshal(retained)
		if err != nil {
			return false, err
		}
	}
	if archived {
		delete(candidate, "archived_at")
		columns.ArchivedAt = nil
	}
	err = s.applySessionChanges(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: columns}}, nil, func(ctx context.Context, conn *sql.Conn) error {
		var synchronous int
		if err := conn.QueryRowContext(ctx, `PRAGMA synchronous`).Scan(&synchronous); err != nil {
			return err
		}
		if synchronous < 2 {
			return errors.New("Boss prompt cleanup requires FULL synchronous durability")
		}
		var before, after, schema, afterSchema int64
		if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&before, &schema); err != nil {
			return err
		}
		if err := authorize(ctx, conn); err != nil {
			return err
		}
		if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&after, &afterSchema); err != nil || before != after || schema != afterSchema {
			return errors.New("Boss prompt cleanup validation changed storage")
		}
		return nil
	})
	if err != nil {
		return false, err
	}
	return archived || removed, nil
}
