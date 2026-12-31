//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// CreateCounselChat binds the new session and the independent Counsel
// identity in the same transaction. Never replace a still-owned chat.
func (l *PromptAuthorityLease) CreateCounselChat(ctx context.Context, conn *sql.Conn, project, task, missing string, initial json.RawMessage, write SessionWrite) error {
	return queueAttemptTransaction(ctx, conn, func() error {
		if missing != "" {
			var exists bool
			if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?) OR EXISTS(SELECT 1 FROM session_details WHERE session_id=?)`, missing, missing).Scan(&exists); err != nil {
				return err
			}
			link, err := storage.LoadStableLink(ctx, conn, missing)
			if err != nil {
				return err
			}
			if exists || link != nil {
				return errors.New("Counsel chat still has persisted state or a runtime")
			}
		}
		if err := l.BindCounselInTransaction(ctx, conn, project, task, missing, initial); err != nil {
			return err
		}
		return write(ctx, conn)
	})
}

// BindCounselInTransaction also runs during archive restoration, when the
// current session ID must still match the chat selected before hydration.
func (l *PromptAuthorityLease) BindCounselInTransaction(ctx context.Context, conn *sql.Conn, project, task, previous string, initial json.RawMessage) error {
	raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil {
		return err
	}
	expected := &revision
	if len(raw) == 0 {
		raw = initial
		expected = nil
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
	if err != nil || id != project {
		return errors.New("Counsel project changed")
	}
	counsel, err := counselFields(state)
	if err != nil {
		return err
	}
	old, err := optionalPlanUUID(counsel, "sessionId")
	if err != nil || old != previous {
		return errors.New("the Counsel conversation has changed")
	}
	if err = updateCounselIdentity(state, nil, "open", task); err != nil {
		return err
	}
	if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
		return err
	}
	next, err := json.Marshal(state)
	if err != nil {
		return err
	}
	_, err = l.SaveSnapshotInTransaction(ctx, conn, expected, next)
	return err
}
