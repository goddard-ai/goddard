package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type stableAgentQueueDrainer interface {
	DrainAgentQueueOnce(context.Context, uint64, uint64, func() (string, error), func(storage.SubmittedPrompt)) (bool, error)
}

// PublishAgentSteer publishes a committed result once for the current
// runtime. A busy or replaced route is retryable without resending the steer.
func (b *StableRuntimeBackend) PublishAgentSteer(taskID, runtimeID, deliveryID, kind string, payload json.RawMessage) error {
	if b == nil || b.Hub == nil {
		return errors.New("agent steer publication is unavailable")
	}
	task, err := wireuuid.Normalize(taskID)
	if err != nil || task != taskID {
		return errors.New("invalid agent steer task")
	}
	runtime, err := wireuuid.Normalize(runtimeID)
	if err != nil || runtime != runtimeID {
		return errors.New("invalid agent steer runtime")
	}
	if !b.mu.TryLock() {
		return storage.ErrAgentPromptScheduleUnavailable
	}
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil || !route.mu.TryLock() {
		return storage.ErrAgentPromptScheduleUnavailable
	}
	defer route.mu.Unlock()
	if !b.mu.TryLock() {
		return storage.ErrAgentPromptScheduleUnavailable
	}
	defer b.mu.Unlock()
	if b.routes[task] != route || route.runtime != runtime || !b.Hub.EmitAgentSteerOnce(task, runtime, deliveryID, kind, payload) {
		return storage.ErrAgentPromptScheduleUnavailable
	}
	return nil
}

// ForgetAgentSteer releases the in-memory deduplication entry after the
// storage owner commits its durable acknowledgment marker.
func (b *StableRuntimeBackend) ForgetAgentSteer(taskID, runtimeID, deliveryID string) {
	if b != nil && b.Hub != nil {
		b.Hub.ForgetAgentSteer(taskID, runtimeID, deliveryID)
	}
}

// ScheduleAgentPrompt publishes the current daemon queue and wakes its active
// pump without waiting for a busy route. It must be called only after the
// queue transaction commits; an unavailable or idle target requires retry.
func (b *StableRuntimeBackend) ScheduleAgentPrompt(taskID string) error {
	if b == nil || b.Hub == nil || b.Sessions == nil {
		return errors.New("agent queue delivery is unavailable")
	}
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return err
	}
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil || !route.mu.TryLock() {
		return storage.ErrAgentPromptScheduleUnavailable
	}
	defer route.mu.Unlock()
	if !route.queueReady {
		return storage.ErrAgentPromptScheduleUnavailable
	}
	queue, err := b.Sessions.AgentQueuedMessages(task)
	if err != nil {
		return err
	}
	return b.publishQueueLocked(task, route, queue)
}

type employeeComposerOwner interface {
	EnqueueComposerPrompt(context.Context, string, string, storage.EmployeeInput, uint64, func(context.Context, *sql.Conn) error) ([]json.RawMessage, error)
	DrainComposerQueueOnce(context.Context, uint64, uint64, func() (string, error), func(storage.SubmittedPrompt), storage.ComposerAuthority) (bool, error)
}

// A runtime can publish its first output while the event pump still
// holds the route. Wait briefly for that critical section, before recording
// any delivery intent. Bound the wait since the caller holds Boss authority.
func lockEmployeeInput(ctx context.Context, route *stableStopRoute) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if route.mu.TryLock() {
		return nil
	}
	timeout := time.NewTimer(500 * time.Millisecond)
	defer timeout.Stop()
	retry := time.NewTicker(5 * time.Millisecond)
	defer retry.Stop()
	for {
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-timeout.C:
			return storage.ErrAgentPromptScheduleUnavailable
		case <-retry.C:
			if route.mu.TryLock() {
				return nil
			}
		}
	}
}

// EnqueueEmployeeComposer serializes receipt, queue publication and wakeup
// with prompt submission and stop on the current employee route.
func (b *StableRuntimeBackend) EnqueueEmployeeComposer(ctx context.Context, task, id, prompt string, input storage.EmployeeInput, receipt func(context.Context, *sql.Conn) error) error {
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		return storage.ErrAgentPromptScheduleUnavailable
	}
	if err := lockEmployeeInput(ctx, route); err != nil {
		return err
	}
	defer route.mu.Unlock()
	b.mu.Lock()
	pump := route.queuePump
	current := b.routes[task] == route && pump != nil && pump.wake != nil && pump.ctx != nil && pump.ctx.Err() == nil && !pump.stopped.Load()
	b.mu.Unlock()
	owner, ok := route.owner.(employeeComposerOwner)
	if !ok || !current || !route.queueReady || route.composer == nil || b.Hub == nil || b.Sessions == nil {
		return storage.ErrAgentPromptScheduleUnavailable
	}
	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	queue, err := owner.EnqueueComposerPrompt(ctx, id, prompt, input, now, receipt)
	if err != nil {
		return err
	}
	return b.publishQueueLocked(task, route, queue)
}

