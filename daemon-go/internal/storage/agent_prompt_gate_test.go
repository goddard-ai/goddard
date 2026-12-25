package storage

import (
	"context"
	"errors"
	"testing"
)

func TestAgentPromptOwnersFenceLifecycle(t *testing.T) {
	const source = "10000000-0000-4000-8000-000000000001"
	const target = "10000000-0000-4000-8000-000000000002"
	live := NewLiveSessions(nil)
	m := NewStableRuntimeManager(live, nil)
	makeOwner := func(id string) *ManagedStableAttachment {
		return &ManagedStableAttachment{manager: m, taskID: id, owner: &orderedPromptOwner{}, attachment: &StableAttachment{live: live, row: StableLink{SessionID: id, Status: "live"}}}
	}
	a, b := makeOwner(source), makeOwner(target)
	m.attachments[source], m.attachments[target] = a, b
	check := func(gotSource, gotTarget *ManagedStableAttachment) error {
		if gotSource != a || gotTarget != b {
			t.Fatal("incorrect task owners")
		}
		for _, gate := range []interface {
			TryLock() bool
			Unlock()
		}{&a.mu, &b.mu, &a.attachment.mu, &b.attachment.mu, &m.mu} {
			if gate.TryLock() {
				gate.Unlock()
				t.Fatal("lifecycle gate was not held")
			}
		}
		return nil
	}
	if err := m.withAgentPromptOwners(context.Background(), source, target, check); err != nil {
		t.Fatal(err)
	}
	if err := m.withAgentPromptOwners(context.Background(), source, source, func(first, second *ManagedStableAttachment) error {
		if first != a || second != a {
			t.Fatal("same-task prompt did not use one owner")
		}
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	delete(m.attachments, target)
	if err := m.withAgentPromptOwners(context.Background(), source, target, func(first, second *ManagedStableAttachment) error {
		if first != a || second != nil {
			t.Fatal("idle target was not fenced")
		}
		if m.mu.TryLock() {
			m.mu.Unlock()
			t.Fatal("idle target could be attached during transaction")
		}
		return nil
	}); err != nil {
		t.Fatal(err)
	}
}

func TestAgentPromptOwnersRetryBusyAndRejectInvalid(t *testing.T) {
	const source = "10000000-0000-4000-8000-000000000001"
	const target = "10000000-0000-4000-8000-000000000002"
	live := NewLiveSessions(nil)
	m := NewStableRuntimeManager(live, nil)
	makeOwner := func(id string) *ManagedStableAttachment {
		return &ManagedStableAttachment{manager: m, taskID: id, owner: &orderedPromptOwner{}, attachment: &StableAttachment{live: live, row: StableLink{SessionID: id, Status: "live"}}}
	}
	a, b := makeOwner(source), makeOwner(target)
	m.attachments[source], m.attachments[target] = a, b
	run := func(*ManagedStableAttachment, *ManagedStableAttachment) error {
		t.Fatal("invalid lifecycle reached transaction")
		return nil
	}
	for _, gate := range []interface {
		Lock()
		Unlock()
	}{&m.mu, &a.mu, &b.mu, &a.attachment.mu, &b.attachment.mu} {
		gate.Lock()
		err := m.withAgentPromptOwners(context.Background(), source, target, run)
		gate.Unlock()
		if !errors.Is(err, errAgentPromptGateBusy) {
			t.Fatalf("busy gate returned %v", err)
		}
	}
	b.attachment.stopped = true
	if err := m.withAgentPromptOwners(context.Background(), source, target, run); err == nil {
		t.Fatal("stopped target was accepted")
	}
	b.attachment.stopped = false
	delete(m.attachments, source)
	if err := m.withAgentPromptOwners(context.Background(), source, target, run); err == nil {
		t.Fatal("missing source was accepted")
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if err := m.withAgentPromptOwners(ctx, source, target, run); !errors.Is(err, context.Canceled) {
		t.Fatalf("cancelled context returned %v", err)
	}
}

func TestAgentPromptOwnersOppositeDirectionsDoNotDeadlock(t *testing.T) {
	const first = "10000000-0000-4000-8000-000000000001"
	const second = "10000000-0000-4000-8000-000000000002"
	live := NewLiveSessions(nil)
	m := NewStableRuntimeManager(live, nil)
	for _, id := range []string{first, second} {
		m.attachments[id] = &ManagedStableAttachment{manager: m, taskID: id, owner: &orderedPromptOwner{}, attachment: &StableAttachment{live: live, row: StableLink{SessionID: id, Status: "live"}}}
	}
	entered, release, finished := make(chan struct{}), make(chan struct{}), make(chan error, 1)
	go func() {
		finished <- m.withAgentPromptOwners(context.Background(), first, second, func(_, _ *ManagedStableAttachment) error {
			close(entered)
			<-release
			return nil
		})
	}()
	<-entered
	err := m.withAgentPromptOwners(context.Background(), second, first, func(_, _ *ManagedStableAttachment) error {
		return errors.New("overlapping transactions")
	})
	close(release)
	if !errors.Is(err, errAgentPromptGateBusy) {
		t.Fatalf("opposite prompt did not return busy: %v", err)
	}
	if err := <-finished; err != nil {
		t.Fatal(err)
	}
	if err := m.withAgentPromptOwners(context.Background(), second, first, func(_, _ *ManagedStableAttachment) error { return nil }); err != nil {
		t.Fatalf("retry after release failed: %v", err)
	}
}

func TestAgentPromptActiveOwnersFenceRemovalWithoutHoldingManager(t *testing.T) {
	const source = "10000000-0000-4000-8000-000000000001"
	const target = "10000000-0000-4000-8000-000000000002"
	live := NewLiveSessions(nil)
	m := NewStableRuntimeManager(live, nil)
	for _, id := range []string{source, target} {
		m.attachments[id] = &ManagedStableAttachment{manager: m, taskID: id, owner: &orderedPromptOwner{}, attachment: &StableAttachment{live: live, row: StableLink{SessionID: id, Status: "live"}}}
	}
	entered, release := make(chan struct{}), make(chan struct{})
	finished := make(chan error, 1)
	go func() {
		finished <- m.withAgentPromptActiveOwners(context.Background(), source, target, func(_, _ *ManagedStableAttachment) error {
			close(entered)
			<-release
			return nil
		})
	}()
	<-entered
	if !m.mu.TryLock() {
		t.Fatal("active owner reservation held the manager")
	}
	m.mu.Unlock()
	committed := make(chan struct{})
	removed := make(chan error, 1)
	go func() {
		removed <- m.WithTaskResourceRemoval([]string{target}, func() error { close(committed); return nil })
	}()
	select {
	case <-committed:
		t.Fatal("removal passed an active task owner")
	default:
	}
	close(release)
	if err := <-finished; err != nil {
		t.Fatal(err)
	}
	if err := <-removed; err != nil {
		t.Fatal(err)
	}
	if err := m.withAgentPromptActiveOwners(context.Background(), source, target, func(_, _ *ManagedStableAttachment) error { t.Fatal("removed target was reserved"); return nil }); err == nil {
		t.Fatal("missing target accepted")
	}
}
