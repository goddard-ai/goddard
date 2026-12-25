package boss

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ExpiredWorktreeOwnerInTransaction finds the current or retired employee who
// can release a worktree. The caller verifies the workspace and retry lineage
// under both lifecycle gates.
func ExpiredWorktreeOwnerInTransaction(ctx context.Context, conn *sql.Conn, owner string) (string, error) {
	id, err := wireuuid.Normalize(owner)
	if err != nil {
		return "", err
	}
	raw, _, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil {
		return "", err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return "", err
	}
	for _, group := range []string{"employees", "retiredEmployees"} {
		entries, err := continuityArray(state, group)
		if err != nil {
			return "", err
		}
		for _, raw := range entries {
			employee, err := continuityObject(raw)
			if err != nil {
				return "", err
			}
			current, err := continuityUUID(employee, "sessionId")
			if err != nil {
				return "", err
			}
			if current != id {
				continue
			}
			expired, err := bossEmployeeExpired(employee)
			if err != nil {
				return "", err
			}
			if !expired {
				return "", errors.New("Boss worktree owner is still active")
			}
			identity, err := continuityObject(employee["identity"])
			if err != nil {
				return "", err
			}
			return continuityRequired[string](identity, "name")
		}
	}
	return "", errors.New("Boss worktree owner is absent from the employee roster")
}
