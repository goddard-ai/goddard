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
	if s == nil || s.db == nil {
		return errors.New("Boss session store is unavailable")
	}
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	_, removed := s.removed[id]
	existing := s.sessions[id]
	s.mu.Unlock()
	if removed {
		return ErrSessionRemoved
	}
	if existing != nil {
		if !metadataBool(existing, "boss_managed") {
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
	if !columns[0].BossManaged {
		return errors.New("saved session is not Boss managed")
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
