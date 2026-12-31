//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// AuthorizeReport pins rotation state through the submission transaction.
// Reports survive the sender's retirement. Only the recipient must be live.
func (g *PromptAuthorityGate) AuthorizeReport(ctx context.Context, task string) (func(context.Context, *sql.Conn) error, func(), error) {
	lease, err := g.TryObserve()
	if errors.Is(err, ErrPromptAuthorityBusy) {
		return nil, nil, storage.ErrAgentQueueRetry
	}
	if err != nil {
		return nil, nil, err
	}
	check := func(ctx context.Context, conn *sql.Conn) error {
		role, _, err := ReadPromptRolesInTransaction(ctx, conn, task, task)
		if err != nil {
			return err
		}
		if role.BossPrincipal() {
			return lease.EnsureCoordinatorInTransaction(ctx, conn, task)
		}
		if !role.Employee {
			return ErrCoordinatorUnavailable
		}
		raw, _, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		state, err := continuityObject(raw)
		if err != nil {
			return err
		}
		employee, err := lookupAssignmentEmployee(state, task, false)
		if err != nil {
			return err
		}
		active, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return err
		}
		cancelled, err := bossBoolDefault(employee, "cancelled")
		if err != nil {
			return err
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return err
		}
		if expired || cancelled || !continuityPresent(employee["ticket"]) {
			return ErrCoordinatorUnavailable
		}
		if active == "dispatching" || active == "queued" {
			return storage.ErrAgentQueueRetry
		}
		if active != "working" {
			return ErrCoordinatorUnavailable
		}
		return nil
	}
	return check, lease.Close, nil
}
