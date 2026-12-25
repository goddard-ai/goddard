//go:build darwin || linux

package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// PrepareDispatchAdoption transfers an admitted workspace before the provider
// sees the prompt. It checks authorize inside the ownership transaction.
type PrepareDispatchAdoption func(context.Context, *PromptAuthorityLease, func(context.Context, *sql.Conn) error) (string, error)

// LaunchQueuedEmployee delivers a prepared generation and records acceptance.
// The caller retains the lifecycle gate for the entire operation. validate
// verifies the admitted reservation, employee, workspace and lifecycle.
// accept checks authorization in the prompt persistence transaction and returns
// only after provider acceptance, with actual workspace evidence
// when available. verifyAcceptance checks the accepted runtime's ownership in
// each confirmation transaction. Reconcile any post-acceptance errors before
// retrying, releasing the reservation, or changing runtime ownership.
func (l *PromptAuthorityLease) LaunchQueuedEmployee(
	ctx context.Context, db *sql.DB, live *storage.LiveSessions,
	session string, generation uint64, chain *ChainBinding, revival bool, adopt PrepareDispatchAdoption,
	validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error,
	accept func(context.Context, string, string, storage.BossDispatchIdentity, func(context.Context, *sql.Conn) error) (*ChainWorkspaceEvidence, error),
	verifyAcceptance func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error,
) (QueueLaunchConfirmation, error) {
	if validate == nil || accept == nil || verifyAcceptance == nil || (chain != nil && chain.Stale) {
		return QueueLaunchConfirmation{}, errors.New("Boss launch authority is unavailable")
	}
	id, err := wireuuid.Normalize(session)
	if err != nil {
		return QueueLaunchConfirmation{}, err
	}
	var preparedTicket, preparedEmployee json.RawMessage
	checkDispatch := func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
		actual, err := FindChainBinding(state, session)
		if err != nil {
			return err
		}
		if !sameChainOwner(actual, chain) || (actual != nil && (actual.ChainStatus != "starting" || actual.StepStatus != "starting" || actual.Terminal)) {
			return errors.New("Boss chain is not ready to launch")
		}
		return validate(ctx, conn, state, employee)
	}
	prompt, supervisor, err := l.PrepareQueuedLaunch(ctx, db, live, id, generation, revival, nil, func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
		fields, err := continuityObject(employee)
		if err != nil {
			return err
		}
		preparedTicket = fields["ticket"]
		preparedEmployee = append(json.RawMessage(nil), employee...)
		return checkDispatch(ctx, conn, state, employee)
	})
	if err != nil {
		return QueueLaunchConfirmation{}, err
	}
	authorize := func(ctx context.Context, conn *sql.Conn) error {
		current, err := l.transferredPromptsInTransaction(ctx, conn, id, generation, checkDispatch)
		if err != nil {
			return err
		}
		if !bytes.Equal(current.employee, preparedEmployee) {
			return errors.New("Boss employee changed before provider submission")
		}
		return nil
	}
	if adopt != nil && !revival {
		owner, err := adopt(ctx, l, authorize)
		if err != nil {
			return QueueLaunchConfirmation{NeedsReconciliation: true}, err
		}
		prompt = appendAdoptedWorktreeNotice(prompt, owner)
	}
	identity, err := ticketDispatchIdentity(preparedTicket)
	if err != nil {
		return QueueLaunchConfirmation{}, err
	}
	evidence, err := accept(ctx, prompt, supervisor, *identity, authorize)
	if err != nil {
		return QueueLaunchConfirmation{NeedsReconciliation: true}, err
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return QueueLaunchConfirmation{NeedsReconciliation: true}, err
	}
	defer conn.Close()
	result, err := l.ConfirmQueuedLaunch(ctx, conn, session, generation, chain, evidence, func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
		fields, err := continuityObject(employee)
		if err != nil {
			return err
		}
		if !bytes.Equal(fields["ticket"], preparedTicket) {
			return errors.New("Boss ticket changed after launch preparation")
		}
		return verifyAcceptance(ctx, conn, state, employee)
	})
	if err != nil {
		result.NeedsReconciliation = true
	}
	return result, err
}
