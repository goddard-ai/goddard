package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// DispatchExistingAutomation uses the attached task's normal prompt path,
// holding its route while verifying the task is idle and still matches.
func (b *StableRuntimeBackend) DispatchExistingAutomation(ctx context.Context, run storage.ExistingAutomationRun, resolve func(context.Context, string) (string, error)) error {
	task := run.SessionID
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		release, err := b.LockBossTaskLifecycles(ctx, task)
		if err != nil {
			return err
		}
		b.mu.Lock()
		route = b.routes[task]
		b.mu.Unlock()
		if route == nil {
			if run.Workspace != "existing" {
				err = b.prepareAutomationTask(ctx, run)
			}
			if err == nil {
				err = b.startExistingAutomationRuntime(ctx, run, resolve)
			}
			b.mu.Lock()
			route = b.routes[task]
			b.mu.Unlock()
		}
		release()
		if err != nil {
			return err
		}
		if route == nil {
			return errors.New("automation target runtime did not attach")
		}
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	b.mu.Lock()
	current := b.routes[task] == route
	b.mu.Unlock()
	if !current {
		return errors.New("automation target runtime was replaced")
	}
	row, _, err := b.existingAutomationSession(ctx, run)
	if err != nil {
		return err
	}
	var mode string
	if err := json.Unmarshal(row["runtime_mode"], &mode); err != nil {
		return err
	}
	raw, err := json.Marshal(map[string]any{"type": "prompt", "prompt": run.Prompt, "runtimeMode": mode, "turnId": run.TurnID, "messageId": run.MessageID})
	if err != nil {
		return err
	}
	_, err = b.handlePrompt(ctx, task, route.runtime, route, transport.Request{Command: raw}, "prompt", nil, false, false)
	return err
}

func (b *StableRuntimeBackend) existingAutomationSession(ctx context.Context, run storage.ExistingAutomationRun) (map[string]json.RawMessage, storage.SessionColumns, error) {
	row, columns, err := b.Sessions.BeginSessionUpdate(ctx, run.SessionID)
	if err != nil {
		return nil, columns, err
	}
	if columns.BossManaged || columns.ArchivedAt != nil || columns.Status != "idle" || columns.Provider != run.Provider ||
		(run.Model != "" && (columns.Model == nil || *columns.Model != run.Model)) {
		return nil, columns, errors.New("automation target is unavailable, busy, or configured differently")
	}
	return row, columns, nil
}

func (b *StableRuntimeBackend) startExistingAutomationRuntime(ctx context.Context, run storage.ExistingAutomationRun, resolve func(context.Context, string) (string, error)) error {
	if b.Start == nil || resolve == nil {
		return errors.New("automation target requires a stable runtime host")
	}
	// Reattach and replay any surviving runtime through the normal start path.
	row, columns, err := b.existingAutomationSession(ctx, run)
	if err != nil {
		return err
	}

	var cwd string
	projects, _ := b.Sessions.CatalogSnapshot()
	for _, project := range projects {
		if project.ID == columns.ProjectID && project.FriendPeerID == nil {
			cwd = project.Path
			break
		}
	}
	cwd, err = savedRegisteredWorkspace(ctx, row["workspace"], cwd, cwd)
	if err != nil {
		return err
	}
	var mode string
	if err := json.Unmarshal(row["runtime_mode"], &mode); err != nil {
		return err
	}
	binary, err := resolve(ctx, columns.Provider)
	if err != nil {
		return err
	}
	runtime, err := runtimeUUID()
	if err != nil {
		return err
	}
	_, err = b.startRuntime(ctx, run.SessionID, runtime, storage.StableAdmissionOptions{
		Provider: columns.Provider, Model: columns.Model, ReasoningEffort: columns.ReasoningEffort,
		Mode: mode, CWD: cwd, Binary: binary, ValidateConfiguration: true, AutomationNewTask: run.Workspace != "existing",
	}, false)
	return err
}

func (b *StableRuntimeBackend) prepareAutomationTask(ctx context.Context, run storage.ExistingAutomationRun) error {
	if !filepath.IsAbs(run.ProjectPath) {
		return errors.New("automation project path is unavailable")
	}
	target, err := canonicalExisting(run.ProjectPath)
	if err != nil {
		return err
	}
	if err := validRepoCWD(target); err != nil {
		return err
	}
	now := uint64(time.Now().Unix())
	projects, _ := b.Sessions.CatalogSnapshot()
	var project storage.Project
	for _, candidate := range projects {
		if candidate.FriendPeerID != nil || !filepath.IsAbs(candidate.Path) {
			continue
		}
		path, err := canonicalExisting(candidate.Path)
		if err == nil && path == target {
			project = candidate
			break
		}
	}
	register := project.ID == ""
	if register {
		id, err := runtimeUUID()
		if err != nil {
			return err
		}
		name := filepath.Base(target)
		if name == string(filepath.Separator) || name == "." {
			name = "Project"
		}
		project = storage.Project{ID: id, Path: target, Name: name, CreatedAt: now}
	}
	var workspace *string
	var worktreePath string
	if run.Workspace == "worktree" {
		if run.BaseBranch == nil || strings.TrimSpace(*run.BaseBranch) == "" {
			return errors.New("automation worktree requires a base branch")
		}
		name := "automation-" + run.ID
		created, err := createWorkspaceWorktree(ctx, target, &name, run.BaseBranch, false, nil)
		if err != nil {
			return err
		}
		raw, err := json.Marshal(map[string]string{"kind": "worktree", "path": created.Path, "name": created.Name, "baseBranch": *run.BaseBranch})
		if err != nil {
			return err
		}
		saved := string(raw)
		workspace = &saved
		worktreePath = created.Path
	}
	if err := b.Sessions.CreateAutomationTask(ctx, run, project, register, workspace, now); err != nil {
		if workspace != nil {
			return fmt.Errorf("created automation worktree %q requires reconciliation: %w", worktreePath, err)
		}
		return err
	}
	b.Hub.BroadcastTaskStateChanged(nil)
	return nil
}

