//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
)

// ChainWorkspaceEvidence must describe the workspace and revision actually
// observed after launch, not the intended or requested checkout.
type ChainWorkspaceEvidence struct{ Revision, Workspace string }

// QueueLaunchConfirmation describes durable launch bookkeeping. A stale
// generation requires teardown of the runtime that just launched; an uncertain
// result requires reconciliation before teardown or another launch.
type QueueLaunchConfirmation struct {
	Working                 bool
	ChainObserved           bool
	ChainObservationPending bool
	TeardownRequired        bool
	NeedsReconciliation     bool
}

// ConfirmQueuedLaunch records a provider-accepted launch and, when available,
// its observed chain workspace. The caller retains the employee lifecycle gate
// and Boss lease through the entire operation. validate must read only, verify
// the complete Boss state, exact ticket and broker claim, provider acceptance,
// runtime ownership, and workspace evidence. The caller owns runtime cleanup,
// queued prompt draining, chain settlement and notifications. This is not
// production-ready until every relevant lifecycle operation shares that gate.
// On error, only NeedsReconciliation is authoritative. Do not repeat the
// provider launch or release its reservation until the result is reconciled.
func (l *PromptAuthorityLease) ConfirmQueuedLaunch(ctx context.Context, conn *sql.Conn, session string, generation uint64, chain *ChainBinding, evidence *ChainWorkspaceEvidence, validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error) (QueueLaunchConfirmation, error) {
	var result QueueLaunchConfirmation
	if l == nil || ctx == nil || conn == nil || validate == nil || (chain != nil && chain.Stale) {
		return result, errors.New("launch confirmation authority is unavailable")
	}
	marked := false
	err := queueAttemptTransaction(ctx, conn, func() error {
		var err error
		marked, err = l.transitionDispatchInTransaction(ctx, conn, session, generation, nil, "dispatching", "working", false, func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
			actual, err := FindChainBinding(state, session)
			if err != nil {
				return err
			}
			if !sameChainOwner(actual, chain) {
				return errors.New("chain ownership changed after launch")
			}
			if actual != nil && (actual.ChainStatus != "starting" || actual.StepStatus != "starting" || actual.Terminal) {
				return errors.New("chain is not starting")
			}
			return validate(ctx, conn, state, employee)
		}, func(ctx context.Context, conn *sql.Conn, state, employee planFields) error {
			if err := l.confirmPlanDelivery(ctx, conn, state, employee); err != nil {
				return err
			}
			// The transcript now owns this generation's accepted input. A
			// subsequent revival must not resend the prior launch envelope.
			ticket, err := continuityObject(employee["ticket"])
			if err != nil {
				return err
			}
			ticket["prompt"] = json.RawMessage(`""`)
			delete(ticket, "pendingPrompts")
			delete(ticket, "transferredPromptIds")
			delete(ticket, "workspaceMovedFrom")
			employee["ticket"], err = json.Marshal(ticket)
			return err
		})
		return err
	})
	if err != nil {
		result.NeedsReconciliation = true
		return result, err
	}
	if !marked {
		result.TeardownRequired = true
		return result, nil
	}
	result.Working = true
	if chain == nil {
		return result, nil
	}
	if evidence == nil {
		result.ChainObservationPending = true
		return result, nil
	}
	var observation ChainStartingObservation
	err = queueAttemptTransaction(ctx, conn, func() error {
		var err error
		observation, err = l.ObserveChainWorkingInTransaction(ctx, conn, session, generation, *chain, evidence.Revision, evidence.Workspace, validate)
		return err
	})
	if err != nil {
		result.NeedsReconciliation = true
		return result, err
	}
	if observation.ParentUnavailable {
		result.NeedsReconciliation = true
		return result, ErrChainParentUnavailable
	}
	result.ChainObserved = true
	return result, nil
}

func sameChainOwner(left, right *ChainBinding) bool {
	if left == nil || right == nil {
		return left == nil && right == nil
	}
	return !left.Stale && !right.Stale && left.ChainID == right.ChainID && left.AttemptID == right.AttemptID && left.DispatchID == right.DispatchID && left.DefinitionVersion == right.DefinitionVersion
}
