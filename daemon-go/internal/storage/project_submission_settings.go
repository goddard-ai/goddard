package storage

import (
	"context"
	"database/sql"
	"errors"
)

// UpdateProjectSubmissionSettings changes one daemon-owned project preference.
// The caller supplies the resolved catalog identity and any scoped authority
// check, which runs under the same SQLite transaction as the write.
func (s *LiveSessions) UpdateProjectSubmissionSettings(ctx context.Context, id, path string, enabled *bool, branch *string, authorize func(context.Context, *sql.Conn) error) error {
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	index := -1
	var project Project
	for i, current := range s.projects {
		if current.ID == id && current.Path == path {
			index, project = i, cloneProject(current)
			break
		}
	}
	s.mu.Unlock()
	if index < 0 || s.db == nil {
		return errors.New("project is no longer registered")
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
	if authorize != nil {
		if err := authorize(ctx, conn); err != nil {
			return err
		}
	}
	var result sql.Result
	if enabled != nil {
		project.SubmissionsEnabled = *enabled
		result, err = conn.ExecContext(ctx, "UPDATE projects SET submissions_enabled=? WHERE id=? AND path=?", *enabled, id, path)
	} else {
		project.QABranch = clonePtr(branch)
		result, err = conn.ExecContext(ctx, "UPDATE projects SET qa_branch=? WHERE id=? AND path=?", branch, id, path)
	}
	if err != nil {
		return err
	}
	if touched, err := result.RowsAffected(); err != nil || touched != 1 {
		return errors.New("project is no longer registered")
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		return err
	}
	s.mu.Lock()
	s.projects[index] = project
	s.mu.Unlock()
	return nil
}
