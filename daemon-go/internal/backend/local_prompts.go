package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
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

// clientPrompt is the regular authenticated socket path. Scoped requests
// must go through the host receipt and controller checks instead.
func (b *StableRuntimeBackend) clientPrompt(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if agent != "" || request.StableIngress || request.DeferredIngress || b.createAgentTask == nil || b.AgentAskEnabled == nil || !b.AgentAskEnabled() {
		return nil, storage.ErrAgentPromptDenied
	}
	leave, err := b.IdleGate.Enter()
	if err != nil {
		return nil, err
	}
	defer leave()
	sender := ""
	if request.SessionID != nilTask && b.Sessions.HasSession(request.SessionID) {
		sender = request.SessionID
		err = b.createAgentTask.withAuthority(func(lease *boss.PromptAuthorityLease) error {
			return b.Sessions.CheckPromptSender(ctx, sender, lease.AuthorizeLocalParent)
		})
		if err != nil {
			return nil, err
		}
	}
	id, err := runtimeUUID()
	if err != nil {
		return nil, err
	}
	prompt, err := b.Sessions.ResolveClientPrompt(ctx, request.Command, id, sender)
	if err != nil {
		return nil, err
	}
	task := prompt.Target
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return nil, err
	}
	defer release()
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	var owner *storage.ManagedStableAttachment
	if route != nil {
		route.mu.Lock()
		defer route.mu.Unlock()
		b.mu.Lock()
		pump := route.queuePump
		current := b.routes[task] == route && pump != nil && pump.wake != nil && pump.ctx != nil && pump.ctx.Err() == nil && !pump.stopped.Load()
		b.mu.Unlock()
		owner, _ = route.owner.(*storage.ManagedStableAttachment)
		if owner == nil || !current || !route.queueReady || !route.localQueue || route.composer != nil {
			return nil, storage.ErrAgentPromptScheduleUnavailable
		}
	} else if b.localPromptWake == nil || !b.Sessions.LocalPromptIdle(task) {
		return nil, storage.ErrAgentPromptDenied
	}
	var queue []json.RawMessage
	err = b.createAgentTask.withAuthority(func(lease *boss.PromptAuthorityLease) error {
		var writeErr error
		queue, writeErr = b.Sessions.EnqueueClientPrompt(ctx, prompt, owner, uint64(time.Now().Unix()), func(ctx context.Context, conn *sql.Conn) error {
			if sender != "" && sender != task {
				return lease.AuthorizeLocalPrompt(ctx, conn, sender, task)
			}
			return lease.AuthorizeLocalParent(ctx, conn, task)
		})
		return writeErr
	})
	if err != nil {
		return nil, err
	}
	if route != nil {
		if err = b.publishQueueLocked(task, route, queue); err != nil {
			return nil, err
		}
	} else {
		release()
		if err = b.startLocalPrompt(ctx, localPromptWake{task, sender, id}); err != nil {
			return nil, err
		}
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
