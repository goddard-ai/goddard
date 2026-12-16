package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
)

// taskStateCommit is prepared from a detached catalog snapshot. The owner must
// plan session changes, archive cascades and cross-service retirement before
// calling commitTaskStateChanges. It publishes nothing before SQLite commits.
type taskStateCommit struct {
	expectedProjects  []Project
	projects          *projectSave
	created           []*newSessionSave
	discarded         []*newSessionSave
	cascadeCandidates map[string]sessionFields
	baselines         []*SessionWriteBaseline
}

func (p *taskStateCommit) write(ctx context.Context, conn *sql.Conn) error {
	if p == nil || p.projects == nil || conn == nil {
		return errors.New("task-state commit is not initialized")
	}
	if err := p.projects.write(ctx, conn); err != nil {
		return err
	}
	p.baselines = make([]*SessionWriteBaseline, len(p.created))
	for i, created := range p.created {
		if created == nil {
			return errors.New("invalid new session")
		}
		if created.write == nil {
			if !metadataBool(created.session, "incognito") {
				return errors.New("new session has no durable write")
			}
			p.baselines[i] = &SessionWriteBaseline{id: created.columns.ID, generation: created.columns.HistoryGeneration}
			continue
		}
		if metadataBool(created.session, "incognito") {
			return errors.New("incognito session has a durable write")
		}
		if err := created.write.Write(ctx, conn); err != nil {
			return err
		}
		baseline, err := sessionBaselineInTransaction(ctx, conn, created.columns.ID)
		if err != nil {
			return err
		}
		p.baselines[i] = baseline
	}
	return nil
}

func (s *LiveSessions) commitTaskStateChanges(ctx context.Context, changes []LiveSessionChange, removals []map[string]json.RawMessage, plan *taskStateCommit) error {
	if plan == nil {
		return errors.New("task-state commit is required")
	}
	return s.applySessionChangesWithTree(ctx, changes, removals, nil, "", true, nil, plan)
}
