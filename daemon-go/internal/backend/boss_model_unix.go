//go:build darwin || linux

package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func (b *StableRuntimeBackend) SetBossModel(ctx context.Context, db *sql.DB, gate *boss.PromptAuthorityGate, broker *resourcebroker.Broker, caller, task, provider, model string, effort *string) error {
	if !storage.StableProviderSupported(provider) {
		return errors.New("unsupported employee provider")
	}
	model, effort, err := providers.EmployeeModel(b.employeeModels(provider), provider, model, effort)
	if err != nil {
		return err
	}
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return err
	}
	defer release()
	snapshot, err := b.Sessions.Get(task)
	if err != nil {
		return err
	}
	var source, mode string
	if json.Unmarshal(snapshot["provider"], &source) != nil || json.Unmarshal(snapshot["runtime_mode"], &mode) != nil {
		return errors.New("employee configuration unavailable")
	}
	if err = storage.ValidateStableProviderMode(provider, mode); err != nil {
		return err
	}
	err = gate.BeginModelChange(ctx, db, caller, task, source, provider, model, effort)
	if err == nil {
		return b.FinishBossModelChange(ctx, db, gate, broker, task)
	}
	expired := errors.Is(err, boss.ErrExpiredModel)
	if !expired && !errors.Is(err, boss.ErrQueuedModel) {
		return err
	}
	lease, err := gate.TryObserve()
	if err != nil {
		return err
	}
	defer lease.Close()
	err = b.Sessions.UpdateBossModel(ctx, task, storage.BossModelSelection{Source: source, Provider: provider, Model: model, Effort: effort, Restart: expired, NewID: runtimeUUID}, func(ctx context.Context, conn *sql.Conn) error {
		if expired {
			change := boss.ModelChange{Source: source, Provider: provider, Model: model}
			if effort != nil {
				change.Effort = *effort
			}
			return lease.ReviveModelInTransaction(ctx, conn, caller, task, providerDisplayNames[provider], change)
		}
		return lease.SetQueuedModelInTransaction(ctx, conn, caller, task, provider, model, effort)
	})
	if err == nil && b.Hub != nil {
		b.Hub.BroadcastTaskStateChanged(nil)
	}
	return err
}

// FinishBossModelChange runs under the task lifecycle lock. Re-read intent
// after acquiring it so a stale scheduler wake cannot stop a replacement.
func (b *StableRuntimeBackend) FinishBossModelChange(ctx context.Context, db *sql.DB, gate *boss.PromptAuthorityGate, broker *resourcebroker.Broker, task string) error {
	change, err := boss.PendingModelChange(ctx, db, task)
	if err != nil || change == nil {
		return err
	}
	if err = b.StopBossProviderRuntime(ctx, task); err != nil {
		return err
	}
	if !change.IdleRetune {
		for _, id := range []string{change.Held, change.Pending} {
			if id != "" {
				if err = broker.CancelPrepared(task, id); err != nil {
					return err
				}
			}
		}
	}
	lease, err := gate.TryObserve()
	if err != nil {
		return err
	}
	defer lease.Close()
	var effort *string
	if change.Effort != "" {
		effort = &change.Effort
	}
	err = b.Sessions.UpdateBossModel(ctx, task, storage.BossModelSelection{Source: change.PreviousProvider(), Provider: change.Provider, Model: change.Model, Effort: effort, Restart: !change.IdleRetune, NewID: runtimeUUID}, func(ctx context.Context, conn *sql.Conn) error {
		return lease.FinishModelChangeInTransaction(ctx, conn, task, providerDisplayNames[change.Provider], *change)
	})
	if err == nil && b.Hub != nil {
		b.Hub.BroadcastTaskStateChanged(nil)
	}
	return err
}
