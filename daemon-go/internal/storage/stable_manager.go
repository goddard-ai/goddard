package storage

import (
	"context"
	"encoding/json"
	"errors"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableRuntimeManager owns local attachment lifetimes. All task lifecycle
// mutations must eventually route through the same owner; this manager does
// not yet integrate legacy runtimes or desktop event delivery.
type StableRuntimeManager struct {
	mu          sync.Mutex
	live        *LiveSessions
	controllers *runtimeipc.ControllerRegistry
	attachments map[string]*ManagedStableAttachment
}

func NewStableRuntimeManager(live *LiveSessions, controllers *runtimeipc.ControllerRegistry) *StableRuntimeManager {
	return &StableRuntimeManager{live: live, controllers: controllers, attachments: make(map[string]*ManagedStableAttachment)}
}

type stableCommandOwner interface {
	Execute(context.Context, string, *runtimeipc.SessionRef, json.RawMessage) (runtimeipc.CommandReceipt, error)
}

type ManagedStableAttachment struct {
	mu              sync.Mutex
	manager         *StableRuntimeManager
	taskID          string
	stream          *runtimeipc.Client
	attachment      *StableAttachment
	owner           stableCommandOwner
	appliedOptions  *StableSessionOptions
	optionsSequence uint64
	submissions     map[string]struct{}
	closed          bool
	waiters         map[*StableEventWaiter]struct{}
}

// Reattach opens an already-recorded runtime under the shared controller
// epoch. Duplicate local ownership is rejected. It never admits or replaces a
// provider. It also refreshes uncertain submission receipts without resending.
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
	return m.reattachLocked(ctx, id, root, credential, hello, nil)
}

func (m *StableRuntimeManager) reattachLocked(ctx context.Context, id, root, credential string, hello runtimeipc.ClientHello, opts *StableAdmissionOptions) (*ManagedStableAttachment, error) {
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
	attachment, err := m.live.reattachStableRuntime(ctx, stream, owner.Grant().Epoch, *row, true, opts)
	if err != nil {
		_ = stream.Close()
		return nil, err
	}
	if err = m.reconcileStableIntents(ctx, stream, *row); err != nil {
		_ = stream.Close()
		return nil, err
	}
	handle := &ManagedStableAttachment{manager: m, taskID: id, stream: stream, attachment: attachment, owner: owner}
	if opts != nil && attachment.initialConfigurationConfirmed {
		initial := cloneStableSessionOptions(StableSessionOptions{Provider: opts.Provider, Mode: opts.Mode, Model: opts.Model, ReasoningEffort: opts.ReasoningEffort})
		handle.appliedOptions = &initial
	}
	m.attachments[id] = handle
	return handle, nil
}

// StartOrReattach selects the durable link under the manager gate. Existing
// providers are reconciled and policy-checked; they are never admitted again.
func (m *StableRuntimeManager) StartOrReattach(ctx context.Context, taskID, attemptID, root, credential string, hello runtimeipc.ClientHello, opts StableAdmissionOptions, now uint64) (*ManagedStableAttachment, bool, error) {
	if m == nil || m.live == nil || m.live.db == nil || m.controllers == nil {
		return nil, false, errors.New("stable runtime manager is not initialized")
	}
	id, err := wireuuid.Normalize(taskID)
	if err != nil {
		return nil, false, err
	}
	attempt, err := wireuuid.Normalize(attemptID)
	if err != nil {
		return nil, false, err
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.attachments[id] != nil {
		return nil, false, errors.New("stable runtime task is already attached")
	}
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return nil, false, err
	}
	row, err := LoadStableLink(ctx, conn, id)
	_ = conn.Close()
	if err != nil {
		return nil, false, err
	}
	if row == nil {
		owner, err := m.admitLocked(ctx, id, attempt, root, credential, hello, opts, now)
		return owner, false, err
	}
	owner, err := m.reattachLocked(ctx, id, root, credential, hello, &opts)
	return owner, true, err
}

// Poll keeps the task ownership gate through replay, checkpoint and ack.
func (a *ManagedStableAttachment) Poll(ctx context.Context, waitMS, nowSeconds, nowMillis uint64, newID func() (string, error)) (StablePageResult, error) {
	return a.PollAndNotify(ctx, waitMS, nowSeconds, nowMillis, newID, nil, nil)
}

// PollAndNotify invokes notify after committing a page and before acknowledging
// it, under the task ownership gate. The callback must not reenter the owner.
func (a *ManagedStableAttachment) PollAndNotify(ctx context.Context, waitMS, nowSeconds, nowMillis uint64, newID func() (string, error), notify func([]StableDriverEvent), wantsSnapshot func() bool) (StablePageResult, error) {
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
	if err := a.releaseHeld(ctx, newID); err != nil {
		return StablePageResult{}, err
	}
	result, err := a.attachment.poll(ctx, waitMS, nowSeconds, nowMillis, newID, notify, wantsSnapshot, func(ctx context.Context, openings []json.RawMessage) (map[string]bool, error) {
		return a.resolveReadonlyApprovals(ctx, openings, newID)
	})
	if err != nil || result.AckErr != nil {
		return result, err
	}
	if err = a.releaseHeld(ctx, newID); err != nil {
		return result, err
	}
	return result, nil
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
	for waiter := range a.waiters {
		waiter.cancel()
	}
	a.manager.mu.Lock()
	if a.manager.attachments[a.taskID] == a {
		delete(a.manager.attachments, a.taskID)
	}
	a.manager.mu.Unlock()
	return a.stream.Close()
}

