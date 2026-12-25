//go:build darwin || linux

package storage

import (
	"context"
	"errors"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// EnableFreshResourceOwner starts the watch and owner before a newly admitted
// runtime can service ingress or submit a prompt. Reattached runtimes require
// their existing watch and explicit recovery instead. The caller must also
// reconcile any older task-owned broker reservations and credentials; a fresh
// host generation alone does not prove those are absent.
func (a *ManagedStableAttachment) EnableFreshResourceOwner(ctx context.Context, broker *resourcebroker.Broker, anchor uint32) error {
	owner, err := resourcebroker.NewTurnOwner(a.taskID, broker)
	if err != nil {
		return err
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.resourceRetired || a.manager == nil || a.attachment == nil || !a.freshAdmission || a.ingress != nil || len(a.submissions) != 0 || a.resourceCleanup != nil || a.resourceOwner != nil {
		return errors.New("fresh resource admission is unavailable")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a && a.manager.resourceBroker == broker
	a.manager.mu.Unlock()
	if !current {
		return errors.New("resource owner was replaced")
	}
	a.attachment.mu.Lock()
	row := a.attachment.row
	gate := a.attachment.gate
	stopped := a.attachment.stopped
	a.attachment.mu.Unlock()
	if stopped || row.AppliedSeq != 0 || gate.active != "" || gate.terminated || gate.releasePending || len(gate.inherited) != 0 || len(gate.cancelling) != 0 {
		return errors.New("fresh resource admission requires reconciliation")
	}
	if err = a.bindVerifiedResourceAnchor(ctx, owner, row, anchor); err != nil {
		return err
	}
	conn, err := a.attachment.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	err = WatchStableResourceLifecycle(ctx, conn, row)
	_ = conn.Close()
	if err != nil {
		return err
	}
	a.resourceCleanup, a.resourceCandidateCleanup = broker.CancelScope, broker.CancelPrepared
	if err = a.drainResourceLifecycleLocked(ctx); err != nil {
		a.resourceCleanup, a.resourceCandidateCleanup = nil, nil
		return err
	}
	a.resourceOwner, a.resourceAnchor = owner, anchor
	a.freshAdmission = false
	return nil
}

// BindResourceOwner creates an owner only after lifecycle cleanup has been
// enabled and pre-watch history reconciled. The caller supplies the surviving
// runtime host PID for best-effort unscoped lease anchoring, and must use the
// same broker that supplies both enabled cleanup callbacks. Binding must happen
// before ingress starts so its routing policy cannot change under a request.
func (a *ManagedStableAttachment) BindResourceOwner(ctx context.Context, broker *resourcebroker.Broker, anchor uint32) error {
	owner, err := resourcebroker.NewTurnOwner(a.taskID, broker)
	if err != nil {
		return err
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.resourceRetired || a.manager == nil || a.attachment == nil || a.ingress != nil || a.resourceCleanup == nil || a.resourceCandidateCleanup == nil {
		return errors.New("resource lifecycle is unavailable")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a && a.manager.resourceBroker == broker
	a.manager.mu.Unlock()
	if !current || a.resourceOwner != nil {
		return errors.New("resource owner is unavailable")
	}
	a.attachment.mu.Lock()
	row, stopped := a.attachment.row, a.attachment.stopped || a.attachment.gate.terminated
	a.attachment.mu.Unlock()
	if stopped {
		return errors.New("stable runtime attachment is stopped")
	}
	if err = a.bindVerifiedResourceAnchor(ctx, owner, row, anchor); err != nil {
		return err
	}
	a.resourceOwner, a.resourceAnchor = owner, anchor
	return nil
}

// Caller holds the task gate. A zero anchor disables best-effort anchoring;
// nonzero anchors must be bound to this attachment's live host session.
func (a *ManagedStableAttachment) bindVerifiedResourceAnchor(ctx context.Context, owner *resourcebroker.TurnOwner, row StableLink, pid uint32) error {
	if pid == 0 {
		return nil
	}
	controller, ok := a.owner.(*runtimeipc.SharedController)
	if !ok || controller == nil || a.stream == nil {
		return errors.New("resource anchor runtime is unavailable")
	}
	session := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
	identity, err := runtimeipc.VerifyResourceAnchor(ctx, a.stream, controller.Grant().Epoch, row.RuntimeInstance, session, pid)
	if err != nil {
		return err
	}
	return owner.BindAnchorIdentity(identity)
}

// LeaseResourceOwner returns an owner and candidate-preparation function while
// holding the task gate. The returned release must be called once the broker
// operation and its activity publication finish. This method does not start an
// ingress worker or make an unqualified runtime safe to attach.
func (m *StableRuntimeManager) LeaseResourceOwner(ctx context.Context, taskID, runtimeID string) (*resourcebroker.TurnOwner, uint32, func(context.Context, string) (string, error), func(), error) {
	return m.leaseResourceOwner(ctx, taskID, runtimeID, nil, nil, false)
}

func (m *StableRuntimeManager) leaseResourceOwner(ctx context.Context, taskID, runtimeID string, session *runtimeipc.SessionRef, controller *runtimeipc.SharedController, try bool) (*resourcebroker.TurnOwner, uint32, func(context.Context, string) (string, error), func(), error) {
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return nil, 0, nil, nil, err
	}
	runtime, err := wireuuid.Normalize(runtimeID)
	if err != nil {
		return nil, 0, nil, nil, err
	}
	m.mu.Lock()
	a := m.attachments[task]
	m.mu.Unlock()
	if a == nil {
		if try {
			return nil, 0, nil, nil, errIngressResourceDeferred
		}
		return nil, 0, nil, nil, errors.New("resource owner is unavailable")
	}
	if try {
		if !a.mu.TryLock() {
			return nil, 0, nil, nil, errIngressResourceDeferred
		}
	} else {
		a.mu.Lock()
	}
	fail := func(err error) (*resourcebroker.TurnOwner, uint32, func(context.Context, string) (string, error), func(), error) {
		a.mu.Unlock()
		return nil, 0, nil, nil, err
	}
	if err = ctx.Err(); err != nil {
		return fail(err)
	}
	if a.closed || a.resourceRetired || a.manager != m || a.attachment == nil || a.ingressRuntime != runtime {
		if try {
			return fail(errIngressResourceDeferred)
		}
		return fail(errors.New("resource owner is unavailable"))
	}
	if a.resourceCleanup == nil || a.resourceCandidateCleanup == nil {
		return fail(errors.New("resource cleanup is unavailable"))
	}
	if controller != nil && a.owner != controller {
		return fail(errIngressResourceDeferred)
	}
	m.mu.Lock()
	current := m.attachments[task] == a
	m.mu.Unlock()
	owner, ok := a.resourceOwner.(*resourcebroker.TurnOwner)
	if !current {
		if try {
			return fail(errIngressResourceDeferred)
		}
		return fail(errors.New("resource owner was replaced"))
	}
	if !ok || owner == nil || owner.TaskID() != task {
		return fail(errors.New("resource owner was replaced"))
	}
	if err = a.drainResourceLifecycleLocked(ctx); err != nil {
		return fail(err)
	}
	a.attachment.mu.Lock()
	row, stopped, active := a.attachment.row, a.attachment.stopped || a.attachment.gate.terminated, a.attachment.gate.active
	a.attachment.mu.Unlock()
	if stopped {
		if try {
			return fail(errIngressResourceDeferred)
		}
		return fail(errors.New("stable runtime attachment is stopped"))
	}
	if session != nil && *session != (runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}) {
		return fail(errIngressResourceDeferred)
	}
	conn, err := a.attachment.live.db.Conn(ctx)
	if err != nil {
		return fail(err)
	}
	state, err := LoadStableResourceTurn(ctx, conn, row)
	if err != nil {
		_ = conn.Close()
		return fail(err)
	}
	phase, turn := state.Phase, state.TurnID
	if state.Pending.Sequence != 0 || state.StopCleanupPending {
		_ = conn.Close()
		return fail(errors.New("resource lifecycle requires reconciliation"))
	}
	if try && active != "" && (state.Phase != "open" || state.TurnID != active) {
		_ = conn.Close()
		return fail(errIngressResourceDeferred)
	}
	if state.StopTurnID != "" {
		if phase == "idle" {
			phase, turn = "interrupted", state.StopTurnID
		} else if phase != "interrupted" || turn != state.StopTurnID {
			_ = conn.Close()
			return fail(errors.New("resource stop requires reconciliation"))
		}
	}
	if err = owner.ApplyCommittedState(phase, turn); err != nil {
		_ = conn.Close()
		return fail(err)
	}
	if phase == "terminated" {
		_ = conn.Close()
		return fail(errors.New("resource runtime is terminated"))
	}
	var leaseMu sync.Mutex
	released := false
	var once sync.Once
	release := func() {
		once.Do(func() { leaseMu.Lock(); defer leaseMu.Unlock(); released = true; _ = conn.Close(); a.mu.Unlock() })
	}
	prepare := func(ctx context.Context, id string) (string, error) {
		leaseMu.Lock()
		defer leaseMu.Unlock()
		if released {
			return "", errors.New("resource lease is released")
		}
		if active != "" && (state.Phase != "open" || state.TurnID != active) {
			return "", errors.New("resource turn requires reconciliation")
		}
		return PrepareStableResourceCandidate(ctx, conn, row, id)
	}
	return owner, a.resourceAnchor, prepare, release, nil
}

// AnchorBossDispatchReservation transfers an admitted claim to the verified
// runtime host process before provider submission. The caller owns both the
// employee lifecycle gate and the exact admitted ticket reservation.
func (a *ManagedStableAttachment) AnchorBossDispatchReservation(ctx context.Context, broker *resourcebroker.Broker, root, reservation string) error {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil || a.stream == nil || broker == nil {
		return errors.New("Boss runtime reservation owner is unavailable")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	controller, ok := a.owner.(*runtimeipc.SharedController)
	if !current || !ok {
		return errors.New("Boss runtime reservation owner changed")
	}
	a.attachment.mu.Lock()
	row, stopped := a.attachment.row, a.attachment.stopped
	a.attachment.mu.Unlock()
	if stopped || row.Status != "live" {
		return errors.New("Boss runtime is no longer live")
	}
	conn, err := a.attachment.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	stored, err := LoadStableLink(ctx, conn, a.taskID)
	_ = conn.Close()
	if err != nil {
		return err
	}
	if stored == nil || *stored != row {
		return errors.New("Boss runtime reservation link changed")
	}
	endpoint, err := runtimeipc.ReadEndpoint(root)
	if err != nil {
		return err
	}
	session := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
	anchor, err := runtimeipc.VerifyResourceAnchor(ctx, a.stream, controller.Grant().Epoch, row.RuntimeInstance, session, endpoint.PID)
	if err != nil {
		return err
	}
	return broker.ReanchorClaimVerified(a.taskID, reservation, anchor)
}
