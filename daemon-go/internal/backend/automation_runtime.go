package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// DispatchExistingAutomation uses the attached task's normal prompt path,
// holding its route while verifying the task is idle and still matches.
func (b *StableRuntimeBackend) DispatchExistingAutomation(ctx context.Context, run storage.ExistingAutomationRun) error {
	task := run.SessionID
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		return errors.New("automation target has no attached runtime")
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	b.mu.Lock()
	current := b.routes[task] == route
	b.mu.Unlock()
	if !current {
		return errors.New("automation target runtime was replaced")
	}
	row, columns, err := b.Sessions.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if columns.BossManaged || columns.ArchivedAt != nil || columns.Status != "idle" || columns.Provider != run.Provider ||
		(run.Model != "" && (columns.Model == nil || *columns.Model != run.Model)) {
		return errors.New("automation target is unavailable, busy, or configured differently")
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
		if (run.Status != "running" && run.Status != "pending") || run.Trigger != "manual" || run.SessionID == "" || run.MessageID == "" || run.TurnID == "" {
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