// releaseHeld checks the persisted owner under the same write gate used by
// checkpoints. An unconfirmed command stops this attachment for reconciliation.
// The caller holds the managed task gate throughout.
func (a *ManagedStableAttachment) releaseHeld(ctx context.Context, newID func() (string, error)) error {
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped || !attachment.gate.releaseReady() {
		return nil
	}
	if a.owner == nil || newID == nil {
		attachment.stopped = true
		return errors.New("runtime dispatch release is not initialized")
	}
	id, err := newID()
	if err != nil {
		attachment.stopped = true
		return err
	}
	attachment.live.writeMu.Lock()
	defer attachment.live.writeMu.Unlock()
	conn, err := attachment.live.db.Conn(ctx)
	if err != nil {
		attachment.stopped = true
		return err
	}
	stored, err := LoadStableLink(ctx, conn, attachment.row.SessionID)
	_ = conn.Close()
	if err != nil {
		attachment.stopped = true
		return err
	}
	if stored == nil || *stored != attachment.row {
		attachment.stopped = true
		return errors.New("stable runtime attachment owner changed")
	}
	session := &runtimeipc.SessionRef{SessionID: attachment.row.RuntimeSessionID, Generation: attachment.row.Generation}
	receipt, err := a.owner.Execute(ctx, id, session, json.RawMessage(`{"op":"permitDispatch"}`))
	if err != nil {
		attachment.stopped = true
		return err
	}
	var outcome struct {
		State   string `json:"state"`
		Outcome struct {
			Kind string `json:"kind"`
		} `json:"outcome"`
	}
	if json.Unmarshal(receipt.Disposition, &outcome) != nil || outcome.State != "terminal" || outcome.Outcome.Kind != "completed" {
		attachment.stopped = true
		return errors.New("runtime dispatch release outcome requires reconciliation")
	}
	attachment.gate.releasePending = false
	return nil
}

// CancelTurn asks the current host to cancel a specific runtime turn. The
// caller supplies a unique command identity and must retain it if the result
// requires reconciliation. A rejected cancellation clears only this owner's
// hold; an accepted or uncertain outcome waits for the turn's terminal event.
// This does not yet implement the product's Stop event or queued prompts.
func (a *ManagedStableAttachment) CancelTurn(ctx context.Context, turnID, commandID string) (runtimeipc.CommandReceipt, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	receipt, _, err := a.cancelTurnLocked(ctx, turnID, commandID)
	return receipt, err
}

// cancelTurnLocked reports whether the host was contacted so Stop can still
// record the interruption after an ambiguous transport failure.
func (a *ManagedStableAttachment) cancelTurnLocked(ctx context.Context, turnID, commandID string) (runtimeipc.CommandReceipt, bool, error) {
	var empty runtimeipc.CommandReceipt
	turn, err := wireuuid.Normalize(turnID)
	if err != nil {
		return empty, false, err
	}
	command, err := wireuuid.Normalize(commandID)
	if err != nil {
		return empty, false, err
	}
	if a.closed || a.manager == nil || a.attachment == nil || a.owner == nil {
		return empty, false, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return empty, false, errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped || attachment.gate.terminated {
		return empty, false, errors.New("stable runtime attachment is stopped")
	}
	if _, exists := attachment.gate.cancelling[turn]; exists {
		return empty, false, errors.New("runtime turn cancellation is already pending")
	}
	attachment.live.writeMu.Lock()
	defer attachment.live.writeMu.Unlock()
	conn, err := attachment.live.db.Conn(ctx)
	if err != nil {
		attachment.stopped = true
		return empty, false, err
	}
	stored, err := LoadStableLink(ctx, conn, attachment.row.SessionID)
	_ = conn.Close()
	if err != nil {
		attachment.stopped = true
		return empty, false, err
	}
	if stored == nil || *stored != attachment.row {
		attachment.stopped = true
		return empty, false, errors.New("stable runtime attachment owner changed")
	}
	if attachment.gate.cancelling == nil {
		attachment.gate.cancelling = make(map[string]struct{})
	}
	attachment.gate.cancelling[turn] = struct{}{}
	if attachment.gate.active == turn {
		attachment.gate.active = ""
	}
	action, _ := json.Marshal(map[string]string{"op": "cancelTurn", "turnId": turn})
	session := &runtimeipc.SessionRef{SessionID: attachment.row.RuntimeSessionID, Generation: attachment.row.Generation}
	receipt, err := a.owner.Execute(ctx, command, session, action)
	if err != nil {
		attachment.stopped = true
		return empty, true, err
	}
	fields, parseErr := strictFields(receipt.Disposition, "state")
	state := jsonString(fields["state"])
	if parseErr != nil || !oneOf(state, "recorded", "dispatchPending", "dispatchAttempted", "providerAccepted", "rejected", "terminal", "uncertain") {
		attachment.stopped = true
		return empty, true, errors.New("invalid runtime cancel receipt")
	}
	if state == "rejected" {
		delete(attachment.gate.cancelling, turn)
	}
	return receipt, true, nil
}
