//go:build darwin || linux

package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ConsumeEmployeeTransferredPrompts removes the session queue entries already
// copied into the current Boss ticket, including after a failed prior cleanup.
// The caller holds this lease and the employee lifecycle gate throughout, and
// validate must read only and validate the complete Boss state, ticket, task
// ownership and permission to restore an archived shell. A failed or uncertain
// cleanup must be reconciled before prompt delivery. This does not launch a
// provider or consume the ticket's pending prompts.
func (l *PromptAuthorityLease) ConsumeEmployeeTransferredPrompts(ctx context.Context, db *sql.DB, live *storage.LiveSessions, session string, generation uint64, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (bool, error) {
	if l == nil || ctx == nil || db == nil || live == nil || validate == nil {
		return false, errors.New("Boss prompt cleanup authority is unavailable")
	}
	id, err := wireuuid.Normalize(session)
	if err != nil {
		return false, err
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return false, err
	}
	var captured transferredPromptSnapshot
	err = queueAttemptTransaction(ctx, conn, func() error {
		var err error
		captured, err = l.transferredPromptsInTransaction(ctx, conn, id, generation, validate)
		return err
	})
	// Return the preflight connection before the live store takes its writer.
	if err = errors.Join(err, conn.Close()); err != nil {
		return false, err
	}
	return live.ConsumeBossTransferredPrompts(ctx, id, captured.ids, func(ctx context.Context, conn *sql.Conn) error {
		current, err := l.transferredPromptsInTransaction(ctx, conn, id, generation, validate)
		if err != nil {
			return err
		}
		if !bytes.Equal(current.employee, captured.employee) {
			return errors.New("Boss employee changed during transferred prompt cleanup")
		}
		return nil
	})
}

// PrepareQueuedLaunch validates the dispatching ticket, assembles its provider
// turn, and consumes the old queue mirrors before returning the turn. The
// caller holds the employee lifecycle gate through provider acceptance and
// resolves the workspace before calling this method.
func (l *PromptAuthorityLease) PrepareQueuedLaunch(ctx context.Context, db *sql.DB, live *storage.LiveSessions, session string, generation uint64, revival bool, adoptedOwner *string, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (prompt, supervisor string, err error) {
	if validate == nil {
		return "", "", errors.New("Boss dispatch authority is unavailable")
	}
	_, err = l.ConsumeEmployeeTransferredPrompts(ctx, db, live, session, generation, func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
		fields, err := continuityObject(employee)
		if err != nil {
			return err
		}
		lifecycle, err := continuityRequired[string](fields, "state")
		if err != nil {
			return err
		}
		if lifecycle != "dispatching" {
			return errors.New("Boss employee is not dispatching")
		}
		prompt, supervisor, err = BuildQueuedLaunchPrompt(employee, revival, adoptedOwner)
		if err != nil {
			return err
		}
		return validate(ctx, conn, state, employee)
	})
	if err != nil {
		return "", "", err
	}
	return prompt, supervisor, nil
}

type transferredPromptSnapshot struct {
	ids      []string
	employee json.RawMessage
}

func (l *PromptAuthorityLease) transferredPromptsInTransaction(ctx context.Context, conn *sql.Conn, id string, generation uint64, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (transferredPromptSnapshot, error) {
	if !l.mu.TryRLock() {
		return transferredPromptSnapshot{}, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return transferredPromptSnapshot{}, errors.New("Boss authority lease is closed")
	}
	if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
		return transferredPromptSnapshot{}, err
	}
	raw, _, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil {
		return transferredPromptSnapshot{}, err
	}
	if len(raw) == 0 {
		return transferredPromptSnapshot{}, errors.New("Boss state is unavailable")
	}
	state, err := continuityObject(raw)
	if err != nil {
		return transferredPromptSnapshot{}, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil || employees == nil {
		return transferredPromptSnapshot{}, errors.New("Boss employee roster is unavailable")
	}
	for _, entry := range employees {
		employee, err := continuityObject(entry)
		if err != nil {
			return transferredPromptSnapshot{}, err
		}
		currentID, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return transferredPromptSnapshot{}, err
		}
		if currentID != id {
			continue
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return transferredPromptSnapshot{}, err
		}
		lifecycle, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return transferredPromptSnapshot{}, err
		}
		cancelled, err := bossBoolDefault(employee, "cancelled")
		if err != nil {
			return transferredPromptSnapshot{}, err
		}
		if expired || cancelled || (lifecycle != "queued" && lifecycle != "dispatching") || !continuityPresent(employee["ticket"]) {
			return transferredPromptSnapshot{}, errors.New("Boss prompt transfer is no longer active")
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return transferredPromptSnapshot{}, err
		}
		currentGeneration, err := continuityRequired[uint64](ticket, "generation")
		if err != nil {
			return transferredPromptSnapshot{}, err
		}
		if currentGeneration != generation {
			return transferredPromptSnapshot{}, errors.New("Boss prompt transfer generation changed")
		}
		entries, err := continuityArray(ticket, "transferredPromptIds")
		if err != nil {
			return transferredPromptSnapshot{}, err
		}
		ids := make([]string, 0, len(entries))
		for _, entry := range entries {
			var rawID string
			if err = json.Unmarshal(entry, &rawID); err != nil {
				return transferredPromptSnapshot{}, err
			}
			value, err := wireuuid.Normalize(rawID)
			if err != nil {
				return transferredPromptSnapshot{}, err
			}
			ids = append(ids, value)
		}
		if err = queueAttemptValidate(ctx, conn, raw, entry, validate); err != nil {
			return transferredPromptSnapshot{}, err
		}
		return transferredPromptSnapshot{ids: ids, employee: entry}, nil
	}
	return transferredPromptSnapshot{}, errors.New("Boss prompt transfer employee is missing")
}
