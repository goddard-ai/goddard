package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// liveUpdate is anchored to the SQLite snapshot from which the live session
// was hydrated. version advances for each accepted in-memory edit.
type liveUpdate struct {
	baseline      *SessionWriteBaseline
	columns       SessionColumns
	version       uint64
	dirty         bool
	reserved      bool
	cold          bool
	missingDetail bool
	ephemeral     bool
}

// BeginColdSessionUpdate captures a list-only session without decoding its
// detail. It can only be used for column-only changes or removals; workspace
// moves and transcript mutations must use the hydrated update path.
func (s *LiveSessions) BeginColdSessionUpdate(ctx context.Context, sessionKey string) (map[string]json.RawMessage, SessionColumns, error) {
	id, err := wireuuid.Normalize(sessionKey)
	if err != nil {
		return nil, SessionColumns{}, err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	if track := s.updates[id]; track != nil {
		snapshot, columns := cloneSession(s.sessions[id]), cloneColumns(track.columns)
		s.mu.Unlock()
		return snapshot, columns, nil
	}
	snapshot := cloneSession(s.sessions[id])
	s.mu.Unlock()
	if snapshot == nil {
		return nil, SessionColumns{}, sql.ErrNoRows
	}
	if sessionDetailLoaded(snapshot) {
		return nil, SessionColumns{}, ErrSessionWriteConflict
	}
	if s.db == nil {
		return nil, SessionColumns{}, errors.New("session database is unavailable")
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return nil, SessionColumns{}, err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN"); err != nil {
		return nil, SessionColumns{}, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	columns, err := querySessionColumns(ctx, conn, id)
	if err != nil {
		return nil, SessionColumns{}, err
	}
	if len(columns) != 1 {
		return nil, SessionColumns{}, sql.ErrNoRows
	}
	baseline, err := sessionBaselineInTransaction(ctx, conn, id)
	if err != nil {
		return nil, SessionColumns{}, err
	}
	projection, err := ProjectSession(columns[0])
	if err != nil {
		return nil, SessionColumns{}, err
	}
	encoded, err := json.Marshal(projection)
	if err != nil {
		return nil, SessionColumns{}, err
	}
	var stored sessionFields
	if err = json.Unmarshal(encoded, &stored); err != nil {
		return nil, SessionColumns{}, err
	}
	if !reflect.DeepEqual(snapshot, stored) {
		return nil, SessionColumns{}, ErrSessionWriteConflict
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return nil, SessionColumns{}, err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if !reflect.DeepEqual(s.sessions[id], snapshot) || s.updates[id] != nil {
		return nil, SessionColumns{}, ErrSessionWriteConflict
	}
	s.updates[id] = &liveUpdate{baseline: baseline, columns: cloneColumns(columns[0]), cold: true}
	return cloneSession(snapshot), cloneColumns(columns[0]), nil
}

// BeginSessionUpdate hydrates and tracks an existing cold session with columns
// and a baseline read from the same SQLite snapshot. A session already changed
// in memory is never replaced by the stored copy. The host must own the data
// directory and coordinate other session writers with this coordinator.
func (s *LiveSessions) BeginSessionUpdate(ctx context.Context, sessionKey string) (map[string]json.RawMessage, SessionColumns, error) {
	id, err := wireuuid.Normalize(sessionKey)
	if err != nil {
		return nil, SessionColumns{}, err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	var coldBaseline *SessionWriteBaseline
	var coldTrack *liveUpdate
	if track := s.updates[id]; track != nil {
		if !track.cold {
			snapshot, columns := cloneSession(s.sessions[id]), cloneColumns(track.columns)
			s.mu.Unlock()
			return snapshot, columns, nil
		}
		if track.dirty || track.reserved {
			s.mu.Unlock()
			return nil, SessionColumns{}, ErrSessionWriteConflict
		}
		baseline := *track.baseline
		coldBaseline = &baseline
		coldTrack = track
	}
	snapshot := cloneSession(s.sessions[id])
	s.mu.Unlock()
	if snapshot == nil {
		return nil, SessionColumns{}, sql.ErrNoRows
	}
	if s.db == nil {
		return nil, SessionColumns{}, errors.New("session database is unavailable")
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return nil, SessionColumns{}, err
	}
	hydrated, columns, baseline, err := loadSessionForUpdate(ctx, conn, snapshot)
	_ = conn.Close()
	if err != nil {
		return nil, SessionColumns{}, err
	}
	if coldBaseline != nil && coldBaseline.digest != baseline.digest {
		return nil, SessionColumns{}, ErrSessionWriteConflict
	}
	if sessionDetailLoaded(snapshot) {
		if !reflect.DeepEqual(snapshot, hydrated) {
			return nil, SessionColumns{}, ErrSessionWriteConflict
		}
	} else if coldBaseline == nil {
		// A cold live row can itself contain unsaved metadata. Do not bind it
		// to older database columns and later overwrite those live edits.
		projection, err := ProjectSession(columns)
		if err != nil {
			return nil, SessionColumns{}, err
		}
		encoded, err := json.Marshal(projection)
		if err != nil {
			return nil, SessionColumns{}, err
		}
		var stored sessionFields
		if err = json.Unmarshal(encoded, &stored); err != nil {
			return nil, SessionColumns{}, err
		}
		if !reflect.DeepEqual(snapshot, stored) {
			return nil, SessionColumns{}, ErrSessionWriteConflict
		}
	}
	if baseline.hasDetail {
		if _, err = PrepareExistingSessionWrite(columns, hydrated, baseline); err != nil {
			return nil, SessionColumns{}, err
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if !reflect.DeepEqual(s.sessions[id], snapshot) || s.updates[id] != coldTrack {
		return nil, SessionColumns{}, ErrSessionWriteConflict
	}
	s.sessions[id] = cloneSession(hydrated)
	s.updates[id] = &liveUpdate{baseline: baseline, columns: cloneColumns(columns), missingDetail: !baseline.hasDetail}
	return cloneSession(hydrated), cloneColumns(columns), nil
}

// TrackSessionForUpdate admits a hydrated session and its matching database
// baseline to the live coordinator. The host must obtain both from
// LoadSessionForUpdate and serialize admission with other state owners. It
// cannot replace a live session that changed since the supplied snapshot.
func (s *LiveSessions) TrackSessionForUpdate(snapshot map[string]json.RawMessage, columns SessionColumns, baseline *SessionWriteBaseline) error {
	id, err := sessionID(snapshot)
	if err != nil {
		return err
	}
	if !sessionDetailLoaded(snapshot) {
		return errors.New("cannot track unhydrated session")
	}
	if _, err = PrepareExistingSessionWrite(columns, snapshot, baseline); err != nil {
		return err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	defer s.mu.Unlock()
	if !reflect.DeepEqual(s.sessions[id], snapshot) || s.updates[id] != nil {
		return ErrSessionWriteConflict
	}
	copyBase := *baseline
	s.updates[id] = &liveUpdate{baseline: &copyBase, columns: cloneColumns(columns)}
	return nil
}

// LiveSessionChange carries one previously read live session and its replacement.
// Each session may appear only once in a staged batch.
type LiveSessionChange struct {
	Expected, Candidate map[string]json.RawMessage
	Columns             SessionColumns
	fromCold            bool
	certifyRoute        *StableLink // only a managed owner holding its task route may set this
	certifyEpoch        uint64
	bossQueueReceipt    bool // receipt writes Boss state and invalidates all checkpoint routes
	agentQueueOnly      bool // bounded detail and updated-at write for agent queue admission
	agentQueueCert      *agentPromptRouteCertification
	agentPromptSender   *agentPromptSenderEvidence // source metadata used in the provider input
}

// StageSessionUpdate stages a single tracked session change.
func (s *LiveSessions) StageSessionUpdate(expected, candidate map[string]json.RawMessage, columns SessionColumns) error {
	return s.StageSessionUpdates([]LiveSessionChange{{Expected: expected, Candidate: candidate, Columns: columns}})
}

// StageSessionUpdates validates every candidate before publishing any of them.
// The host supplies validated columns and coordinates other session owners.
// Staging and flushing are separate operations: a host requiring a single
// command-level transaction must exclude intervening flushes across both.
func (s *LiveSessions) StageSessionUpdates(changes []LiveSessionChange) error {
	type pending struct {
		id       string
		change   LiveSessionChange
		track    *liveUpdate
		baseline SessionWriteBaseline
		version  uint64
	}
	items := make([]pending, 0, len(changes))
	seen := make(map[string]bool, len(changes))
	for _, change := range changes {
		id, err := sessionID(change.Expected)
		if err != nil {
			return err
		}
		candidateID, err := sessionID(change.Candidate)
		if err != nil || candidateID != id {
			return errors.New("session identity mismatch")
		}
		if seen[id] {
			return errors.New("duplicate session in update batch")
		}
		seen[id] = true
		change.Expected = cloneSession(change.Expected)
		change.Candidate = cloneSession(change.Candidate)
		change.Columns = cloneColumns(change.Columns)
		items = append(items, pending{id: id, change: change})
	}
	s.mu.Lock()
	for i := range items {
		item := &items[i]
		item.track = s.updates[item.id]
		if item.track == nil || item.track.reserved || item.track.cold || item.track.missingDetail || item.track.ephemeral || !reflect.DeepEqual(s.sessions[item.id], item.change.Expected) {
			s.mu.Unlock()
			return ErrSessionWriteConflict
		}
		item.baseline, item.version = *item.track.baseline, item.track.version
	}
	s.mu.Unlock()
	for _, item := range items {
		if _, err := PrepareExistingSessionWrite(item.change.Columns, item.change.Candidate, &item.baseline); err != nil {
			return err
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.removalInProgress {
		for _, item := range items {
			if !reflect.DeepEqual(item.change.Expected["side_chat_of"], item.change.Candidate["side_chat_of"]) || !reflect.DeepEqual(item.change.Expected["archived_at"], item.change.Candidate["archived_at"]) || !reflect.DeepEqual(item.change.Expected["project_id"], item.change.Candidate["project_id"]) {
				return ErrSessionWriteConflict
			}
		}
	}
	for _, item := range items {
		if _, removed := s.removedProjects[jsonString(item.change.Candidate["project_id"])]; removed {
			return ErrSessionWriteConflict
		}
		track := s.updates[item.id]
		if track != item.track || track.reserved || track.version != item.version || track.baseline.digest != item.baseline.digest || !reflect.DeepEqual(s.sessions[item.id], item.change.Expected) {
			return ErrSessionWriteConflict
		}
	}
	for _, item := range items {
		track := s.updates[item.id]
		s.sessions[item.id] = item.change.Candidate
		track.columns = item.change.Columns
		track.version++
		track.dirty = true
	}
	return nil
}

// FlushSession persists the requested tracked session if dirty.
func (s *LiveSessions) FlushSession(ctx context.Context, sessionKey string) error {
	return s.FlushSessions(ctx, []string{sessionKey})
}

// FlushSessions persists the requested dirty tracked sessions in one SQLite
// transaction. Edits made during a write remain dirty; any error leaves every
// member pending. The host still owns Rust batch scheduling, new-session
// saves, cross-service transactions and generation-changing rewinds. Unknown
// or clean sessions are skipped; callers must validate their target set.
func (s *LiveSessions) FlushSessions(ctx context.Context, sessionKeys []string) error {
	ids := make([]string, 0, len(sessionKeys))
	seen := make(map[string]bool, len(sessionKeys))
	for _, key := range sessionKeys {
		id, err := wireuuid.Normalize(key)
		if err != nil {
			return err
		}
		if !seen[id] {
			ids = append(ids, id)
			seen[id] = true
		}
	}
	type batchItem struct {
		id       string
		snapshot sessionFields
		columns  SessionColumns
		baseline SessionWriteBaseline
		version  uint64
		prepared *ExistingSessionWrite
		next     *SessionWriteBaseline
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	items := make([]batchItem, 0, len(ids))
	for _, id := range ids {
		track := s.updates[id]
		if track != nil && track.dirty {
			items = append(items, batchItem{id: id, snapshot: cloneSession(s.sessions[id]), columns: cloneColumns(track.columns), baseline: *track.baseline, version: track.version})
		}
	}
	s.mu.Unlock()
	if len(items) == 0 {
		return nil
	}
	if s.db == nil {
		return errors.New("session database is unavailable")
	}
	for i := range items {
		item := &items[i]
		var err error
		item.prepared, err = PrepareExistingSessionWrite(item.columns, item.snapshot, &item.baseline)
		if err != nil {
			return err
		}
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	for i := range items {
		item := &items[i]
		if err = item.prepared.Write(ctx, conn); err != nil {
			return err
		}
		item.next, err = sessionBaselineInTransaction(ctx, conn, item.id)
		if err != nil {
			return err
		}
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, item := range items {
		track := s.updates[item.id]
		// Put, Remove, and tracking admission are excluded by writeMu.
		track.baseline = item.next
		if track.version == item.version {
			s.sessions[item.id] = item.prepared.Session()
			track.dirty = false
		}
	}
	return nil
}

// ApplySessionUpdates commits a command's tracked changes together. Candidates
// are not published until the transaction succeeds. Concurrent staged edits
// to the same sessions conflict while the command owns its reservation; other
// sessions remain available. The host must validate command-specific authority,
// metadata rules, and cross-service effects before calling this method.
func (s *LiveSessions) ApplySessionUpdates(ctx context.Context, changes []LiveSessionChange) error {
	return s.ApplySessionChanges(ctx, changes, nil)
}

// ApplySessionChanges atomically commits updates and removes tracked sessions.
// Each removal is an expected live snapshot; callers must validate the complete
// removal set and perform runtime, terminal, and other service cleanup.
func (s *LiveSessions) ApplySessionChanges(ctx context.Context, changes []LiveSessionChange, removals []map[string]json.RawMessage) error {
	return s.applySessionChanges(ctx, changes, removals, nil)
}

// applySessionChanges runs an optional transaction participant before commit;
// it must not mutate session rows, publish effects or acquire the live-session locks.
func (s *LiveSessions) applySessionChanges(ctx context.Context, changes []LiveSessionChange, removals []map[string]json.RawMessage, beforeCommit func(context.Context, *sql.Conn) error) error {
	return s.applySessionChangesWithTree(ctx, changes, removals, beforeCommit, "", false, nil, nil)
}

// ApplyTaskMetadataChanges also fences the full archive cascade against
// concurrent additions and metadata changes before committing its snapshot.
func (s *LiveSessions) ApplyTaskMetadataChanges(ctx context.Context, changes []LiveSessionChange, removals []map[string]json.RawMessage) error {
	return s.applySessionChangesWithTree(ctx, changes, removals, nil, "", true, nil, nil)
}

func (s *LiveSessions) applySessionChangesWithTree(ctx context.Context, changes []LiveSessionChange, removals []map[string]json.RawMessage, beforeCommit func(context.Context, *sql.Conn) error, removalRoot string, archiveCascade bool, projectRemoval *projectRemovalPlan, stateCommit *taskStateCommit, tryWrite ...bool) error {
	type item struct {
		id       string
		change   LiveSessionChange
		remove   bool
		track    *liveUpdate
		baseline SessionWriteBaseline
		prepared *ExistingSessionWrite
		columns  *SessionColumnBatch
		next     *SessionWriteBaseline
	}
	var certifyRoute *StableLink
	for _, change := range changes {
		if change.agentPromptSender != nil && (len(changes) != 1 || len(removals) != 0 || removalRoot != "" || archiveCascade || projectRemoval != nil || stateCommit != nil) {
			return errors.New("invalid agent prompt sender reservation")
		}
		if change.agentQueueCert != nil && !change.agentQueueOnly {
			return errors.New("invalid agent queue certification")
		}
		if change.agentQueueOnly && (len(changes) != 1 || len(removals) != 0 || beforeCommit == nil || change.certifyRoute != nil || removalRoot != "" || archiveCascade || projectRemoval != nil || stateCommit != nil) {
			return errors.New("invalid agent queue write")
		}
		if change.certifyRoute != nil {
			if certifyRoute != nil || len(changes) != 1 || len(removals) != 0 || beforeCommit == nil || removalRoot != "" || archiveCascade || projectRemoval != nil || stateCommit != nil {
				return errors.New("invalid managed route write")
			}
			copy := *change.certifyRoute
			id, err := sessionID(change.Expected)
			if err != nil || id != copy.SessionID || copy.Status != "live" {
				return errors.New("invalid managed route write")
			}
			certifyRoute = &copy
		}
	}
	items := make([]item, 0, len(changes)+len(removals))
	seen := make(map[string]bool, len(changes)+len(removals))
	for _, change := range changes {
		id, err := sessionID(change.Expected)
		if err != nil {
			return err
		}
		candidateID, err := sessionID(change.Candidate)
		if err != nil || candidateID != id {
			return errors.New("session identity mismatch")
		}
		if seen[id] {
			return errors.New("duplicate session in update batch")
		}
		seen[id] = true
		change.Expected = cloneSession(change.Expected)
		change.Candidate = cloneSession(change.Candidate)
		change.Columns = cloneColumns(change.Columns)
		items = append(items, item{id: id, change: change})
	}
	for _, snapshot := range removals {
		id, err := sessionID(snapshot)
		if err != nil {
			return err
		}
		if seen[id] {
			return errors.New("duplicate session in update batch")
		}
		seen[id] = true
		items = append(items, item{id: id, remove: true, change: LiveSessionChange{Expected: cloneSession(snapshot)}})
	}
	if len(items) == 0 && stateCommit == nil && projectRemoval == nil {
		return nil
	}
	if len(tryWrite) > 1 {
		return errors.New("invalid session write reservation")
	}
	if len(tryWrite) == 1 && tryWrite[0] {
		if !s.writeMu.TryLock() {
			return errAgentPromptGateBusy
		}
	} else {
		s.writeMu.Lock()
	}
	defer s.writeMu.Unlock()
	s.mu.Lock()
	if stateCommit != nil {
		if stateCommit.projects == nil {
			s.mu.Unlock()
			return errors.New("task-state project batch is required")
		}
		if !reflect.DeepEqual(s.projects, stateCommit.expectedProjects) {
			s.mu.Unlock()
			return ErrSessionWriteConflict
		}
		for _, project := range stateCommit.projects.projects {
			if _, removed := s.removedProjects[project.ID]; removed {
				s.mu.Unlock()
				return ErrSessionWriteConflict
			}
		}
		allCreated := append(append([]*newSessionSave{}, stateCommit.created...), stateCommit.discarded...)
		for _, created := range allCreated {
			if created == nil {
				s.mu.Unlock()
				return errors.New("invalid new session")
			}
			id, err := sessionID(created.session)
			if err != nil || id != created.columns.ID || seen[id] || s.sessions[id] != nil {
				s.mu.Unlock()
				return ErrSessionWriteConflict
			}
			if _, removed := s.removed[id]; removed {
				s.mu.Unlock()
				return ErrSessionWriteConflict
			}
			if _, removed := s.removedProjects[created.columns.ProjectID]; removed {
				s.mu.Unlock()
				return ErrSessionWriteConflict
			}
			seen[id] = true
		}
		// Cleanup used the pre-cascade catalog. A task created or moved into
		// a pruned project after planning must fence the whole transaction.
		if len(stateCommit.projects.pruned) > 0 {
			effective := make(map[string]sessionFields, len(s.sessions)+len(stateCommit.created))
			for id, session := range s.sessions {
				effective[id] = session
			}
			for _, item := range items {
				if !item.remove {
					effective[item.id] = item.change.Candidate
				}
			}
			for _, created := range allCreated {
				effective[created.columns.ID] = created.session
			}
			for id, candidate := range stateCommit.cascadeCandidates {
				effective[id] = candidate
			}
			for _, session := range effective {
				projectID, err := wireuuid.Normalize(metadataString(session, "project_id"))
				if err != nil {
					s.mu.Unlock()
					return ErrSessionWriteConflict
				}
				if _, pruned := stateCommit.projects.pruned[projectID]; pruned {
					s.mu.Unlock()
					return ErrSessionWriteConflict
				}
			}
		}
	}
	if projectRemoval != nil && projectRemoval.explicit {
		project := projectRemoval.project
		found := false
		for _, current := range s.projects {
			if current.ID == project.ID {
				found = reflect.DeepEqual(current, project)
				break
			}
		}
		ids := s.projectTreeLocked(project.ID)
		if !found || len(ids) != len(removals) {
			s.mu.Unlock()
			return ErrSessionWriteConflict
		}
		for _, id := range ids {
			if !seen[id] {
				s.mu.Unlock()
				return ErrSessionWriteConflict
			}
		}
	}
	if removalRoot != "" {
		current := s.sessionTreeLocked(removalRoot)
		if len(current) != len(removals) {
			s.mu.Unlock()
			return ErrSessionWriteConflict
		}
		for _, id := range current {
			if !seen[id] {
				s.mu.Unlock()
				return ErrSessionWriteConflict
			}
		}
		if projectRemoval != nil {
			projectID := jsonString(s.sessions[removalRoot]["project_id"])
			for _, project := range s.projects {
				if project.ID != projectID || !projectRemoval.store.isProjectlessPath(project.Path) {
					continue
				}
				used := false
				for id, session := range s.sessions {
					if !seen[id] && jsonString(session["project_id"]) == projectID {
						used = true
						break
					}
				}
				if !used {
					projectRemoval.project = cloneProject(project)
				}
				break
			}
		}
	}
	if archiveCascade {
		effective := make(map[string]sessionFields, len(s.sessions))
		for id, session := range s.sessions {
			effective[id] = session
		}
		if stateCommit != nil {
			for _, created := range stateCommit.created {
				effective[created.columns.ID] = created.session
			}
			for _, discarded := range stateCommit.discarded {
				effective[discarded.columns.ID] = discarded.session
			}
		}
		removedSet := make(map[string]bool, len(removals))
		for _, item := range items {
			if item.remove {
				removedSet[item.id] = true
			} else {
				effective[item.id] = item.change.Candidate
			}
		}
		if stateCommit != nil {
			for id, candidate := range stateCommit.cascadeCandidates {
				candidateID, err := sessionID(candidate)
				if err != nil || candidateID != id || !removedSet[id] {
					s.mu.Unlock()
					return ErrSessionWriteConflict
				}
				effective[id] = candidate
			}
			for _, discarded := range stateCommit.discarded {
				removedSet[discarded.columns.ID] = true
			}
		}
		expected := archivedDescendants(effective)
		if len(expected) != len(removedSet) {
			s.mu.Unlock()
			return ErrSessionWriteConflict
		}
		for id := range expected {
			if !removedSet[id] {
				s.mu.Unlock()
				return ErrSessionWriteConflict
			}
		}
	}
	for i := range items {
		v := &items[i]
		if !v.remove {
			if _, removed := s.removedProjects[jsonString(v.change.Candidate["project_id"])]; removed {
				s.mu.Unlock()
				return ErrSessionWriteConflict
			}
		}
		v.track = s.updates[v.id]
		if v.track == nil || v.track.reserved || !reflect.DeepEqual(s.sessions[v.id], v.change.Expected) {
			s.mu.Unlock()
			return ErrSessionWriteConflict
		}
		if v.change.agentQueueOnly {
			candidate := cloneSession(v.change.Expected)
			candidate["queued_messages"] = v.change.Candidate["queued_messages"]
			candidate["updated_at"] = v.change.Candidate["updated_at"]
			columns := cloneColumns(v.track.columns)
			columns.UpdatedAt = v.change.Columns.UpdatedAt
			if v.track.ephemeral || v.track.cold || v.track.missingDetail || !reflect.DeepEqual(candidate, v.change.Candidate) || !reflect.DeepEqual(columns, v.change.Columns) {
				s.mu.Unlock()
				return errors.New("invalid agent queue write")
			}
		}
		v.baseline = *v.track.baseline
	}
	var senderTrack *liveUpdate
	if len(changes) == 1 && changes[0].agentPromptSender != nil {
		evidence := changes[0].agentPromptSender
		if s.agentPromptSenderLocked(evidence.id) != *evidence {
			s.mu.Unlock()
			return ErrSessionWriteConflict
		}
		if !seen[evidence.id] {
			senderTrack = s.updates[evidence.id]
			if senderTrack != nil && senderTrack.reserved {
				s.mu.Unlock()
				return ErrSessionWriteConflict
			}
		}
	}
	for _, v := range items {
		v.track.reserved = true
	}
	if senderTrack != nil {
		senderTrack.reserved = true
	}
	if removalRoot != "" || archiveCascade || stateCommit != nil || projectRemoval != nil {
		s.removalInProgress = true
	}
	s.mu.Unlock()
	defer func() {
		s.mu.Lock()
		defer s.mu.Unlock()
		if removalRoot != "" || archiveCascade || stateCommit != nil || projectRemoval != nil {
			s.removalInProgress = false
		}
		for _, v := range items {
			v.track.reserved = false
		}
		if senderTrack != nil {
			senderTrack.reserved = false
		}
	}()
	if s.db == nil {
		return errors.New("session database is unavailable")
	}
	for i := range items {
		v := &items[i]
		if v.remove {
			continue
		}
		if v.track.ephemeral {
			private := metadataBool(v.change.Candidate, "incognito")
			if !sessionDetailLoaded(v.change.Candidate) || (metadataBool(v.change.Expected, "incognito") && !private) || (!private && (sessionStarted(v.change.Candidate) || metadataBool(v.change.Candidate, "boss_managed"))) {
				return errors.New("unpersisted session requires a private or draft save path")
			}
			continue
		}
		if v.track.missingDetail {
			if !sessionDetailLoaded(v.change.Candidate) || sessionStarted(v.change.Candidate) || metadataBool(v.change.Candidate, "boss_managed") {
				return errors.New("unpersisted session requires a draft save path")
			}
			continue
		}
		var err error
		if v.track.cold && !sessionDetailLoaded(v.change.Candidate) {
			id, idErr := sessionID(v.change.Candidate)
			columnID, columnErr := wireuuid.Normalize(v.change.Columns.ID)
			if idErr != nil || columnErr != nil || id != columnID || id != v.id || v.change.Columns.HistoryGeneration != v.baseline.generation {
				return ErrSessionWriteConflict
			}
			v.columns, err = PrepareSessionColumnBatch([]SessionColumnWrite{{Columns: v.change.Columns, DetailLoaded: false}}, false)
			if err != nil {
				return err
			}
			continue
		}
		if v.track.cold && (!v.change.fromCold || stateCommit == nil) {
			return errors.New("cold full save requires a verified task-state baseline")
		}
		v.prepared, err = prepareExistingSessionWrite(v.change.Columns, v.change.Candidate, &v.baseline, v.track.cold && v.change.fromCold && stateCommit != nil)
		if err != nil {
			return err
		}
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	var agentQueueCert *agentPromptRouteCertification
	if len(changes) == 1 && changes[0].agentQueueCert != nil {
		agentQueueCert = changes[0].agentQueueCert
		if err = agentQueueCert.begin(ctx, conn, agentQueueCert.source.link.SessionID, items[0].id); err != nil {
			return err
		}
	}
	cleanRoute := false
	if certifyRoute != nil {
		stored, err := LoadStableLink(ctx, conn, certifyRoute.SessionID)
		if err != nil {
			return err
		}
		if stored == nil || *stored != *certifyRoute {
			return errors.New("stable runtime attachment owner changed")
		}
		cleanRoute, err = daemonRouteCleanAtWriteStart(ctx, conn, *certifyRoute, changes[0].certifyEpoch, false)
		if err != nil {
			return err
		}
	}
	for i := range items {
		v := &items[i]
		if v.track.ephemeral {
			continue
		}
		if v.remove {
			current, checkErr := sessionBaselineInTransaction(ctx, conn, v.id)
			if errors.Is(checkErr, sql.ErrNoRows) {
				return ErrSessionWriteConflict
			}
			if checkErr != nil {
				return checkErr
			}
			if current.digest != v.baseline.digest {
				return ErrSessionWriteConflict
			}
			if err = recordStableResourceRemoval(ctx, conn, v.id); err != nil {
				return err
			}
			if err = deleteStoredSessionRows(ctx, conn, v.id); err != nil {
				return err
			}
			continue
		}
		if v.track.missingDetail {
			current, checkErr := sessionBaselineInTransaction(ctx, conn, v.id)
			if errors.Is(checkErr, sql.ErrNoRows) {
				return ErrSessionWriteConflict
			}
			if checkErr != nil {
				return checkErr
			}
			if current.digest != v.baseline.digest {
				return ErrSessionWriteConflict
			}
			if err = deleteStoredSessionRows(ctx, conn, v.id); err != nil {
				return err
			}
			continue
		}
		if v.change.agentQueueOnly {
			current, checkErr := sessionBaselineInTransaction(ctx, conn, v.id)
			if errors.Is(checkErr, sql.ErrNoRows) {
				return ErrSessionWriteConflict
			}
			if checkErr != nil {
				return checkErr
			}
			if current.digest != v.baseline.digest {
				return ErrSessionWriteConflict
			}
			result, writeErr := conn.ExecContext(ctx, `UPDATE session_details SET data=json_set(data,'$.queued_messages',json(?)) WHERE session_id=?`, string(v.change.Candidate["queued_messages"]), v.id)
			if writeErr != nil {
				return writeErr
			}
			if count, e := result.RowsAffected(); e != nil {
				return e
			} else if count != 1 {
				return ErrSessionWriteConflict
			}
			result, writeErr = conn.ExecContext(ctx, `UPDATE sessions SET updated_at=? WHERE id=?`, int64(v.change.Columns.UpdatedAt), v.id)
			if writeErr != nil {
				return writeErr
			}
			if count, e := result.RowsAffected(); e != nil {
				return e
			} else if count != 1 {
				return ErrSessionWriteConflict
			}
		} else if v.track.cold && v.prepared == nil {
			current, checkErr := sessionBaselineInTransaction(ctx, conn, v.id)
			if errors.Is(checkErr, sql.ErrNoRows) {
				return ErrSessionWriteConflict
			}
			if checkErr != nil {
				return checkErr
			}
			if current.digest != v.baseline.digest {
				return ErrSessionWriteConflict
			}
			written, writeErr := v.columns.Write(ctx, conn)
			if writeErr != nil {
				return writeErr
			}
			if len(written) != 1 {
				return ErrSessionWriteConflict
			}
		} else if err = v.prepared.Write(ctx, conn); err != nil {
			return err
		}
		v.next, err = sessionBaselineInTransaction(ctx, conn, v.id)
		if err != nil {
			return err
		}
	}
	if agentQueueCert != nil {
		if err = agentQueueCert.queueWritten(ctx, conn); err != nil {
			return err
		}
	}
	// A managed queue receipt can update the Boss roster, which must
	// invalidate even a previously clean route. Finish the session write
	// first and leave that later invalidation intact through commit.
	if cleanRoute && changes[0].bossQueueReceipt {
		if err = finishDaemonRouteWrite(ctx, conn, *certifyRoute, changes[0].certifyEpoch, false); err != nil {
			return err
		}
		cleanRoute = false
	}
	if beforeCommit != nil {
		if err = beforeCommit(ctx, conn); err != nil {
			return err
		}
	}
	if agentQueueCert != nil {
		if err = agentQueueCert.finish(ctx, conn); err != nil {
			return err
		}
	}
	if cleanRoute {
		if err = finishDaemonRouteWrite(ctx, conn, *certifyRoute, changes[0].certifyEpoch, false); err != nil {
			return err
		}
	}
	if stateCommit != nil {
		if err := stateCommit.write(ctx, conn); err != nil {
			return err
		}
	}
	if projectRemoval != nil && projectRemoval.project.ID != "" {
		project := projectRemoval.project
		result, err := conn.ExecContext(ctx, `DELETE FROM projects WHERE id=? AND path=? AND NOT EXISTS (SELECT 1 FROM sessions WHERE project_id=?)`, project.ID, project.Path, project.ID)
		if err != nil {
			return err
		}
		if count, err := result.RowsAffected(); err != nil {
			return err
		} else if count != 1 {
			return ErrSessionWriteConflict
		}
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return err
	}
	s.mu.Lock()
	if stateCommit != nil {
		s.projects = make([]Project, len(stateCommit.projects.projects))
		for i, project := range stateCommit.projects.projects {
			s.projects[i] = cloneProject(project)
		}
		for i, created := range stateCommit.created {
			id := created.columns.ID
			s.order = append(s.order, id)
			s.sessions[id] = cloneSession(created.session)
			baseline := stateCommit.baselines[i]
			s.updates[id] = &liveUpdate{baseline: baseline, columns: cloneColumns(created.columns), ephemeral: created.write == nil}
		}
		for _, discarded := range stateCommit.discarded {
			s.removed[discarded.columns.ID] = struct{}{}
		}
	}
	if projectRemoval != nil && projectRemoval.project.ID != "" {
		if projectRemoval.explicit {
			s.removedProjects[projectRemoval.project.ID] = struct{}{}
		}
		for i, project := range s.projects {
			if project.ID == projectRemoval.project.ID {
				s.projects = append(s.projects[:i], s.projects[i+1:]...)
				break
			}
		}
	}
	if removalRoot != "" {
		s.removed[removalRoot] = struct{}{}
	}
	removed := make(map[string]bool, len(removals))
	for _, v := range items {
		if v.remove {
			s.removed[v.id] = struct{}{}
			delete(s.sessions, v.id)
			delete(s.updates, v.id)
			removed[v.id] = true
			continue
		}
		if v.track.missingDetail || v.track.ephemeral {
			s.sessions[v.id] = cloneSession(v.change.Candidate)
			v.track.missingDetail = false
			v.track.ephemeral = true
		} else if v.track.cold && v.prepared == nil {
			s.sessions[v.id] = cloneSession(v.change.Candidate)
		} else {
			s.sessions[v.id] = v.prepared.Session()
			v.track.cold = false
		}
		if !v.track.ephemeral {
			v.track.baseline = v.next
		}
		v.track.columns = v.change.Columns
		v.track.version++
		v.track.dirty = false
	}
	if len(removed) > 0 {
		order := s.order[:0]
		for _, id := range s.order {
			if !removed[id] {
				order = append(order, id)
			}
		}
		s.order = order
	}
	s.mu.Unlock()
	return nil
}

func deleteStoredSessionRows(ctx context.Context, conn *sql.Conn, id string) error {
	var hasACPState bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_acp_state')`).Scan(&hasACPState); err != nil {
		return err
	}
	if hasACPState {
		if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_acp_state WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	var hasTextCursors bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_codex_text_cursors')`).Scan(&hasTextCursors); err != nil {
		return err
	}
	if hasTextCursors {
		if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_codex_text_cursors WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	var hasCodexReasoningCursors bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_codex_reasoning_cursors')`).Scan(&hasCodexReasoningCursors); err != nil {
		return err
	}
	if hasCodexReasoningCursors {
		if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_codex_reasoning_cursors WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	var hasHistoricalPending bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_historical_reasoning_pending')`).Scan(&hasHistoricalPending); err != nil {
		return err
	}
	if hasHistoricalPending {
		if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_historical_reasoning_pending WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	var hasDaemonRoutes bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_daemon_routes')`).Scan(&hasDaemonRoutes); err != nil {
		return err
	}
	if hasDaemonRoutes {
		if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_daemon_routes WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	// A removed task cannot retain an unfinished read's route authority.
	var hasReadFences bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_read_ingress_fences')`).Scan(&hasReadFences); err != nil {
		return err
	}
	if hasReadFences {
		if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_read_ingress_fences WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	// Retain the ingress identity as a tombstone while removing prompt text
	// when either endpoint is deleted.
	var hasAgentPrompts bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_prompt_admissions')`).Scan(&hasAgentPrompts); err != nil {
		return err
	}
	if hasAgentPrompts {
		if _, err := conn.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome=? WHERE request_id IN (SELECT request_id FROM go_stable_agent_prompt_admissions WHERE source_task=? OR target_task=?)`, string(stableIngressPending), id, id); err != nil {
			return err
		}
		if _, err := conn.ExecContext(ctx, `UPDATE go_stable_agent_prompt_admissions SET subject_json='null' WHERE source_task=? OR target_task=?`, id, id); err != nil {
			return err
		}
	}
	// Keep the command identity as a tombstone while removing both the
	// original request and provider-facing attributed input.
	var hasAgentSteers bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_intents')`).Scan(&hasAgentSteers); err != nil {
		return err
	}
	if hasAgentSteers {
		if _, err := conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_intents SET subject_json='null',action_json='null',receipt_json=NULL,phase='redacted' WHERE source_task=? OR target_task=?`, id, id); err != nil {
			return err
		}
	}
	// Preserve admission identity as a tombstone, but remove deferred question
	// and rename payloads when their task is deleted. The caller owns the transaction.
	var hasAskAdmissions bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_ask_admissions')`).Scan(&hasAskAdmissions); err != nil {
		return err
	}
	if hasAskAdmissions {
		if _, err := conn.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome=? WHERE request_id IN (SELECT request_id FROM go_stable_ask_admissions WHERE task_id=?)`, string(stableIngressPending), id); err != nil {
			return err
		}
		if _, err := conn.ExecContext(ctx, `UPDATE go_stable_ask_admissions SET subject_json='null' WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	var hasAskCards bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_ask_cards')`).Scan(&hasAskCards); err != nil {
		return err
	}
	if hasAskCards {
		if _, err := conn.ExecContext(ctx, `UPDATE go_stable_ask_cards SET questions_json='null' WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	var hasRenameCards bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_rename_cards')`).Scan(&hasRenameCards); err != nil {
		return err
	}
	if hasRenameCards {
		if _, err := conn.ExecContext(ctx, `UPDATE go_stable_rename_cards SET payload_json='null' WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	var hasRenameRouteClaims bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_rename_route_claims')`).Scan(&hasRenameRouteClaims); err != nil {
		return err
	}
	if hasRenameRouteClaims {
		if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_rename_route_claims WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	var hasRenameIntents bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_rename_intents')`).Scan(&hasRenameIntents); err != nil {
		return err
	}
	if hasRenameIntents {
		if _, err := conn.ExecContext(ctx, `UPDATE go_stable_rename_intents SET option_id='redacted' WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	var hasAskAnswers bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_ask_answers')`).Scan(&hasAskAnswers); err != nil {
		return err
	}
	if hasAskAnswers {
		if _, err := conn.ExecContext(ctx, `UPDATE go_stable_ask_answers SET outcome_json='null' WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	var hasAskIntents bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_ask_answer_intents')`).Scan(&hasAskIntents); err != nil {
		return err
	}
	if hasAskIntents {
		if _, err := conn.ExecContext(ctx, `UPDATE go_stable_ask_answer_intents SET outcome_json='null' WHERE task_id=?`, id); err != nil {
			return err
		}
	}
	for _, query := range []string{
		`DELETE FROM sessions WHERE id=?`, `DELETE FROM session_details WHERE session_id=?`,
		`DELETE FROM messages WHERE session_id=?`, `DELETE FROM transcript_entries WHERE session_id=?`,
		`DELETE FROM transcript_payloads WHERE session_id=?`, `DELETE FROM transcript_turns WHERE session_id=?`,
		`DELETE FROM transcript_heads WHERE session_id=?`,
	} {
		if _, err := conn.ExecContext(ctx, query, id); err != nil {
			return err
		}
	}
	return nil
}

// archivedDescendants mirrors metadata planning on the current candidate set.
// The caller holds s.mu and has not yet released the membership write gate.
func archivedDescendants(sessions map[string]sessionFields) map[string]bool {
	children := make(map[string][]string)
	queue := make([]string, 0)
	for id, session := range sessions {
		if metadataPresent(session, "archived_at") {
			queue = append(queue, id)
		}
		if parent := metadataString(session, "side_chat_of"); parent != "" {
			children[parent] = append(children[parent], id)
		}
	}
	removed := make(map[string]bool)
	for i := 0; i < len(queue); i++ {
		for _, id := range children[queue[i]] {
			if !removed[id] {
				removed[id] = true
				queue = append(queue, id)
			}
		}
	}
	return removed
}
