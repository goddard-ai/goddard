package storage

import (
	"context"
	"errors"
	"sort"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// A busy gate is retryable: ingress must not hold the host controller waiting
// for a task which may itself be waiting for that controller.
var errAgentPromptGateBusy = errors.New("agent prompt lifecycle gate is busy")

// withAgentPromptOwners fences attachment replacement, Stop and task removal
// for both tasks, including creation of an attachment for an idle target. The
// host ingress controller gate must be held and the request freshly inspected
// before entry. run may inspect the supplied locked attachments and perform
// the bounded storage transaction, but must not call the manager, attachment
// methods, host, or user callbacks. In particular, it must not wait for a
// runtime operation while holding these gates.
//
// All locks are try-locks: another operation can acquire them in a different
// order without creating a cycle. The caller must retry a busy result after
// releasing the controller gate and re-inspecting the request.
func (m *StableRuntimeManager) withAgentPromptOwners(ctx context.Context, source, target string, run func(*ManagedStableAttachment, *ManagedStableAttachment) error) error {
	return m.withAgentPromptOwnerGates(ctx, source, target, false, run)
}

// Both tasks must already have owners. Their managed locks prevent removal
// and replacement, so the manager-wide lock need not cover the callback.
func (m *StableRuntimeManager) withAgentPromptActiveOwners(ctx context.Context, source, target string, run func(*ManagedStableAttachment, *ManagedStableAttachment) error) error {
	return m.withAgentPromptOwnerGates(ctx, source, target, true, run)
}

func (m *StableRuntimeManager) withAgentPromptOwnerGates(ctx context.Context, source, target string, active bool, run func(*ManagedStableAttachment, *ManagedStableAttachment) error) error {
	if m == nil || m.live == nil || ctx == nil || run == nil {
		return errors.New("agent prompt lifecycle is unavailable")
	}
	for _, id := range []string{source, target} {
		normal, err := wireuuid.Normalize(id)
		if err != nil || normal != id || id == "00000000-0000-0000-0000-000000000000" {
			return errors.New("invalid agent prompt task identity")
		}
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	ids := []string{source}
	if source != target {
		ids = append(ids, target)
		sort.Strings(ids)
	}
	if !m.mu.TryLock() {
		return errAgentPromptGateBusy
	}
	owners := make(map[string]*ManagedStableAttachment, len(ids))
	for _, id := range ids {
		owners[id] = m.attachments[id]
	}
	m.mu.Unlock()
	locked := make([]*ManagedStableAttachment, 0, len(ids))
	defer func() {
		for i := len(locked) - 1; i >= 0; i-- {
			locked[i].mu.Unlock()
		}
	}()
	for _, id := range ids {
		if a := owners[id]; a != nil {
			if !a.mu.TryLock() {
				return errAgentPromptGateBusy
			}
			locked = append(locked, a)
		}
	}
	if !m.mu.TryLock() {
		return errAgentPromptGateBusy
	}
	managerLocked := true
	defer func() {
		if managerLocked {
			m.mu.Unlock()
		}
	}()
	for _, id := range ids {
		if m.attachments[id] != owners[id] {
			return errAgentPromptGateBusy
		}
	}
	if owners[source] == nil {
		return errors.New("agent prompt source is unavailable")
	}
	if active && owners[target] == nil {
		return errors.New("agent prompt target is unavailable")
	}
	attachments := make([]*StableAttachment, 0, len(locked))
	defer func() {
		for i := len(attachments) - 1; i >= 0; i-- {
			attachments[i].mu.Unlock()
		}
	}()
	for _, id := range ids {
		a := owners[id]
		if a == nil {
			continue
		}
		if a.closed || a.manager != m || a.taskID != id || a.attachment == nil || a.owner == nil {
			return errors.New("agent prompt attachment requires reconciliation")
		}
		attachment := a.attachment
		if !attachment.mu.TryLock() {
			return errAgentPromptGateBusy
		}
		attachments = append(attachments, attachment)
		if attachment.live != m.live || attachment.stopped || attachment.gate.terminated || attachment.row.SessionID != id || attachment.row.Status != "live" {
			return errors.New("agent prompt attachment requires reconciliation")
		}
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	if active {
		m.mu.Unlock()
		managerLocked = false
	}
	return run(owners[source], owners[target])
}
