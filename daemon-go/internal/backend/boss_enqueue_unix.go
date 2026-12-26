//go:build darwin || linux

package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// EnqueueBossEmployee commits an authorized summon, publishes its shell, and
// wakes dispatch. A nonempty record on error means the enqueue committed but
// live publication needs reconciliation.
func (b *StableRuntimeBackend) EnqueueBossEmployee(
	ctx context.Context, db *sql.DB, gate *boss.PromptAuthorityGate, wake func(),
	coordinator string, employee, ticket json.RawMessage, newOutcome *boss.NewSummonOutcome, columns storage.SessionColumns, shell map[string]json.RawMessage,
	validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error,
) (json.RawMessage, error) {
	if b == nil || b.Sessions == nil || ctx == nil || db == nil || gate == nil || wake == nil || !columns.BossManaged || validate == nil {
		return nil, errors.New("Boss summon lifecycle is unavailable")
	}
	var record struct{ SessionID string }
	if err := json.Unmarshal(employee, &record); err != nil {
		return nil, err
	}
	task, err := wireuuid.Normalize(record.SessionID)
	if err != nil || task != columns.ID {
		return nil, errors.New("Boss summon identity differs from its task shell")
	}
	prepared, err := storage.PrepareIndexedNewSessionWrite(columns, shell)
	if err != nil {
		return nil, err
	}
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return nil, err
	}
	defer release()
	if live, err := b.Sessions.Get(task); err != nil || live != nil {
		return nil, errors.Join(errors.New("Boss summon task already exists or is unavailable"), err)
	}
	if removed, err := b.Sessions.SessionRemoved(task); err != nil || removed {
		return nil, errors.Join(storage.ErrSessionRemoved, err)
	}
	lease, err := gate.TryObserve()
	if err != nil {
		return nil, err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	accepted, err := lease.EnqueueEmployee(ctx, conn, employee, ticket, newOutcome, prepared.Write, func(ctx context.Context, conn *sql.Conn, state, record json.RawMessage) error {
		if coordinator != "" {
			if err := lease.EnsureCoordinatorInTransaction(ctx, conn, coordinator); err != nil {
				return err
			}
		}
		return validate(ctx, conn, state, record)
	})
	closeErr := conn.Close()
	if err != nil {
		return nil, errors.Join(err, closeErr)
	}
	if err = b.Sessions.PublishBossSession(context.WithoutCancel(ctx), task); err != nil {
		lease.Close()
		wake()
		return accepted, fmt.Errorf("Boss summon committed, but task publication requires reconciliation: %w", errors.Join(err, closeErr))
	}
	if b.Hub != nil {
		b.Hub.BroadcastTaskStateChanged(nil)
	}
	lease.Close()
	wake()
	return accepted, closeErr
}