func (b *StableRuntimeBackend) publishQueueLocked(task string, route *stableStopRoute, queue []json.RawMessage) error {
	payload, err := json.Marshal(map[string]any{"messages": queue})
	if err != nil {
		return err
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	pump := route.queuePump
	if b.routes[task] != route || pump == nil || pump.wake == nil || pump.ctx == nil || pump.ctx.Err() != nil || pump.stopped.Load() {
		return storage.ErrAgentPromptScheduleUnavailable
	}
	b.Hub.Emit(task, route.runtime, transport.DriverEvent{Kind: "queuedMessagesChanged", Payload: payload}, true)
	select {
	case pump.wake <- struct{}{}:
	default:
	}
	return nil
}

// WakeAgentQueue schedules a drain on the current runtime's event pump. The
// caller must also arrange startup for a target without a bound runtime.
func (b *StableRuntimeBackend) WakeAgentQueue(taskID, runtimeID string) bool {
	if b == nil {
		return false
	}
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return false
	}
	runtime, err := wireuuid.Normalize(runtimeID)
	if err != nil {
		return false
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	route := b.routes[task]
	if route == nil {
		return false
	}
	pump := route.queuePump
	if route.runtime != runtime || pump == nil || pump.wake == nil || pump.ctx == nil || pump.ctx.Err() != nil || pump.stopped.Load() {
		return false
	}
	select {
	case pump.wake <- struct{}{}:
	default:
	}
	return true
}

// The expected route prevents a retiring pump from draining into its
// replacement. It holds the same route gate as Stop and ordinary prompts.
func (b *StableRuntimeBackend) drainAgentQueue(ctx context.Context, task, runtime string, expected *stableStopRoute) error {
	if b.Hub == nil || b.Sessions == nil || expected == nil {
		return errors.New("agent queue delivery is unavailable")
	}
	expected.mu.Lock()
	defer expected.mu.Unlock()
	b.mu.Lock()
	current := b.routes[task] == expected && expected.runtime == runtime
	b.mu.Unlock()
	if !current || expected.pump == nil || expected.pump.ctx == nil || expected.pump.ctx.Err() != nil || expected.pump.stopped.Load() {
		return errors.New("agent queue runtime was replaced")
	}
	if !expected.queueReady || expected.planBlocked {
		return nil
	}
	newID := b.NewID
	if newID == nil {
		newID = runtimeUUID
	}
	now := time.Now()
	seconds, millis := uint64(now.Unix()), uint64(now.UnixMilli())
	if b.Now != nil {
		seconds = b.Now()
		millis = seconds * 1000
	}
	var notifyErr error
	notify := func(prompt storage.SubmittedPrompt) {
		// The worker may have checked the mirror before the host accepted it.
		if expected.counselQueue != nil && prompt.SentByTask != nil && len(prompt.ReportTrigger) == 0 && b.Start != nil && b.Start.CounselDelivered != nil {
			b.Start.CounselDelivered()
		}
		payload, e := json.Marshal(map[string]any{"message": prompt.Message, "turnId": prompt.TurnID, "messageId": prompt.MessageID, "sentByTask": prompt.SentByTask, "hidden": prompt.Hidden, "reportTrigger": prompt.ReportTrigger, "referenceContext": prompt.ReferenceContext})
		if e != nil {
			notifyErr = e
			return
		}
		queue, e := b.Sessions.AgentQueuedMessages(task)
		if e != nil {
			notifyErr = e
			return
		}
		queuePayload, e := json.Marshal(map[string]any{"messages": queue})
		if e != nil {
			notifyErr = e
			return
		}
		b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "promptSubmitted", Payload: payload}, true)
		b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "queuedMessagesChanged", Payload: queuePayload}, true)
	}
	var err error
	if expected.reports != nil {
		owner, ok := expected.owner.(*storage.ManagedStableAttachment)
		if !ok {
			return errors.New("Boss report queue owner is unavailable")
		}
		_, err = owner.DrainBossQueueOnce(ctx, seconds, millis, newID, notify, expected.composer, expected.reports, expected.bossQueueContext, expected.counselQueue)
	} else if expected.composer != nil {
		owner, ok := expected.owner.(employeeComposerOwner)
		if !ok {
			return errors.New("employee queue owner is unavailable")
		}
		_, err = owner.DrainComposerQueueOnce(ctx, seconds, millis, newID, notify, expected.composer)
	} else {
		owner, ok := expected.owner.(stableAgentQueueDrainer)
		if !ok {
			return errors.New("agent queue owner is unavailable")
		}
		_, err = owner.DrainAgentQueueOnce(ctx, seconds, millis, newID, notify)
	}
	return errors.Join(err, notifyErr)
}

