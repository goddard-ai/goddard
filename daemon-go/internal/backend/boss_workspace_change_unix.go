//go:build darwin || linux

package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

// The caller holds the task lifecycle through preparation and retirement.
func (b *StableRuntimeBackend) SetBossWorkspace(ctx context.Context, db *sql.DB, gate *boss.PromptAuthorityGate, broker *resourcebroker.Broker, caller, task, workspace string, base *string) error {
	if err := gate.SetQueuedWorkspace(ctx, db, caller, task, workspace, base); !errors.Is(err, boss.ErrLiveWorkspace) {
		return err
	}
	project, from, err := b.employeeCheckout(ctx, task)
	if err != nil {
		return err
	}
	move := boss.WorkspaceChange{Project: project, From: from, Path: project}
	if workspace == "worktree" {
		move.Base = strings.TrimSpace(*base)
		created, err := createWorkspaceWorktree(ctx, project, nil, &move.Base, false, nil)
		if err != nil {
			return err
		}
		move.Path, move.Name = created.Path, created.Name
	} else if project == from {
		return errors.New("employee already runs in the project's primary checkout")
	}
	if err = gate.BeginWorkspaceChange(ctx, db, caller, task, move); err != nil {
		if move.Name != "" {
			return fmt.Errorf("prepared worktree retained at %s: %w", move.Path, err)
		}
		return err
	}
	return b.FinishBossWorkspaceChange(ctx, db, gate, broker, task)
}

func (b *StableRuntimeBackend) employeeCheckout(ctx context.Context, task string) (string, string, error) {
	row, err := b.Sessions.Get(task)
	if err != nil {
		return "", "", err
	}
	var id string
	if json.Unmarshal(row["project_id"], &id) != nil {
		return "", "", errors.New("employee project is missing")
	}
	projects, _ := b.Sessions.CatalogSnapshot()
	for _, project := range projects {
		if project.ID == id && project.FriendPeerID == nil {
			root, err := canonicalExisting(project.Path)
			if err != nil {
				return "", "", err
			}
			from, err := savedRegisteredWorkspace(ctx, row["workspace"], root, root)
			return root, from, err
		}
	}
	return "", "", errors.New("employee project is unavailable")
}

// Verify both checkouts under the task lock before stopping the original
// provider. Recovery must not act on a stale scheduler snapshot.
func (b *StableRuntimeBackend) FinishBossWorkspaceChange(ctx context.Context, db *sql.DB, gate *boss.PromptAuthorityGate, broker *resourcebroker.Broker, task string) error {
	move, err := boss.PendingWorkspaceChange(ctx, db, task)
	if err != nil || move == nil {
		return err
	}
	project, from, err := b.employeeCheckout(ctx, task)
	if err != nil {
		return err
	}
	if project != move.Project || from != move.From {
		return errors.New("employee checkout changed before workspace move")
	}
	workspace := json.RawMessage(`{"kind":"local"}`)
	if move.Name != "" {
		workspace, err = json.Marshal(map[string]string{"kind": "worktree", "path": move.Path, "name": move.Name, "baseBranch": move.Base})
		if err != nil {
			return err
		}
	}
	to, err := savedRegisteredWorkspace(ctx, workspace, project, project)
	if err != nil {
		return err
	}
	if to != move.Path {
		return errors.New("prepared workspace path changed")
	}
	if err = b.StopBossProviderRuntime(ctx, task); err != nil {
		return err
	}
	for _, id := range []string{move.Held, move.Pending} {
		if id != "" {
			if err = broker.CancelPrepared(task, id); err != nil {
				return err
			}
		}
	}
	lease, err := gate.TryObserve()
	if err != nil {
		return err
	}
	defer lease.Close()
	err = b.Sessions.MoveBossWorkspace(ctx, task, project, from, workspace, func(ctx context.Context, conn *sql.Conn) error {
		return lease.FinishWorkspaceChangeInTransaction(ctx, conn, task, *move)
	})
	if err == nil && b.Hub != nil {
		b.Hub.BroadcastTaskStateChanged(nil)
	}
	return err
}
