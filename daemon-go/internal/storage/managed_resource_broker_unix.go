//go:build darwin || linux

package storage

import (
	"context"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

// ConfigureResourceBroker recovers committed removals before any attachment is
// admitted. The caller must ensure no other manager is serving this database
// and broker. report receives cleanup failures after a successful deletion;
// markers remain durable for the next startup or explicit recovery.
func (m *StableRuntimeManager) ConfigureResourceBroker(ctx context.Context, broker *resourcebroker.Broker, report func(error)) error {
	if m == nil || m.live == nil || m.live.db == nil || broker == nil || report == nil {
		return errors.New("resource broker recovery is unavailable")
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.resourceBroker != nil || len(m.attachments) != 0 {
		return errors.New("resource broker must be configured before attachment")
	}
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	err = DrainRemovedResourceCandidates(ctx, conn, broker.CancelPrepared)
	_ = conn.Close()
	if err != nil {
		return err
	}
	m.resourceBroker = broker
	m.removalCleanup = broker.CancelPrepared
	m.removalCleanupReport = report
	return nil
}
