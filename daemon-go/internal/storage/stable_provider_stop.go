package storage

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ErrSwitchReplayChanged means termination completed but late events changed
// the task. The caller must reload and prepare the handoff again.
var ErrSwitchReplayChanged = errors.New("the task changed while the provider handoff was prepared")

var ErrProviderStopReconciliation = errors.New("provider stop requires reconciliation")

var ErrProviderTerminationPending = errors.New("provider termination is not confirmed")

var ErrSwitchReplayPending = errors.New("stopped runtime has events requiring reconciliation")

// StopProviderSessionForSwitch fences the attached host generation before a
// provider switch. A terminal receipt or requested termination event permits link removal.
// The caller owns the task lifecycle gate and must finish the switch and route
// retirement; this method does not alter the task or silently retry a new ID.
// Agent leases are retired only after confirmed termination, with durable
// evidence retained across a lost release response.
func (a *ManagedStableAttachment) StopProviderSessionForSwitch(ctx context.Context, commandID string) (runtimeipc.CommandReceipt, error) {
	return a.stopProviderSession(ctx, commandID, false, false)
}

// StopIdleProviderSession performs the final queue and cursor check under
// the same session write gate as the durable stop intent.
func (a *ManagedStableAttachment) StopIdleProviderSession(ctx context.Context, commandID string, persistentCodex bool) (runtimeipc.CommandReceipt, error) {
	return a.stopProviderSession(ctx, commandID, true, persistentCodex)
}

