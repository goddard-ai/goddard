package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableRuntimeManager owns local attachment lifetimes. All task lifecycle
// mutations must eventually route through the same owner; this manager does
// not yet integrate legacy runtimes or desktop event delivery.
type StableRuntimeManager struct {
	// Installed before admitting sessions. Must not reenter the manager.
	RecordHTTPMCP        func(provider string, supported bool)
	mu                   sync.Mutex
	live                 *LiveSessions
	controllers          *runtimeipc.ControllerRegistry
	attachments          map[string]*ManagedStableAttachment
	agentUserStops       map[string]bool // user holds survive local runtime replacement
	routeLineageClosed   bool            // set before any task attachment attempt
	ingressRoutes        map[runtimeipc.SessionRef]map[*ManagedStableAttachment]struct{}
	ingressServices      map[*runtimeipc.SharedController]*sharedIngressService
	agentPromptIngress   *ExperimentalAgentPromptIngressConfig // configured before service startup
	resourceBroker       any
	removalCleanup       func(string, string) error
	removalCleanupReport func(error)
}

func NewStableRuntimeManager(live *LiveSessions, controllers *runtimeipc.ControllerRegistry) *StableRuntimeManager {
	return &StableRuntimeManager{live: live, controllers: controllers, attachments: make(map[string]*ManagedStableAttachment)}
}

type stableCommandOwner interface {
	Execute(context.Context, string, *runtimeipc.SessionRef, json.RawMessage) (runtimeipc.CommandReceipt, error)
}

type ManagedStableAttachment struct {
	mu                       sync.Mutex
	manager                  *StableRuntimeManager
	taskID                   string
	stream                   *runtimeipc.Client
	attachment               *StableAttachment
	owner                    stableCommandOwner
	appliedOptions           *StableSessionOptions
	optionsSequence          uint64
	configReconcileRunning   bool
	configReconcilePending   bool
	submissions              map[string]struct{}
	closed                   bool
	switchStopConfirmed      bool
	switchRecoveryVerified   bool
	switchStopCommand        string
	waiters                  map[*StableEventWaiter]struct{}
	ingress                  *stableIngressWorker
	ingressRuntime           string
	resourceCleanup          func(string, string) error
	resourceCandidateCleanup func(string, string) error
	resourceOwner            any
	resourceObservedTurn     string
	resourceAnchor           uint32
	resourceRetired          bool
	freshAdmission           bool
	localHold                bool // guarded by the managed task gate
	localHoldTurns           map[string]bool
	hostHoldReported         bool
}

// RuntimeManager returns the immutable manager that owns this attachment.
func (a *ManagedStableAttachment) RuntimeManager() *StableRuntimeManager { return a.manager }

// SwitchRecoveryPending means this attachment is only usable for replay and retirement.
func (a *ManagedStableAttachment) SwitchRecoveryPending() bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	return !a.closed && a.switchRecoveryVerified && a.switchStopConfirmed
}

// AgentProvisioned reports the actual host launch, including when a
// pre-agent runtime was resumed by a daemon that now ships a helper.
func (a *ManagedStableAttachment) AgentProvisioned() bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.attachment == nil {
		return false
	}
	a.attachment.mu.Lock()
	defer a.attachment.mu.Unlock()
	return a.attachment.agentPrepared != nil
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
	m.routeLineageClosed = true
	return m.reattachLocked(ctx, id, root, credential, hello, nil)
}

