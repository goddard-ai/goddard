package storage

import (
	"context"
	"errors"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableRuntimeManager owns local attachment lifetimes. All task lifecycle
// mutations must eventually route through the same owner; this manager does
// not yet integrate legacy runtimes, admission or desktop event delivery.
type StableRuntimeManager struct {
	mu          sync.Mutex
	live        *LiveSessions
	controllers *runtimeipc.ControllerRegistry
	attachments map[string]*ManagedStableAttachment
}

func NewStableRuntimeManager(live *LiveSessions, controllers *runtimeipc.ControllerRegistry) *StableRuntimeManager {
	return &StableRuntimeManager{live: live, controllers: controllers, attachments: make(map[string]*ManagedStableAttachment)}
}

type ManagedStableAttachment struct {
	mu         sync.Mutex
	manager    *StableRuntimeManager
	taskID     string
	stream     *runtimeipc.Client
	attachment *StableAttachment
	closed     bool
}

// Reattach opens an already-recorded runtime under the shared controller
// epoch. Duplicate local ownership is rejected. It never admits or replaces a
// provider, and failures leave the host and stored link untouched.
func (m *StableRuntimeManager) Reattach(ctx context.Context, taskID, root, credential string, hello runtimeipc.ClientHello) (*ManagedStableAttachment, error) {
	if m == nil || m.live == nil || m.live.db == nil || m.controllers == nil {
		return nil, errors.New("stable runtime manager is not initialized")
	}
	id, err := wireuuid.Normalize(taskID)
	if err != nil {
		return nil, err
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.attachments[id] != nil {
		return nil, errors.New("stable runtime task is already attached")
	}
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	row, err := LoadStableLink(ctx, conn, id)
	_ = conn.Close()
	if err != nil {
		return nil, err
	}
	if row == nil || row.Status != "live" {
		return nil, errors.New("stable runtime link needs reconciliation")
	}
	owner, err := m.controllers.Get(ctx, root, credential, hello)
	if err != nil {
		return nil, err
	}
	namespace, instance := owner.Identity()
	if namespace != row.Namespace || instance != row.RuntimeInstance {
		return nil, errors.New("stable runtime link belongs to another host")
	}
	stream, err := owner.OpenStream(ctx)
	if err != nil {
		return nil, err
	}
	attachment, err := m.live.ReattachStableRuntime(ctx, stream, owner.Grant().Epoch, *row)
	if err != nil {
		_ = stream.Close()
		return nil, err
	}
	handle := &ManagedStableAttachment{manager: m, taskID: id, stream: stream, attachment: attachment}
	m.attachments[id] = handle
	return handle, nil
}

// Poll keeps the task ownership gate through replay, checkpoint and ack.
func (a *ManagedStableAttachment) Poll(ctx context.Context, waitMS, nowSeconds, nowMillis uint64, newID func() (string, error)) (StablePageResult, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed {
		return StablePageResult{}, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return StablePageResult{}, errors.New("stable runtime attachment was replaced")
	}
	return a.attachment.Poll(ctx, waitMS, nowSeconds, nowMillis, newID)
}

// Close detaches only this local stream. It never stops or replaces the host
// session, and an old handle cannot remove a later attachment.
func (a *ManagedStableAttachment) Close() error {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed {
		return nil
	}
	a.closed = true
	a.manager.mu.Lock()
	if a.manager.attachments[a.taskID] == a {
		delete(a.manager.attachments, a.taskID)
	}
	a.manager.mu.Unlock()
	return a.stream.Close()
}
