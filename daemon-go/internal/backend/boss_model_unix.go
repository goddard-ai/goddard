//go:build darwin || linux

package backend

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func (b *StableRuntimeBackend) SetQueuedBossModel(ctx context.Context, gate *boss.PromptAuthorityGate, caller, task, provider, model string, effort *string) error {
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
	lease, err := gate.TryObserve()
	if err != nil {
		return err
	}
	defer lease.Close()
	err = b.Sessions.UpdateQueuedBossModel(ctx, task, provider, model, effort, func(ctx context.Context, conn *sql.Conn) error {
		return lease.SetQueuedModelInTransaction(ctx, conn, caller, task, provider, model, effort)
	})
	if err == nil && b.Hub != nil {
		b.Hub.BroadcastTaskStateChanged(nil)
	}
	return err
}
