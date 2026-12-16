//go:build darwin || linux

package storage

import (
	"context"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// BrokerAgentClaims connects managed ingress provisioning to the owning broker.
func BrokerAgentClaims(broker *resourcebroker.Broker) StableAgentClaims {
	return func(ctx context.Context, client *runtimeipc.Client, epoch uint64, root, task string, session runtimeipc.SessionRef, prepared runtimeipc.AgentProvisioning, reattaching bool) ([]string, error) {
		return runtimeipc.ProvisionReconciledAgentIngress(ctx, client, epoch, root, task, session, prepared, broker, reattaching)
	}
}
