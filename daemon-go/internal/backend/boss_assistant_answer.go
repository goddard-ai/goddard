package backend

import (
	"context"
	"database/sql"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// PostBossAssistantAnswer records the reply and emits it to the attached
// desktop stream only after the transcript commit succeeds.
func (b *StableRuntimeBackend) PostBossAssistantAnswer(ctx context.Context, target, report, prompt, answer string, authorize func(context.Context, *sql.Conn) error) error {
	if authorize == nil || b.Sessions == nil || b.Hub == nil {
		return errors.New("Boss Assistant answer delivery is unavailable")
	}
	release, err := b.LockBossTaskLifecycles(ctx, target)
	if err != nil {
		return err
	}
	defer release()
	b.mu.Lock()
	route := b.routes[target]
	b.mu.Unlock()
	var owner *storage.ManagedStableAttachment
	if route != nil {
		route.mu.Lock()
		defer route.mu.Unlock()
		b.mu.Lock()
		current := b.routes[target] == route
		b.mu.Unlock()
		var ok bool
		owner, ok = route.owner.(*storage.ManagedStableAttachment)
		if !current || !ok {
			return errors.New("Boss Assistant answer route changed")
		}
	}
	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	payload, err := b.Sessions.PostBossAssistantAnswer(ctx, target, report, prompt, answer, now, owner, authorize)
	if err == nil && len(payload) != 0 && route != nil {
		b.Hub.Emit(target, route.runtime, transport.DriverEvent{Kind: "transcriptMessage", Payload: payload}, true)
	}
	return err
}
