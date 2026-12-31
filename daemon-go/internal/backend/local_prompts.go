package backend

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func (b *StableRuntimeBackend) ConfigureLocalPrompts(manager *storage.StableRuntimeManager, owner *storage.DataDirectoryOwner, settings *CandidateSettingsBackend) error {
	gate, err := boss.NewPromptAuthorityGate(owner)
	if err != nil {
		return err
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
				if err := lease.AuthorizeLocalPrompt(ctx, conn, source, target); err != nil {
					return err
				}
				return b.checkLocalPromptTarget(target)
			}, lease.Close, nil
		},
		CheckTarget: b.checkLocalPromptTarget, Schedule: b.ScheduleAgentPrompt, PublishSteer: b.PublishAgentSteer, ReleaseSteer: b.ForgetAgentSteer,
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
