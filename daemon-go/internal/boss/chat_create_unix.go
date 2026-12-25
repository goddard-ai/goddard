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
func (l *PromptAuthorityLease) CreateChat(ctx context.Context, conn *sql.Conn, project, task string, initial json.RawMessage, shell SessionWrite) error {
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
		if id != project || continuityPresent(state["sessionId"]) {
			return errors.New("Boss chat identity changed before creation")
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
