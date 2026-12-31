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
	if err := b.MemoryRecovery.CheckAdmission(task); err != nil {
		return err
	}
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
			err = b.startAutomationRuntime(ctx, run, resolve)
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

func (b *StableRuntimeBackend) startAutomationRuntime(ctx context.Context, run storage.ExistingAutomationRun, resolve func(context.Context, string) (string, error)) error {
	if b.Start == nil || resolve == nil {
		return errors.New("automation target requires a stable runtime host")
	}
	newTask := run.Workspace != "existing"
	var row map[string]json.RawMessage
	var columns storage.SessionColumns
	var err error
	if newTask {
		// Reject unavailable providers before creating a task or Git worktree.
		if validate := b.Start.ValidateLaunch; validate != nil {
			if err := validate(run.Provider); err != nil {
				return err
			}
		}
	} else {
		row, columns, err = b.existingAutomationSession(ctx, run)
		if err != nil {
			return err
		}
	}
	binary, err := resolve(ctx, run.Provider)
	if err != nil {
		return err
	}
	if newTask {
		if err := b.prepareAutomationTask(ctx, run); err != nil {
			return err
		}
		row, columns, err = b.existingAutomationSession(ctx, run)
		if err != nil {
			return err
		}
	}
	return b.startSavedRuntime(ctx, run.SessionID, row, columns, binary, newTask)
}

func (b *StableRuntimeBackend) startSavedRuntime(ctx context.Context, task string, row map[string]json.RawMessage, columns storage.SessionColumns, binary string, newTask bool) error {
	return b.launchSavedRuntime(ctx, task, row, columns, binary, newTask, false)
}

func (b *StableRuntimeBackend) launchSavedRuntime(ctx context.Context, task string, row map[string]json.RawMessage, columns storage.SessionColumns, binary string, newTask, bossReport bool) error {
	var cwd string
	projects, _ := b.Sessions.CatalogSnapshot()
	for _, project := range projects {
		if project.ID == columns.ProjectID && project.FriendPeerID == nil {
			cwd = project.Path
			break
		}
	}
	// Resolve a missing projectless directory before canonicalizing it.
	if err := b.ensureRuntimeDirectory(ctx, cwd); err != nil {
		return err
	}
	registered := cwd
	cwd, err := savedRegisteredWorkspace(ctx, row["workspace"], cwd, cwd)
	if err != nil {
		return err
	}
	var mode string
	if err := json.Unmarshal(row["runtime_mode"], &mode); err != nil {
		return err
	}
	runtime, err := runtimeUUID()
	if err != nil {
		return err
	}
	opts := storage.StableAdmissionOptions{
		Provider: columns.Provider, Model: columns.Model, ReasoningEffort: columns.ReasoningEffort,
		Mode: mode, CWD: cwd, Binary: binary, ValidateConfiguration: true, AutomationNewTask: newTask,
	}
	// Cold launches have no desktop start envelope. Rust resolves their
	// computer setting from the current daemon document.
	if b.Start != nil && b.Start.SavedComputerUse != nil {
		opts.ComputerUse, err = b.Start.SavedComputerUse()
		if err != nil {
			return err
		}
	}
	if err := restoreSavedLaunchOptions(&opts, row); err != nil {
		return err
	}
	if bossReport {
		// Keep the registered spelling for the coordinator ownership check
		// and launch, including macOS /var aliases. Boss chat never uses a worktree.
		var workspace struct{ Kind string }
		if raw := row["workspace"]; len(raw) != 0 && string(raw) != "null" && (json.Unmarshal(raw, &workspace) != nil || workspace.Kind != "local") {
			return errors.New("Boss report requires the local coordinator workspace")
		}
		opts.CWD = registered
		check, release, err := b.Start.AuthorizeBossChat(ctx, task, registered)
		if err != nil {
			return err
		}
		if release != nil {
			defer release()
		}
		if check == nil {
			return errors.New("Boss report launch requires active coordinator authority")
		}
		opts.BossAuthorize = check
		opts.BossCoordinator = true
	}
	_, err = b.startRuntime(ctx, task, runtime, opts, false)
	return err
}

func restoreSavedLaunchOptions(opts *storage.StableAdmissionOptions, row map[string]json.RawMessage) error {
	for field, dest := range map[string]**string{"service_tier": &opts.ServiceTier, "context_window": &opts.ContextWindow, "agent_preset": &opts.AgentPreset} {
		if raw := row[field]; len(raw) > 0 && json.Unmarshal(raw, dest) != nil {
			return errors.New("invalid saved runtime setting: " + field)
		}
	}
	return nil
}

