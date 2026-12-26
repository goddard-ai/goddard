package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
)

// CreateAutomationTask installs an ordinary task shell before provider launch.
// The caller owns the task lifecycle gate.
func (s *LiveSessions) CreateAutomationTask(ctx context.Context, run ExistingAutomationRun, project Project, register bool, workspace *string, now uint64) error {
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
	inserted := false
	if register {
		// Another automation or desktop save may already have registered
		// this canonical path while the provider workspace was prepared.
		var existingID string
		err := conn.QueryRowContext(ctx, `SELECT id FROM projects WHERE path=? AND friend_peer_id IS NULL ORDER BY position LIMIT 1`, project.Path).Scan(&existingID)
		switch {
		case err == nil:
			project.ID = existingID
		case errors.Is(err, sql.ErrNoRows):
			_, err = conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at,temporary,starred,submissions_enabled)
				VALUES(?,?,?,(SELECT COALESCE(MAX(position)+1,0) FROM projects),?,0,0,0)`,
				project.ID, project.Name, project.Path, project.CreatedAt)
			if err != nil {
				return err
			}
			inserted = true
		default:
			return err
		}
	} else {
		var path string
		if err := conn.QueryRowContext(ctx, "SELECT path FROM projects WHERE id=? AND friend_peer_id IS NULL", project.ID).Scan(&path); err != nil {
			return err
		}
		if path != project.Path {
			return errors.New("automation project changed before task creation")
		}
	}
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
	if err := prepared.Write(ctx, conn); err != nil {
		return err
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		return err
	}
	if err := conn.Close(); err != nil {
		return err
	}
	if inserted {
		s.mu.Lock()
		s.projects = append(s.projects, cloneProject(project))
		s.mu.Unlock()
	}
	return s.publishCommittedSessionLocked(context.WithoutCancel(ctx), run.SessionID, false)
}