func (m *StableRuntimeManager) reattachLocked(ctx context.Context, id, root, credential string, hello runtimeipc.ClientHello, opts *StableAdmissionOptions) (*ManagedStableAttachment, error) {
	if m.attachments[id] != nil {
		return nil, errors.New("stable runtime task is already attached")
	}
	if removed, err := m.live.SessionRemoved(id); err != nil || removed {
		if err != nil {
			return nil, err
		}
		return nil, ErrSessionRemoved
	}
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	row, err := LoadStableLink(ctx, conn, id)
	var stopIntent *switchStopIntent
	var agentStop *agentRetirementEvidence
	if err == nil {
		stopIntent, err = loadSwitchStop(ctx, conn, id)
	}
	if err == nil && stopIntent != nil {
		agentStop, err = loadAgentRetirement(ctx, conn, id, stopIntent.Command)
	}
	_ = conn.Close()
	if err != nil {
		return nil, err
	}
	if row == nil || row.Status != "live" {
		return nil, errors.New("stable runtime link needs reconciliation")
	}
	if stopIntent != nil && (stopIntent.Instance != row.RuntimeInstance || stopIntent.Session != row.RuntimeSessionID || stopIntent.Generation != row.Generation) {
		return nil, errors.New("provider stop owner changed")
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
	stopCompleted := false
	if stopIntent != nil {
		receipt, e := stream.Command(ctx, stopIntent.Command)
		if e != nil {
			_ = stream.Close()
			return nil, e
		}
		stopCompleted = switchStopCompleted(receipt, stopIntent.Command)
		if !stopCompleted && switchStopUncertain(receipt, stopIntent.Command) {
			stopCompleted, e = confirmRequestedStopEvent(ctx, stream, owner.Grant().Epoch, *row)
			if e != nil {
				_ = stream.Close()
				return nil, e
			}
		}
		if !stopCompleted && !switchStopDefinitivelyRefused(receipt, stopIntent.Command) {
			_ = stream.Close()
			return nil, ErrProviderStopReconciliation
		}
	}
	if agentStop != nil {
		sref := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
		if agentStop.Root != root || agentStop.Evidence.Session != sref {
			_ = stream.Close()
			return nil, errors.New("agent retirement owner changed")
		}
		if stopCompleted {
			if err = runtimeipc.RetireAgentIngress(ctx, stream, owner.Grant().Epoch, root, id, runtimeipc.AgentProvisioning{Descriptor: agentStop.Descriptor}, agentStop.Evidence); err != nil {
				_ = stream.Close()
				return nil, errors.New("agent ingress lease retirement requires reconciliation")
			}
		}
	} else if stopCompleted {
		inventory, e := stream.Reconcile(ctx, owner.Grant().Epoch)
		if e != nil {
			_ = stream.Close()
			return nil, e
		}
		if hasAgent, e := stableInventoryAgentLaunch(inventory, *row); e != nil || hasAgent {
			_ = stream.Close()
			return nil, errors.New("agent retirement evidence is unavailable")
		}
	}
	if opts != nil && opts.AgentLaunch != nil && opts.AgentLaunch.AllowExistingWithoutAgent && agentStop == nil {
		// A helper installed since admission cannot grant a running process a new
		// credential. Consult the authenticated host before attempting recovery.
		hasAgent := false
		if !stopCompleted {
			inventory, e := stream.Reconcile(ctx, owner.Grant().Epoch)
			if e != nil {
				_ = stream.Close()
				return nil, e
			}
			hasAgent, e = stableInventoryAgentLaunch(inventory, *row)
			if e != nil {
				_ = stream.Close()
				return nil, e
			}
		}
		if !hasAgent {
			copy := *opts
			copy.Agent, copy.AgentLaunch = false, nil
			opts = &copy
		}
	}
	var prepared *runtimeipc.AgentProvisioning
	var agentEvidence *runtimeipc.AgentIngressEvidence
	var reconciledReservations []string
	if opts != nil && opts.AgentLaunch != nil {
		if !opts.Agent || (stopIntent != nil && agentStop == nil) {
			_ = stream.Close()
			return nil, errors.New("agent ingress attachment requires reconciliation")
		}
		p, e := runtimeipc.PrepareAgentIngress(root, opts.AgentLaunch.DescriptorDir, opts.AgentLaunch.HelperPath, id, opts.AgentLaunch.ParentTask, "")
		if e != nil {
			_ = stream.Close()
			return nil, e
		}
		prepared = &p
		copy := *opts
		copy.agentPrepared = prepared
		opts = &copy
		if !stopCompleted {
			sref := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
			evidence, e := runtimeipc.AgentEvidence(root, id, sref, p)
			if e != nil {
				_ = stream.Close()
				return nil, e
			}
			if opts.AgentLaunch.ReconcileClaims != nil {
				reconciledReservations, e = opts.AgentLaunch.ReconcileClaims(ctx, stream, owner.Grant().Epoch, root, id, sref, p, true)
				if e == nil {
					evidence, e = runtimeipc.WithReconciledAgentReservations(evidence, reconciledReservations)
				}
				if e != nil {
					_ = stream.Close()
					return nil, errors.New("original agent ingress authority requires reconciliation")
				}
			}
			agentEvidence = &evidence
		}
	}
	attachment, err := m.live.reattachStableRuntimeForRecovery(ctx, stream, owner.Grant().Epoch, *row, !stopCompleted, opts, stopCompleted, agentEvidence)
	if err != nil {
		_ = stream.Close()
		return nil, err
	}
	if prepared != nil && !stopCompleted {
		sref := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
		if opts.AgentLaunch.ReconcileClaims == nil {
			err = runtimeipc.ProvisionAgentIngress(ctx, stream, owner.Grant().Epoch, root, id, sref, *prepared, nil, true)
		}
		if err != nil {
			_ = stream.Close()
			return nil, errors.New("original agent ingress authority requires reconciliation")
		}
		confirmed, e := runtimeipc.AgentEvidence(root, id, sref, *prepared)
		if e == nil && opts.AgentLaunch.ReconcileClaims != nil {
			confirmed, e = runtimeipc.WithReconciledAgentReservations(confirmed, reconciledReservations)
		}
		if e != nil || confirmed != *agentEvidence {
			_ = stream.Close()
			return nil, errors.New("agent ingress evidence changed during attachment")
		}
		attachment.agentRoot = root
		attachment.agentPrepared = prepared
	}
	if stopIntent != nil && !stopCompleted {
		m.live.writeMu.Lock()
		conn, e := m.live.db.Conn(ctx)
		if e == nil {
			e = clearRefusedSwitchStop(ctx, conn, *row, *stopIntent)
			_ = conn.Close()
		}
		m.live.writeMu.Unlock()
		if e != nil {
			_ = stream.Close()
			return nil, e
		}
	}
	if err = m.reconcileStableIntents(ctx, stream, *row, nil); err != nil {
		_ = stream.Close()
		return nil, err
	}
	conn, err = m.live.db.Conn(ctx)
	if err != nil {
		_ = stream.Close()
		return nil, err
	}
	held, _, _, err := localHeldSubmission(ctx, conn, *row)
	var deferred *deferredStableCancel
	if err == nil {
		deferred, err = loadDeferredStableCancel(ctx, conn, *row)
	}
	var heldTurns map[string]bool
	if err == nil {
		heldTurns, err = loadSuppressedHoldTurns(ctx, conn, *row)
	}
	_ = conn.Close()
	if err != nil {
		_ = stream.Close()
		return nil, err
	}
	attachment.mu.Lock()
	if deferred != nil {
		if attachment.gate.cancelling == nil {
			attachment.gate.cancelling = make(map[string]struct{})
		}
		attachment.gate.cancelling[deferred.turn] = struct{}{}
		if attachment.gate.active == deferred.turn {
			attachment.gate.active = ""
		}
	}
	if heldTurns[attachment.gate.active] {
		attachment.gate.active = ""
		for turn := range attachment.gate.inherited {
			if !heldTurns[turn] {
				attachment.gate.active = turn
				break
			}
		}
	}
	attachment.mu.Unlock()
	_ = stream.Close()
	stream = owner.TaskStream()
	attachment.host = stream
	handle := &ManagedStableAttachment{manager: m, taskID: id, stream: stream, attachment: attachment, owner: owner, localHold: held != nil, localHoldTurns: heldTurns}
	if stopCompleted {
		attachment.stopped = true
		handle.switchStopConfirmed = true
		handle.switchRecoveryVerified = true
		handle.switchStopCommand = stopIntent.Command
	}
	if opts != nil && attachment.initialConfigurationConfirmed {
		initial := cloneStableSessionOptions(opts.sessionOptions())
		handle.appliedOptions = &initial
	}
	if opts != nil && opts.ScopedMCP != nil && opts.BossAuthorize != nil && !stopCompleted {
		opts.ScopedMCP.Bind(row.RuntimeInstance, row.RuntimeSessionID)
		opts.ScopedMCP.Activate()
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
	m.routeLineageClosed = true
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
	if opts.BossAuthorize != nil {
		if !opts.BossCoordinator {
			return nil, false, errors.New("existing Boss runtime requires launch reconciliation")
		}
		if err := m.validateBossReattachment(ctx, id, opts.BossAuthorize); err != nil {
			return nil, false, err
		}
	}
	owner, err := m.reattachLocked(ctx, id, root, credential, hello, &opts)
	return owner, true, err
}

// PollBeforeProviderSwitch checkpoints one available page without dispatching
// held commands or automatically answering provider requests. The caller owns
// the task lifecycle gate and must discard any handoff prepared before a commit.
func (a *ManagedStableAttachment) PollBeforeProviderSwitch(ctx context.Context, nowSeconds, nowMillis uint64, newID func() (string, error)) (StablePageResult, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil {
		return StablePageResult{}, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return StablePageResult{}, errors.New("stable runtime attachment was replaced")
	}
	if err := a.drainResourceLifecycleLocked(ctx); err != nil {
		return StablePageResult{}, err
	}
	result, err := a.attachment.poll(ctx, 0, nowSeconds, nowMillis, newID, nil, nil, nil, a.localHoldOldTurns())
	if result.Committed {
		err = errors.Join(err, a.afterCommittedPageLocked(ctx, result))
	}
	return result, err
}

type httpMCPObservation struct {
	provider  string
	supported bool
}

func (a *ManagedStableAttachment) afterCommittedPageLocked(ctx context.Context, result StablePageResult) error {
	if a.manager != nil && a.manager.RecordHTTPMCP != nil {
		for _, event := range result.Events {
			if obs := event.httpMCP; obs != nil {
				a.manager.RecordHTTPMCP(obs.provider, obs.supported)
			}
		}
	}
	err := a.drainResourceLifecycleLocked(ctx)
	if len(result.endedTurns) == 0 {
		return err
	}
	// A provider can finish a turn without acknowledging the initial submit.
	// Refresh its original receipt before releasing the gate to the next prompt.
	a.attachment.mu.Lock()
	row := a.attachment.row
	a.attachment.mu.Unlock()
	return errors.Join(err, a.manager.reconcileStableIntents(ctx, a.stream, row, result.endedTurns))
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
	if err := a.drainResourceLifecycleLocked(ctx); err != nil {
		return StablePageResult{}, err
	}
	if a.localHold {
		waitMS = 0
	}
	result, err := a.attachment.poll(ctx, waitMS, nowSeconds, nowMillis, newID, notify, wantsSnapshot, func(ctx context.Context, openings []json.RawMessage) (autoApprovalResults, error) {
		return a.resolveAutomaticApprovals(ctx, openings, newID)
	}, a.localHoldOldTurns())
	if result.Committed {
		err = errors.Join(err, a.afterCommittedPageLocked(ctx, result))
	}
	if err != nil || result.AckErr != nil {
		return result, err
	}
	if result.Committed {
		for _, event := range result.Events {
			if event.Kind == "configActivated" {
				a.scheduleConfigReconciliation(ctx)
				break
			}
		}
	}
	if result.caughtUp {
		blocked := false
		if _, err = a.advanceDeferredCancel(ctx); err != nil {
			return result, err
		}
		if err = a.releaseHeld(ctx, newID); err != nil {
			if errors.Is(err, ErrHostHeldReconciliation) {
				if notify != nil && !a.hostHoldReported {
					payload, _ := json.Marshal("A queued provider submission needs reconciliation before this task can continue.")
					notify([]StableDriverEvent{{Kind: "error", Payload: payload, Replayable: true}})
					a.hostHoldReported = true
				}
				blocked = true
			} else {
				return result, err
			}
		}
		if !blocked {
			if err = a.resumeLocalHold(ctx); err != nil {
				return result, err
			}
		}
	}
	return result, nil
}

// CatchUpInitial publishes and acknowledges the journal observed at attachment
// before the backend exposes this runtime to new task commands. Later events
// remain the responsibility of the ordinary supervised pump.
func (a *ManagedStableAttachment) CatchUpInitial(ctx context.Context, nowSeconds, nowMillis uint64, newID func() (string, error), notify func([]StableDriverEvent), wantsSnapshot func() bool) error {
	if notify == nil {
		return errors.New("runtime replay notification is unavailable")
	}
	for {
		a.mu.Lock()
		if a.closed || a.attachment == nil {
			a.mu.Unlock()
			return errors.New("stable runtime attachment is closed")
		}
		a.attachment.mu.Lock()
		pending := a.attachment.needsAck || a.attachment.row.AppliedSeq < a.attachment.initialReplayThrough
		before := a.attachment.row.AppliedSeq
		a.attachment.mu.Unlock()
		a.mu.Unlock()
		if !pending {
			return nil
		}
		result, err := a.PollAndNotify(ctx, 0, nowSeconds, nowMillis, newID, notify, wantsSnapshot)
		if err != nil {
			return err
		}
		if result.AckErr != nil {
			return result.AckErr
		}
		if result.Terminated {
			return errors.New("runtime terminated during initial replay")
		}
		if !result.Committed {
			a.mu.Lock()
			a.attachment.mu.Lock()
			stillBehind := a.attachment.row.AppliedSeq < a.attachment.initialReplayThrough
			a.attachment.mu.Unlock()
			a.mu.Unlock()
			if stillBehind {
				return errors.New("runtime initial replay did not reach its saved high-water mark")
			}
		} else if result.Sequence <= before {
			return errors.New("runtime initial replay did not advance")
		}
	}
}

// The managed gate is held by the caller. Reconciliation uses a separate
// stream and never holds that gate while contacting the host, so Stop is not
// delayed. A failed attempt leaves the durable intent fenced for reattachment.
func (a *ManagedStableAttachment) scheduleConfigReconciliation(ctx context.Context) {
	if a.configReconcileRunning {
		a.configReconcilePending = true
		return
	}
	if a.attachment == nil {
		return
	}
	opener, ok := a.owner.(stableStreamOpener)
	if !ok {
		return
	}
	a.attachment.mu.Lock()
	expected := a.attachment.row
	live := a.attachment.live
	a.attachment.mu.Unlock()
	a.configReconcileRunning = true
	go func() {
		defer func() {
			a.mu.Lock()
			a.configReconcileRunning = false
			if a.configReconcilePending && !a.closed && ctx.Err() == nil {
				a.configReconcilePending = false
				a.scheduleConfigReconciliation(ctx)
			}
			a.mu.Unlock()
		}()
		workCtx, cancel := context.WithTimeout(ctx, 2*time.Second)
		defer cancel()
		var stream *runtimeipc.Client
		if controller, ok := a.owner.(*runtimeipc.SharedController); ok {
			stream = controller.TaskStream()
		} else {
			var err error
			stream, err = opener.OpenStream(workCtx)
			if err != nil {
				return
			}
		}
		defer stream.Close()
		conn, err := live.db.Conn(workCtx)
		if err != nil {
			return
		}
		intents, err := listUnresolvedStableConfigs(workCtx, conn, expected.SessionID)
		_ = conn.Close()
		if err != nil {
			return
		}
		for _, intent := range intents {
			if intent.Instance != expected.RuntimeInstance || intent.Session != expected.RuntimeSessionID || intent.Generation != expected.Generation {
				continue
			}
			receipt, err := stream.Command(workCtx, intent.CommandID)
			if err != nil {
				return
			}
			if receipt == nil {
				continue
			}
			intent.Receipt = receipt
			encoded, err := json.Marshal(receipt)
			if err != nil {
				return
			}
			// The host read above does not hold the lifecycle or write gate.
			// Recheck the durable owner and cursor immediately before writing.
			a.mu.Lock()
			if a.closed || a.manager == nil {
				a.mu.Unlock()
				return
			}
			a.manager.mu.Lock()
			current := a.manager.attachments[a.taskID] == a
			a.manager.mu.Unlock()
			if !current {
				a.mu.Unlock()
				return
			}
			live.writeMu.Lock()
			if workCtx.Err() != nil {
				live.writeMu.Unlock()
				a.mu.Unlock()
				return
			}
			conn, err = live.db.Conn(workCtx)
			if err != nil {
				live.writeMu.Unlock()
				a.mu.Unlock()
				return
			}
			row, err := LoadStableLink(workCtx, conn, expected.SessionID)
			if err == nil && row != nil && row.Status == "live" && row.Namespace == expected.Namespace && row.RuntimeInstance == expected.RuntimeInstance && row.RuntimeSessionID == expected.RuntimeSessionID && row.Generation == expected.Generation && stableConfigReceiptApplied(intent, *row) {
				_, err = conn.ExecContext(workCtx, `UPDATE go_stable_config_intents SET receipt_json=?,resolved=1,activation_verified=1 WHERE task_id=? AND command_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND revision=? AND resolved=0`, string(encoded), row.SessionID, intent.CommandID, intent.Instance, intent.Session, intent.Generation, intent.Revision)
			}
			_ = conn.Close()
			live.writeMu.Unlock()
			a.mu.Unlock()
			if err != nil {
				return
			}
		}
	}()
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
	if a.ingress != nil {
		a.ingress.cancel()
	}
	for waiter := range a.waiters {
		waiter.cancel()
	}
	a.manager.mu.Lock()
	a.manager.unindexIngressLocked(a)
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
	var stoppedHostHold bool
	if err == nil {
		stoppedHostHold, err = hasStoppedHostHolds(ctx, conn, attachment.row.SessionID)
	}
	var legacyHostHold bool
	if err == nil {
		legacyHostHold, err = hasLegacyHostPending(ctx, conn, attachment.row)
	}
	_ = conn.Close()
	if err != nil {
		attachment.stopped = true
		return err
	}
	if stored == nil || *stored != attachment.row {
		attachment.stopped = true
		return errors.New("stable runtime attachment owner changed")
	}
	if stoppedHostHold {
		return ErrHostHeldReconciliation
	}
	if legacyHostHold {
		return ErrHostHeldReconciliation
	}
	if attachment.host != nil {
		inventory, err := attachment.host.Reconcile(ctx, attachment.epoch)
		if err != nil {
			attachment.stopped = true
			return err
		}
		count, err := runtimeHeldCount(inventory, attachment.epoch, attachment.row)
		if err != nil {
			attachment.stopped = true
			return err
		}
		if count != 0 {
			return ErrHostHeldReconciliation
		}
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

// ReattachBossDispatchRuntime restores an admitted provider attachment. The
// supplied authority is checked under a SQLite transaction before contacting
// the runtime host. An absent link cannot result in a new provider launch.
func (m *StableRuntimeManager) ReattachBossDispatchRuntime(ctx context.Context, task, root, credential string, hello runtimeipc.ClientHello, opts StableAdmissionOptions) (*ManagedStableAttachment, error) {
	if m == nil || m.live == nil || m.live.db == nil || m.controllers == nil || opts.BossAuthorize == nil {
		return nil, errors.New("Boss runtime recovery authority is unavailable")
	}
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return nil, err
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	m.routeLineageClosed = true
	if err := m.validateBossReattachment(ctx, id, opts.BossAuthorize); err != nil {
		return nil, err
	}
	return m.reattachLocked(ctx, id, root, credential, hello, &opts)
}

func (m *StableRuntimeManager) validateBossReattachment(ctx context.Context, id string, authorize func(context.Context, *sql.Conn) error) error {
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err := conn.ExecContext(ctx, `BEGIN`); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	link, err := LoadStableLink(ctx, conn, id)
	if err != nil {
		return err
	}
	if link == nil || link.Status != "live" {
		return errors.New("Boss runtime link is unavailable for reattachment")
	}
	return validateBossRuntimeWrite(ctx, conn, authorize)
}