// DeliverBossReport mirrors the report while the caller holds the Boss
// authority lease. Never wait for an occupied runtime route under that lease.
func (b *StableRuntimeBackend) DeliverBossReport(ctx context.Context, report storage.BossReport, commit func(context.Context, *sql.Conn) error) error {
	return b.commitManagedQueue(ctx, report.Target, func(owner *storage.ManagedStableAttachment) ([]json.RawMessage, error) {
		return b.Sessions.EnqueueBossReport(ctx, owner, report, uint64(time.Now().Unix()), commit)
	})
}

func (b *StableRuntimeBackend) DeliverCounselInstruction(ctx context.Context, msg storage.BossReport, commit func(context.Context, *sql.Conn) error) error {
	return b.commitManagedQueue(ctx, msg.Target, func(owner *storage.ManagedStableAttachment) ([]json.RawMessage, error) {
		return b.Sessions.EnqueueCounselInstruction(ctx, owner, msg, uint64(time.Now().Unix()), commit)
	})
}

func (b *StableRuntimeBackend) CommitCounselNote(ctx context.Context, note storage.CounselNote, commit func(context.Context, *sql.Conn) error) error {
	err := b.commitManagedQueue(ctx, note.Session, func(owner *storage.ManagedStableAttachment) ([]json.RawMessage, error) {
		return b.Sessions.CommitCounselNote(ctx, owner, note, commit)
	})
	if err == nil {
		b.Hub.BroadcastTaskStateChanged(nil)
	}
	return err
}

func (b *StableRuntimeBackend) commitManagedQueue(ctx context.Context, task string, write func(*storage.ManagedStableAttachment) ([]json.RawMessage, error)) error {
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	var owner *storage.ManagedStableAttachment
	if route != nil {
		if err := lockEmployeeInput(ctx, route); err != nil {
			return err
		}
		defer route.mu.Unlock()
		b.mu.Lock()
		current := b.routes[task] == route
		b.mu.Unlock()
		var ok bool
		owner, ok = route.owner.(*storage.ManagedStableAttachment)
		if !ok || !current || route.reports == nil || !route.queueReady {
			return storage.ErrAgentPromptScheduleUnavailable
		}
	}
	queue, err := write(owner)
	if err != nil {
		return err
	}
	if route != nil {
		// A committed queue entry survives route replacement and drains on reattach.
		_ = b.publishQueueLocked(task, route, queue)
	} else {
		_ = b.ScheduleAgentPrompt(task)
	}
	return nil
}

// ResumeBossReport starts only the active coordinator. Employee launches
// stay with the scheduler, which owns their broker tickets and workspaces.
func (b *StableRuntimeBackend) ResumeBossReport(ctx context.Context, task string, resolve func(context.Context, string) (string, error), readSettings func() ([]byte, error)) error {
	if task == "" || b.Start == nil || b.Start.AuthorizeBossChat == nil || b.Start.AuthorizeReport == nil {
		return nil
	}
	b.mu.Lock()
	attached := b.routes[task] != nil
	b.mu.Unlock()
	if attached {
		return nil
	}
	queued, err := b.Sessions.HasBossQueue(ctx, task)
	if err != nil || !queued {
		return err
	}
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return err
	}
	defer release()
	b.mu.Lock()
	attached = b.routes[task] != nil
	b.mu.Unlock()
	if attached {
		return nil
	}
	row, columns, err := b.Sessions.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if !columns.BossManaged || columns.Status != "idle" || columns.ArchivedAt != nil || columns.FriendPeerID != nil {
		return nil
	}
	ready, err := b.Sessions.BossReportReady(ctx, row)
	if err == nil && !ready && b.Start.CounselQueue != nil {
		ready, err = b.Sessions.CounselQueueReady(ctx, task, row, b.Start.CounselQueue)
	}
	if err != nil || !ready {
		return err
	}
	raw, err := readSettings()
	if err != nil {
		return err
	}
	flags := bossViewSettings{Enabled: true}
	if err = json.Unmarshal(raw, &flags); err != nil || !flags.Enabled {
		return err
	}
	binary, err := resolve(ctx, columns.Provider)
	if err != nil {
		return err
	}
	return b.launchSavedRuntime(ctx, task, row, columns, binary, false, true)
}

