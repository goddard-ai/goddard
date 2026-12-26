package storage

import (
	"context"
	"encoding/json"
	"errors"
)

// CreateAutomationTask installs an ordinary task shell before provider launch.
// The caller owns the task lifecycle gate.
func (s *LiveSessions) CreateAutomationTask(ctx context.Context, run ExistingAutomationRun, project Project, workspace *string, now uint64) error {
	var model *string
	if run.Model != "" {
		model = &run.Model
	}
	config, err := json.Marshal(map[string]any{"type": "configuration", "configuration": map[string]any{
		"provider": run.Provider, "options": map[string]any{"mode": "ask", "model": model},
	}, "auto_route": false})
	if err != nil {
		return err
	}
	configText := string(config)
	columns := SessionColumns{ID: run.SessionID, ProjectID: project.ID, Title: run.Name, Provider: run.Provider, Model: model,
		Status: "idle", CreatedAt: now, UpdatedAt: now, TaskConfiguration: &configText, Workspace: workspace}
	shell, err := ProjectSession(columns)
	if err != nil {
		return err
	}
	delete(shell, "detail_loaded")
	raw, err := json.Marshal(shell)
	if err != nil {
		return err
	}
	var snapshot sessionFields
	if err := json.Unmarshal(raw, &snapshot); err != nil {
		return err
	}
	prepared, err := PrepareIndexedNewSessionWrite(columns, snapshot)
	if err != nil {
		return err
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
	var path string
	if err := conn.QueryRowContext(ctx, "SELECT path FROM projects WHERE id=? AND friend_peer_id IS NULL", project.ID).Scan(&path); err != nil {
		return err
	}
	if path != project.Path {
		return errors.New("automation project changed before task creation")
	}
	if err := prepared.Write(ctx, conn); err != nil {
		return err
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		return err
	}
	if err := conn.Close(); err != nil {
		return err
	}
	return s.publishCommittedSession(ctx, run.SessionID, false)
}
