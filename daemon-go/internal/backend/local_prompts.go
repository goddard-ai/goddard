package backend

import (
	"context"
	"database/sql"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type localPromptWake struct{ target, source, message string }

func (b *StableRuntimeBackend) ConfigureLocalPrompts(manager *storage.StableRuntimeManager, owner *storage.DataDirectoryOwner, settings *CandidateSettingsBackend) error {
	gate, err := boss.NewPromptAuthorityGate(owner)
	if err != nil {
		return err
	}
	if b.Start != nil && b.ResolveForkBinary != nil {
		b.createAgentTask = &agentTaskCreator{gate, settings}
		b.localPromptWake = make(chan localPromptWake, 32)
	}
	return manager.ConfigureExperimentalAgentPromptIngress(&storage.ExperimentalAgentPromptIngressConfig{
		Settings: storage.LiveAgentPromptSettings{Mu: &settings.mu, Read: settings.Read},
		AcquireAuthority: func(context.Context) (storage.AgentPromptAuthorizer, func(), error) {
			lease, err := gate.TryObserve()
			if errors.Is(err, boss.ErrPromptAuthorityBusy) {
				return nil, nil, storage.ErrAgentPromptAuthorityBusy
			}
			if err != nil {
				return nil, nil, err
			}
			return func(ctx context.Context, conn *sql.Conn, source, target string, _ runtimeipc.ForwardedRequest) error {
				if target == "" {
					return lease.AuthorizeLocalParent(ctx, conn, source)
				}
				if err := lease.AuthorizeLocalPrompt(ctx, conn, source, target); err != nil {
					return err
				}
				return b.checkLocalPromptTarget(target)
			}, lease.Close, nil
		},
		CheckTarget: b.checkLocalPromptTarget, Schedule: b.scheduleLocalPrompt, PublishSteer: b.PublishAgentSteer, ReleaseSteer: b.ForgetAgentSteer,
	})
}

// Never wait for a route while holding its host controller.
func (b *StableRuntimeBackend) checkLocalPromptTarget(target string) error {
	if !b.mu.TryLock() {
		return storage.ErrAgentPromptAuthorityBusy
	}
	route := b.routes[target]
	b.mu.Unlock()
	if route == nil {
		if b.localPromptWake != nil && b.Sessions.LocalPromptIdle(target) {
			return nil
		}
		return storage.ErrAgentPromptDenied
	}
	if !route.mu.TryLock() {
		return storage.ErrAgentPromptAuthorityBusy
	}
	defer route.mu.Unlock()
	if !route.queueReady || !(route.localQueue || b.ExperimentalAgentQueueDrain) {
		return storage.ErrAgentPromptDenied
	}
	return nil
}

// Receipt replay retries scheduling until the pump publishes the queue.
// Never start a provider from the ingress controller's SQLite reservation.
func (b *StableRuntimeBackend) scheduleLocalPrompt(task, source, requestID string) error {
	err := b.ScheduleAgentPrompt(task)
	if errors.Is(err, storage.ErrAgentPromptScheduleUnavailable) && b.localPromptWake != nil {
		b.mu.Lock()
		missing := b.routes[task] == nil
		b.mu.Unlock()
		if missing {
			select {
			case b.localPromptWake <- localPromptWake{task, source, requestID}:
			default:
			}
		}
	}
	return err
}

// StartLocalPromptWorker serializes provider starts. Duplicate wakes are
// harmless because the worker checks the active route and durable queue.
func (b *StableRuntimeBackend) StartLocalPromptWorker(parent context.Context, report func(error)) func() {
	if b.localPromptWake == nil {
		return func() {}
	}
	ctx, cancel := context.WithCancel(parent)
	done := make(chan struct{})
	go func() {
		defer close(done)
		for {
			select {
			case <-ctx.Done():
				return
			case wake := <-b.localPromptWake:
				if err := b.startLocalPrompt(ctx, wake); err != nil && ctx.Err() == nil {
					report(err)
					select {
					case <-ctx.Done():
						return
					case <-time.After(time.Second):
					}
				}
			}
		}
	}()
	return func() { cancel(); <-done }
}

func (b *StableRuntimeBackend) startLocalPrompt(ctx context.Context, wake localPromptWake) error {
	task := wake.target
	leave, err := b.IdleGate.Enter()
	if err != nil {
		return err
	}
	defer leave()
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return err
	}
	defer release()
	b.mu.Lock()
	active := b.routes[task] != nil
	b.mu.Unlock()
	if active || !b.Sessions.LocalPromptIdle(task) {
		return nil
	}
	row, columns, err := b.Sessions.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if columns.ArchivedAt != nil || columns.BossManaged || columns.Status != "idle" || columns.FriendPeerID != nil {
		return nil
	}
	if !storage.HasLocalPrompt(row, wake.source, wake.message) {
		return nil
	}
	binary, err := b.ResolveForkBinary(ctx, columns.Provider)
	if err != nil {
		return err
	}
	return b.startSavedRuntime(ctx, task, row, columns, binary, false)
}