func (b *StableRuntimeBackend) prepareAutomationTask(ctx context.Context, run storage.ExistingAutomationRun) error {
	now := uint64(time.Now().Unix())
	project, register, err := b.resolveTaskProject(run.ProjectPath, now)
	if err != nil {
		return err
	}
	target, err := canonicalExisting(run.ProjectPath)
	if err != nil {
		return err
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

// RecoverRuns settles runs left by a previous daemon before new dispatch can
// begin. A saved terminal turn takes precedence over a restart failure.
func (b AutomationReads) RecoverRuns(ctx context.Context, db *sql.DB) error {
	return b.reconcileRuns(ctx, db, true)
}

func (b AutomationReads) ReconcileRuns(ctx context.Context, db *sql.DB) error {
	return b.reconcileRuns(ctx, db, false)
}

func (b AutomationReads) reconcileRuns(ctx context.Context, db *sql.DB, restarting bool) error {
	doc, err := b.Read()
	if err != nil {
		return err
	}
	for _, raw := range doc.Runs {
		var run storage.StoredAutomationRun
		if err := json.Unmarshal(raw, &run); err != nil {
			return err
		}
		if run.Status != "running" && run.Status != "pending" {
			continue
		}
		var status string
		var completedAt sql.NullInt64
		err := sql.ErrNoRows
		if run.SessionID != "" && run.MessageID != "" && run.TurnID != "" {
			err = db.QueryRowContext(ctx, `SELECT json_extract(t.value,'$.status'), json_extract(t.value,'$.completed_at')
				FROM session_details d JOIN json_each(d.data,'$.turns') t
				JOIN messages m ON m.session_id=d.session_id AND m.turn_id=json_extract(t.value,'$.id')
				WHERE d.session_id=? AND m.id=? AND m.role='user' AND m.turn_id=?
					AND json_extract(t.value,'$.status') IN ('completed','failed','interrupted')`,
				run.SessionID, run.MessageID, run.TurnID).Scan(&status, &completedAt)
		}
		now := time.Now().Unix()
		switch {
		case err == nil && status == "completed":
			run.Status, run.Error = "completed", ""
		case err == nil:
			run.Status, run.Error = "failed", "automation provider turn "+status
		case !errors.Is(err, sql.ErrNoRows):
			return err
		case restarting:
			run.Status, run.Error = "failed", "the daemon restarted before the run finished; work will not be replayed"
			run.RefusalKey = "restart:interrupted"
		case run.Status == "running" && run.StartedAt != nil && now-*run.StartedAt > int64((24*time.Hour)/time.Second):
			run.Status, run.Error = "failed", "the run timed out waiting for the task"
			run.RefusalKey = "timeout"
		default:
			continue
		}
		run.UpdatedAt = now
		if completedAt.Valid {
			run.FinishedAt = &completedAt.Int64
		} else {
			run.FinishedAt = &now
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
	doc, err := b.Read()
	if err != nil {
		return err
	}
	pending := false
	for _, raw := range doc.Runs {
		var row storage.StoredAutomationRun
		if err := json.Unmarshal(raw, &row); err != nil {
			return err
		}
		if row.ID == run.ID {
			pending = row.Status == "pending"
			break
		}
	}
	if !pending {
		return nil
	}
	err = ctx.Err()
	if err == nil && accepted.Check != nil {
		result := runAutomationPrecheck(ctx, *accepted.Check)
		run.Precheck = &result
		if !result.Passed {
			now := time.Now().Unix()
			run.Status, run.Error = "skippedPrecheck", "automation precheck failed"
			run.UpdatedAt, run.FinishedAt = now, &now
			return storage.UpdateStoredAutomationRun(b.Path, run, b.Publish)
		}
	}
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

func (b *StableRuntimeBackend) resolveTaskProject(path string, now uint64) (storage.Project, bool, error) {
	if !filepath.IsAbs(path) {
		return storage.Project{}, false, errors.New("automation project path is unavailable")
	}
	target, err := canonicalExisting(path)
	if err != nil {
		return storage.Project{}, false, err
	}
	if err := validRepoCWD(target); err != nil {
		return storage.Project{}, false, err
	}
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
			return storage.Project{}, false, err
		}
		name := filepath.Base(target)
		if name == string(filepath.Separator) || name == "." {
			name = "Project"
		}
		project = storage.Project{ID: id, Path: target, Name: name, CreatedAt: now}
	}
	return project, register, nil
}