// LaunchPlanningSession delivers only the seed committed by createPlan.
// The ordinary managed queue pump still requires a composer or report receipt.
func (b *StableRuntimeBackend) LaunchPlanningSession(ctx context.Context, task string, seed storage.SubmittedPrompt, resolve func(context.Context, string) (string, error)) error {
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return err
	}
	defer release()
	row, columns, err := b.Sessions.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if columns.Planning == nil || !columns.BossManaged || columns.Status != "connecting" || columns.ArchivedAt != nil || b.Start == nil || b.Start.AuthorizeBossPrompt == nil || b.Start.AuthorizeBossChat == nil {
		return errors.New("planning session is unavailable")
	}
	binary, err := resolve(ctx, columns.Provider)
	if err != nil {
		return err
	}
	if err = b.launchSavedRuntime(ctx, task, row, columns, binary, false, true); err != nil {
		return err
	}
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		return errors.New("planning runtime did not attach")
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	owner, ok := route.owner.(*storage.ManagedStableAttachment)
	if !ok {
		return errors.New("planning runtime owner is unavailable")
	}
	prefix, check, closeLease, err := b.Start.AuthorizeBossPrompt(ctx, task)
	if err != nil {
		return err
	}
	if closeLease != nil {
		defer closeLease()
	}
	delivery := storage.StableSubmission{MessageID: seed.MessageID, Input: prefix}
	for _, id := range []*string{&delivery.DeliveryID, &delivery.RuntimeTurnID, &delivery.PermitCommandID, &delivery.SubmitCommandID} {
		*id, err = runtimeUUID()
		if err != nil {
			return err
		}
	}
	delivery.ProductTurnID = seed.TurnID
	now := time.Now()
	return owner.SubmitPlanningSeed(ctx, seed, delivery, uint64(now.Unix()), uint64(now.UnixMilli()), func() {
		payload, _ := json.Marshal(map[string]any{"message": seed.Message, "turnId": seed.TurnID, "messageId": seed.MessageID, "sentByTask": seed.SentByTask, "hidden": false, "reportTrigger": nil, "referenceContext": nil})
		b.Hub.Emit(task, route.runtime, transport.DriverEvent{Kind: "promptSubmitted", Payload: payload}, true)
	}, check)
}

// HasEmployeeRoute is called under the task lifecycle. A busy or recovering
// route must keep its existing queue even when it cannot accept a prompt yet.
func (b *StableRuntimeBackend) HasEmployeeRoute(task string) bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.routes[task] != nil
}

// ErrNoEmployeeTurn allows interrupt to fall back to the queue only
// before a steer intent is recorded.
var ErrNoEmployeeTurn = errors.New("employee has no steerable running turn")

// SteerEmployeeComposer requires the dedicated employee route. Ordinary
// task steering cannot write or consume employee admission receipts.
func (b *StableRuntimeBackend) SteerEmployeeComposer(ctx context.Context, task, id, prompt, sender string, receipt storage.ComposerSteerReceipt) error {
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		return ErrNoEmployeeTurn
	}
	if err := lockEmployeeInput(ctx, route); err != nil {
		return err
	}
	defer route.mu.Unlock()
	b.mu.Lock()
	current := b.routes[task] == route
	b.mu.Unlock()
	owner, ok := route.owner.(interface {
		SubmitComposerSteer(context.Context, string, string, string, storage.ComposerSteerReceipt) (bool, error)
	})
	if !current || !ok || !route.queueReady || route.composer == nil {
		return ErrNoEmployeeTurn
	}
	accepted, err := owner.SubmitComposerSteer(ctx, id, prompt, sender, receipt)
	if err != nil {
		return err
	}
	if !accepted {
		return ErrNoEmployeeTurn
	}
	return nil
}
