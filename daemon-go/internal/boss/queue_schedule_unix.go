//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type QueuedDispatchResult struct {
	Admission QueueAdmissionAttempt
	Launch    QueueLaunchConfirmation
}

// DispatchQueuedEmployee processes one selected generation. The scheduler
// holds the employee lifecycle gate and lease for the duration. validate
// checks scheduler eligibility and runtime ownership in each lifecycle phase.
// accept owns provider delivery and verifyAcceptance checks the accepted runtime.
// The result preserves the admitted request even when its launch fails so the
// scheduler can reconcile its capacity and runtime ownership.
func (l *PromptAuthorityLease) DispatchQueuedEmployee(
	ctx context.Context, db *sql.DB, live *storage.LiveSessions, broker *resourcebroker.Broker,
	session string, generation uint64, revival bool, adopt PrepareDispatchAdoption,
	validate func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error,
	accept func(context.Context, string, string, storage.BossDispatchIdentity, func(context.Context, *sql.Conn) error) (*ChainWorkspaceEvidence, error),
	verifyAcceptance func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error,
) (QueuedDispatchResult, error) {
	var result QueuedDispatchResult
	if l == nil || ctx == nil || db == nil || live == nil || broker == nil || validate == nil || accept == nil || verifyAcceptance == nil {
		return result, errors.New("Boss queued dispatch is unavailable")
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return result, err
	}
	result.Admission, err = l.AttemptQueuedAdmission(ctx, conn, broker, session, generation, revival, validate)
	if err = errors.Join(err, conn.Close()); err != nil || !result.Admission.Dispatching {
		if result.Admission.Dispatching {
			result.Admission.ClaimNeedsReconciliation = true
		}
		return result, err
	}
	request := result.Admission.Request
	validateLaunch := func(ctx context.Context, conn *sql.Conn, state, employee json.RawMessage) error {
		current, err := BuildQueuedAdmission(state, employee)
		if err != nil {
			return err
		}
		if !reflect.DeepEqual(current, request) {
			return errors.New("Boss admission changed before launch")
		}
		fields, err := continuityObject(employee)
		if err != nil {
			return err
		}
		ticket, err := continuityObject(fields["ticket"])
		if err != nil {
			return err
		}
		reservation, err := continuityUUID(ticket, "reservation")
		if err != nil {
			return err
		}
		if reservation != request.Reservation {
			return errors.New("Boss dispatch reservation changed before launch")
		}
		return validate(ctx, conn, state, employee)
	}
	result.Launch, err = l.LaunchQueuedEmployee(ctx, db, live, request.Session, generation, result.Admission.Chain, revival, adopt, validateLaunch, accept, verifyAcceptance)
	if err != nil || result.Launch.TeardownRequired {
		result.Admission.ClaimNeedsReconciliation = true
	}
	return result, err
}
