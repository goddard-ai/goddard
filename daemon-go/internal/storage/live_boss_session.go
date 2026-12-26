package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// PublishBossSession makes a committed Boss task visible to the live catalog
// and installs its write baseline. It does not overwrite an existing live
// session. The caller holds the task lifecycle gate.
func (s *LiveSessions) PublishBossSession(ctx context.Context, task string) error {
	return s.publishCommittedSession(ctx, task, true)
}

func (s *LiveSessions) publishCommittedSession(ctx context.Context, task string, bossManaged bool) error {
	if s == nil || s.db == nil {
		return errors.New("Boss session store is unavailable")
	}
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	return s.publishCommittedSessionLocked(ctx, id, bossManaged)
}

func (s *LiveSessions) publishCommittedSessionLocked(ctx context.Context, id string, bossManaged bool) error {
	s.mu.Lock()
	_, removed := s.removed[id]
	existing := s.sessions[id]
	s.mu.Unlock()
	if removed {
		return ErrSessionRemoved
	}
	if existing != nil {
		if metadataBool(existing, "boss_managed") != bossManaged {
			return ErrSessionWriteConflict
		}
		return nil
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	columns, err := querySessionColumns(ctx, conn, id)
	if err != nil {
		return err
	}
	if len(columns) != 1 {
		return sql.ErrNoRows
	}
	if columns[0].BossManaged != bossManaged {
		return errors.New("saved session authority differs from publication")
	}
	projection, err := ProjectSession(columns[0])
	if err != nil {
		return err
	}
	raw, err := json.Marshal(projection)
	if err != nil {
		return err
	}
	var skeleton sessionFields
	if err = json.Unmarshal(raw, &skeleton); err != nil {
		return err
	}
	snapshot, stored, baseline, err := loadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		return err
	}
	if !reflect.DeepEqual(columns[0], stored) || !baseline.hasDetail {
		return ErrSessionWriteConflict
	}
	if _, err = PrepareExistingSessionWrite(stored, snapshot, baseline); err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, removed := s.removedProjects[stored.ProjectID]; removed {
		return ErrSessionWriteConflict
	}
	s.sessions[id] = snapshot
	s.order = append(s.order, id)
	s.updates[id] = &liveUpdate{baseline: baseline, columns: stored}
	return nil
}

// RepairBossChatWorkspace restores the session's local workspace and project
// in both stored projections. The caller fences the Boss roster and runtime.
func (s *LiveSessions) RepairBossChatWorkspace(ctx context.Context, task, project string, now uint64, verify func(context.Context, *sql.Conn) error) error {
	current, columns, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if current == nil || !columns.BossManaged || verify == nil {
		return errors.New("Boss chat is unavailable for workspace repair")
	}
	candidate := cloneSession(current)
	candidate["project_id"], _ = json.Marshal(project)
	delete(candidate, "workspace")
	if columns.ArchivedAt != nil {
		if columns.ProjectID != project || saveNonNull(current["planning"]) {
			return errors.New("active Boss pointer does not name a Boss chat")
		}
		delete(candidate, "archived_at")
		columns.ArchivedAt = nil
		columns.UpdatedAt = max(columns.UpdatedAt, now)
		candidate["updated_at"], _ = json.Marshal(columns.UpdatedAt)
	}
	columns.ProjectID = project
	columns.Workspace = nil
	return s.applySessionChanges(ctx, []LiveSessionChange{{
		Expected: current, Candidate: candidate, Columns: columns,
	}}, nil, verify)
}