// ReconcileRuns settles only runs with persisted terminal turn evidence.
// Pending records are never replayed into the provider after interruption.
func (b AutomationReads) ReconcileRuns(ctx context.Context, db *sql.DB) error {
	doc, err := b.Read()
	if err != nil {
		return err
	}
	for _, raw := range doc.Runs {
		var run storage.StoredAutomationRun
		if err := json.Unmarshal(raw, &run); err != nil {
			return err
		}
		if (run.Status != "running" && run.Status != "pending") || (run.Trigger != "manual" && run.Trigger != "scheduled" && run.Trigger != "webhook") || run.SessionID == "" || run.MessageID == "" || run.TurnID == "" {
			continue
		}
		var status string
		err := db.QueryRowContext(ctx, `SELECT json_extract(t.value,'$.status')
			FROM session_details d JOIN json_each(d.data,'$.turns') t
			JOIN messages m ON m.session_id=d.session_id AND m.turn_id=json_extract(t.value,'$.id')
			WHERE d.session_id=? AND m.id=? AND m.role='user' AND m.turn_id=?
				AND json_extract(t.value,'$.status') IN ('completed','failed','interrupted')`,
			run.SessionID, run.MessageID, run.TurnID).Scan(&status)
		if errors.Is(err, sql.ErrNoRows) {
			continue
		}
		if err != nil {
			return err
		}
		now := time.Now().Unix()
		run.UpdatedAt, run.FinishedAt = now, &now
		if status == "completed" {
			run.Status = "completed"
		} else {
			run.Status, run.Error = "failed", "automation provider turn "+status
		}
		if err := storage.UpdateStoredAutomationRun(b.Path, run, b.Publish); err != nil {
			return err
		}
	}
	return nil
}

func (b AutomationReads) acceptRun(id string, now time.Time, trigger, webhookKey string) (storage.ExistingAutomationRun, error) {
	var ids [3]string
	for i := range ids {
		id, err := runtimeUUID()
		if err != nil {
			return storage.ExistingAutomationRun{}, err
		}
		ids[i] = id
	}
	return storage.AcceptExistingAutomationRun(b.Path, id, ids[0], ids[1], ids[2], now, trigger, webhookKey, b.KnownTask, b.Publish)
}

func (b AutomationReads) dispatchRun(ctx context.Context, accepted storage.ExistingAutomationRun) error {
	run := accepted.StoredAutomationRun
	err := ctx.Err()
	if err == nil {
		err = b.Dispatch(ctx, accepted)
	}
	stamp := time.Now().Unix()
	run.UpdatedAt = stamp
	if err != nil {
		run.Status, run.Error, run.FinishedAt = "failed", err.Error(), &stamp
	} else {
		run.Status, run.StartedAt = "running", &stamp
	}
	return storage.UpdateStoredAutomationRun(b.Path, run, b.Publish)
}

// DispatchDue reconciles schedule occurrences against durable run history.
// It never dispatches a previously recorded occurrence.
func (b AutomationReads) DispatchDue(ctx context.Context, now time.Time) error {
	doc, err := b.Read()
	if err != nil || b.Dispatch == nil {
		return err
	}
	var result error
	for _, raw := range doc.Definitions {
		if ctx.Err() != nil {
			break
		}
		var entry struct {
			ID, Workspace string
			Enabled       bool
			NextRunAt     *int64
			Schedule      json.RawMessage
		}
		encoded, err := json.Marshal(raw)
		if err == nil {
			err = json.Unmarshal(encoded, &entry)
		}
		if err != nil {
			result = errors.Join(result, err)
			continue
		}
		if entry.Enabled && (entry.Workspace == "existing" || entry.Workspace == "local" || entry.Workspace == "worktree" || entry.Workspace == "") && len(entry.Schedule) != 0 &&
			(entry.NextRunAt == nil || *entry.NextRunAt <= now.Unix()) {
			run, err := b.acceptRun(entry.ID, now, "scheduled", "")
			if err == nil && run.Status == "pending" {
				err = b.dispatchRun(ctx, run)
			}
			result = errors.Join(result, err)
		}
	}
	return result
}