func (a *ManagedStableAttachment) stopProviderSession(ctx context.Context, commandID string, idleOnly, persistentCodex bool) (runtimeipc.CommandReceipt, error) {
	var empty runtimeipc.CommandReceipt
	commandID, err := wireuuid.Normalize(commandID)
	if err != nil {
		return empty, err
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil || a.owner == nil {
		return empty, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return empty, errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped || attachment.live == nil || attachment.live.db == nil {
		return empty, errors.New("stable runtime attachment is stopped")
	}
	var agent *agentRetirementEvidence
	if attachment.agentEvidence != nil {
		if attachment.agentPrepared == nil || attachment.agentRoot == "" || a.stream == nil {
			return empty, errors.New("agent ingress retirement evidence is unavailable")
		}
		agent = &agentRetirementEvidence{Root: attachment.agentRoot, Descriptor: attachment.agentPrepared.Descriptor, Evidence: *attachment.agentEvidence}
	}
	attachment.live.writeMu.Lock()
	defer attachment.live.writeMu.Unlock()
	if idleOnly && !attachment.live.RuntimeEvictable(a.taskID, persistentCodex) {
		return empty, ErrRuntimeWorkUnsettled
	}
	conn, err := attachment.live.db.Conn(ctx)
	if err != nil {
		return empty, err
	}
	defer conn.Close()
	row, err := LoadStableLink(ctx, conn, a.taskID)
	if err != nil {
		return empty, err
	}
	if row == nil || *row != attachment.row {
		attachment.stopped = true
		return empty, errors.New("stable runtime attachment owner changed")
	}
	if a.stream != nil {
		if err := refreshSwitchSubmissionReceipts(ctx, conn, a.stream, *row); err != nil {
			return empty, err
		}
	}
	if idleOnly {
		held, err := hasStoppedHostHolds(ctx, conn, a.taskID)
		if err != nil {
			return empty, err
		}
		if held {
			return empty, ErrRuntimeWorkUnsettled
		}
	}
	// Rust rollback and a future provider generation must not lose the only
	// evidence needed to reconcile an earlier Go command after link removal.
	var receiptReader stableReceiptReader
	if a.stream != nil {
		receiptReader = a.stream
	}
	stoppedHolds, err := qualifyStoppedHostHolds(ctx, conn, *row, attachment.epoch, attachment.host, receiptReader)
	if err != nil {
		return empty, err
	}
	if err := ensureSwitchCanStopIntents(ctx, conn, a.taskID, row, stoppedHolds); err != nil {
		return empty, err
	}
	if attachment.host == nil {
		return empty, errors.New("runtime replay is unavailable before provider switch")
	}
	cursor := runtimeipc.EventCursor{SessionID: row.RuntimeSessionID, Generation: row.Generation, Applied: row.AppliedSeq}
	page, err := attachment.host.Events(ctx, attachment.epoch, cursor, 0)
	if err != nil {
		return empty, err
	}
	if _, err = validateStablePage(*row, page); err != nil {
		return empty, err
	}
	if len(page.Events) != 0 || page.HighWater != row.AppliedSeq {
		return empty, errors.New("runtime events must be applied before switching providers")
	}
	if err = insertSwitchStop(ctx, conn, *row, commandID, agent); err != nil {
		return empty, err
	}
	ref := &runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
	receipt, err := a.owner.Execute(ctx, commandID, ref, json.RawMessage(`{"op":"stopSession"}`))
	if err != nil {
		attachment.stopped = true
		return empty, err
	}
	actual, idErr := wireuuid.Normalize(receipt.CommandID)
	fields, parseErr := strictFields(receipt.Disposition, "state", "outcome", "eventSequence", "code", "detail")
	var outcome map[string]json.RawMessage
	if parseErr == nil && len(fields["outcome"]) > 0 {
		outcome, parseErr = strictFields(fields["outcome"], "kind")
	}
	state, kind := jsonString(fields["state"]), jsonString(outcome["kind"])
	validTerminal := state == "terminal" && oneOf(kind, "completed", "cancelled", "interrupted", "refused")
	if validTerminal && saveNonNull(fields["eventSequence"]) {
		var sequence uint64
		if json.Unmarshal(fields["eventSequence"], &sequence) != nil {
			validTerminal = false
		}
	}
	validRejection := false
	if state == "rejected" {
		var detail string
		code := jsonString(fields["code"])
		validRejection = saveNonNull(fields["detail"]) && json.Unmarshal(fields["detail"], &detail) == nil && oneOf(code, "unknownSession", "generationMismatch", "fenced", "held", "providerRefused", "spawnFailed", "invalidAction", "requiresReplacement", "alreadyResolved", "unknownRequest", "interrupted", "capacity", "stale")
	}
	if switchStopUncertain(&receipt, commandID) {
		// A stop may return before its provider reader can publish the
		// requested termination event. Reconcile this same command and
		// generation using the event; never send another stop.
		confirmed, err := waitRequestedStopEvent(ctx, attachment.host, attachment.epoch, *row)
		if err != nil || !confirmed {
			attachment.stopped = true
			if err != nil {
				return receipt, err
			}
			return receipt, ErrProviderTerminationPending
		}
	} else if idErr != nil || actual != commandID || parseErr != nil || !validTerminal || kind != "completed" {
		if idErr != nil || actual != commandID || parseErr != nil || (!validRejection && !validTerminal) {
			attachment.stopped = true
		} else if err = clearRefusedSwitchStop(context.WithoutCancel(ctx), conn, *row, switchStopIntent{Command: commandID, Instance: row.RuntimeInstance, Session: row.RuntimeSessionID, Generation: row.Generation}); err != nil {
			attachment.stopped = true
			return receipt, err
		}
		return receipt, errors.New("provider termination is not confirmed")
	}
	// Once termination is confirmed, no command may reuse this attachment even
	// if a storage error leaves the durable link requiring reconciliation.
	attachment.stopped = true
	a.switchStopCommand = commandID
	if agent != nil {
		prepared := runtimeipc.AgentProvisioning{Descriptor: agent.Descriptor}
		if err = runtimeipc.RetireAgentIngress(context.WithoutCancel(ctx), a.stream, attachment.epoch, agent.Root, a.taskID, prepared, agent.Evidence); err != nil {
			return receipt, errors.New("agent ingress lease retirement requires reconciliation")
		}
		attachment.agentEvidence = nil
	}
	// Any later read or persistence failure must retain the confirmed stop
	// for replay and reconciliation under the original command identity.
	a.switchStopConfirmed = true
	// A confirmed stop drains the provider's intake before recording its final
	// requested-termination event. Retire the link only if that is the sole
	// event produced since the durable cursor; any other event still needs replay.
	page, err = attachment.host.Events(context.WithoutCancel(ctx), attachment.epoch, cursor, 0)
	if err != nil {
		return receipt, err
	}
	last, err := validateStablePage(*row, page)
	if err != nil {
		return receipt, err
	}
	if len(page.Events) != 1 || last != page.HighWater {
		a.switchStopConfirmed = true
		return receipt, ErrSwitchReplayPending
	}
	envelope, err := strictFields(page.Events[0], "event")
	if err != nil {
		return receipt, err
	}
	event, err := strictFields(envelope["event"], "kind", "reason")
	if err != nil || jsonString(event["kind"]) != "terminated" {
		return receipt, errors.New("stopped runtime has events requiring reconciliation")
	}
	reason, err := strictFields(event["reason"], "kind")
	if err != nil || jsonString(reason["kind"]) != "requested" {
		return receipt, errors.New("stopped runtime has events requiring reconciliation")
	}
	watched, err := hasStableResourceWatch(context.WithoutCancel(ctx), conn, *row)
	if err != nil {
		return receipt, err
	}
	if watched {
		a.switchStopConfirmed = true
		if a.resourceCleanup == nil || a.resourceCandidateCleanup == nil {
			return receipt, ErrSwitchReplayPending
		}
		// The confirmed host stop and retained switch intent fence this
		// generation. Retire all its reservations before deleting the link;
		// a crash or failed deletion can repeat these idempotent operations.
		cleanupCtx := context.WithoutCancel(ctx)
		if _, err = ProcessStableResourceStop(cleanupCtx, conn, *row, a.resourceCleanup, a.resourceCandidateCleanup); err != nil {
			return receipt, err
		}
		for {
			processed, e := ProcessNextStableResourceLifecycle(cleanupCtx, conn, *row, a.resourceCleanup, a.resourceCandidateCleanup)
			if e != nil {
				return receipt, e
			}
			if !processed {
				break
			}
		}
		state, e := LoadStableResourceTurn(cleanupCtx, conn, *row)
		if e != nil {
			return receipt, e
		}
		if state.Pending.Sequence != 0 || state.StopCleanupPending {
			return receipt, errors.New("resource lifecycle requires reconciliation")
		}
		if state.Phase == "open" {
			if e = a.resourceCleanup(row.SessionID, state.TurnID); e != nil {
				return receipt, e
			}
		}
		if e = cleanupStableResourceCandidates(cleanupCtx, conn, *row, "", true, a.resourceCandidateCleanup); e != nil {
			return receipt, e
		}
	}
	if a.stream != nil {
		if err = refreshSwitchSubmissionReceipts(context.WithoutCancel(ctx), conn, a.stream, *row); err != nil {
			return receipt, err
		}
	}
	if err = ensureSwitchCanRetireIntents(context.WithoutCancel(ctx), conn, a.taskID, row); err != nil {
		return receipt, err
	}
	if err = retireStableCheckpoint(context.WithoutCancel(ctx), conn, *row, commandID); err != nil {
		return receipt, err
	}
	return receipt, nil
}

func waitRequestedStopEvent(ctx context.Context, host StableRuntimeReader, epoch uint64, row StableLink) (bool, error) {
	wait, cancel := context.WithTimeout(ctx, time.Second)
	defer cancel()
	deadline, _ := wait.Deadline()
	ticker := time.NewTicker(10 * time.Millisecond)
	defer ticker.Stop()
	for {
		confirmed, err := confirmRequestedStopEvent(wait, host, epoch, row)
		// A socket dial can expire at the poll deadline before Done closes.
		// Treat it like the timer below so the same stop is reconciled.
		if errors.Is(err, context.DeadlineExceeded) && !time.Now().Before(deadline) {
			return false, ctx.Err()
		}
		if confirmed || err != nil {
			return confirmed, err
		}
		select {
		case <-wait.Done():
			return false, ctx.Err()
		case <-ticker.C:
		}
	}
}
