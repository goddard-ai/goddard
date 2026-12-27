//go:build darwin || linux

package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// QueuedDispatchSession is prepared under the employee's runtime lifecycle
// lock. Release drops that lock. Settle reconciles uncertain claims and runtime
// outcomes before the scheduler considers another attempt for this employee.
type QueuedDispatchSession struct {
	Revival          bool
	Adopt            PrepareDispatchAdoption
	Validate         func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error
	Accept           func(context.Context, string, string, storage.BossDispatchIdentity, func(context.Context, *sql.Conn) error) (*ChainWorkspaceEvidence, error)
	VerifyAcceptance func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error
	Settle           func(context.Context, *PromptAuthorityLease, QueuedDispatchResult, error) error
	Release          func()
}

// RunQueuedDispatchPass attempts the current queue in Rust admission order.
// A blocked employee cannot prevent a later eligible employee from launching.
// Prepare may skip a candidate by returning nil. Candidate generations are
// revalidated after acquiring the lifecycle lock and Boss authority lease.
func (g *PromptAuthorityGate) RunQueuedDispatchPass(
	ctx context.Context, db *sql.DB, live *storage.LiveSessions, broker *resourcebroker.Broker,
	prepare func(context.Context, QueuedEmployeeCandidate) (*QueuedDispatchSession, error),
) (bool, error) {
	if g == nil || ctx == nil || db == nil || live == nil || broker == nil || prepare == nil {
		return false, errors.New("Boss queue scheduler is unavailable")
	}
	heads, err := g.readQueuedDispatchCandidates(ctx, db)
	if err != nil {
		return false, err
	}
	progressed := false
	var failures []error
	for _, head := range heads {
		if err := ctx.Err(); err != nil {
			return progressed, errors.Join(append(failures, err)...)
		}
		if !head.HasTicket {
			continue
		}
		working, err := g.DispatchQueueCandidate(ctx, db, live, broker, head, prepare)
		progressed = progressed || working
		if err != nil {
			failures = append(failures, fmt.Errorf("dispatch employee %s: %w", head.SessionID, err))
		}
	}
	return progressed, errors.Join(failures...)
}

func (g *PromptAuthorityGate) readQueuedDispatchCandidates(ctx context.Context, db *sql.DB) ([]QueuedEmployeeCandidate, error) {
	lease, err := g.TryObserve()
	if err != nil {
		return nil, err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	var heads []QueuedEmployeeCandidate
	err = queueAttemptTransaction(ctx, conn, func() error {
		var err error
		heads, err = lease.QueuedHeadsInTransaction(ctx, conn)
		return err
	})
	return heads, err
}

// DispatchQueueCandidate attempts one observed ticket under the same lifecycle,
// broker and generation checks used by a full queue pass.
func (g *PromptAuthorityGate) DispatchQueueCandidate(
	ctx context.Context, db *sql.DB, live *storage.LiveSessions, broker *resourcebroker.Broker,
	head QueuedEmployeeCandidate,
	prepare func(context.Context, QueuedEmployeeCandidate) (*QueuedDispatchSession, error),
) (bool, error) {
	session, err := prepare(ctx, head)
	if err != nil || session == nil {
		return false, err
	}
	if session.Release == nil {
		return false, errors.New("Boss employee lifecycle lock is unavailable")
	}
	defer session.Release()
	if session.Settle == nil || session.Validate == nil {
		return false, errors.New("Boss dispatch settlement is unavailable")
	}
	lease, err := g.TryObserve()
	if err != nil {
		return false, err
	}
	defer lease.Close()
	validate := func(ctx context.Context, conn *sql.Conn, state, record json.RawMessage) error {
		employee, err := continuityObject(record)
		if err != nil {
			return err
		}
		lifecycle, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return err
		}
		if lifecycle == "queued" && !bytes.Equal(head.Record, record) {
			return errors.New("Boss queue candidate changed before dispatch")
		}
		return session.Validate(ctx, conn, state, record)
	}
	result, dispatchErr := lease.DispatchQueuedEmployee(ctx, db, live, broker, head.SessionID, head.Generation, session.Revival, session.Adopt, validate, session.Accept, session.VerifyAcceptance)
	return result.Launch.Working, errors.Join(dispatchErr, session.Settle(ctx, lease, result, dispatchErr))
}
