//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// CreateChat links a coordinator to its first chat in the same
// transaction that creates the project and session.
func (l *PromptAuthorityLease) CreateChat(ctx context.Context, conn *sql.Conn, project, task, missingChat string, initial json.RawMessage, shell SessionWrite) error {
	if l == nil || conn == nil || shell == nil {
		return errors.New("Boss chat creation authority is unavailable")
	}
	if !l.mu.TryRLock() {
		return storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return errors.New("Boss authority lease is closed")
	}
	return queueAttemptTransaction(ctx, conn, func() error {
		if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
			return err
		}
		raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		var expected *int64
		if len(raw) == 0 {
			raw = initial
		} else {
			expected = &revision
		}
		state, err := continuityObject(raw)
		if err != nil {
			return err
		}
		identity, err := continuityObject(state["identity"])
		if err != nil {
			return err
		}
		id, err := continuityUUID(identity, "id")
		if err != nil {
			return err
		}
		old, err := optionalPlanUUID(state, "sessionId")
		if err != nil {
			return err
		}
		if id != project || old != missingChat {
			return errors.New("Boss chat identity changed before creation")
		}
		if old != "" {
			if l.journal.pendingOld != "" || l.journal.pendingNew != "" ||
				!l.journal.coordinatorCheckSafe || l.continuity.predecessor != "" ||
				l.continuity.successor != "" || continuityPresent(state["rotation"]) {
				return errors.New("Boss chat rotation requires reconciliation")
			}
			var exists bool
			if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?)
				OR EXISTS(SELECT 1 FROM session_details WHERE session_id=?)`, old, old).Scan(&exists); err != nil {
				return err
			}
			link, err := storage.LoadStableLink(ctx, conn, old)
			if err != nil {
				return err
			}
			if exists || link != nil {
				return errors.New("Boss chat still has persisted state or a runtime")
			}
		}
		state["sessionId"], _ = json.Marshal(task)
		if _, err := incrementEnqueueCounter(state, "revision"); err != nil {
			return err
		}
		wire, err := json.Marshal(state)
		if err != nil {
			return err
		}
		next, err := encodeSnapshot(wire)
		if err != nil {
			return err
		}
		_, err = saveSnapshotUnderTransaction(ctx, conn, expected, next, shell, true)
		return err
	})
}
