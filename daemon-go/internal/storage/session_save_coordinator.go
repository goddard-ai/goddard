package storage

import (
	"context"
	"errors"
)

// preparedTaskStateSave owns detached planning data. The service owner must
// fence its runtime/Boss/terminal state around commit and perform retirement
// afterward; this coordinator only handles catalog and SQLite state.
type preparedTaskStateSave struct {
	projects     []Project
	projectBatch *projectSave
	sessions     *sessionSavePlan
	cascade      *sessionSaveCascade
	stableIDs    map[string]struct{}
}

func (s *LiveSessions) prepareTaskStateSave(ctx context.Context, input *SessionSaveInput, contexts map[string]sessionSaveContext, store *ProjectlessStore, now uint64) (*preparedTaskStateSave, error) {
	if input == nil {
		return nil, errors.New("task state save input is required")
	}
	s.mu.Lock()
	var projects []Project
	if s.projects != nil {
		projects = make([]Project, len(s.projects))
	}
	for i, project := range s.projects {
		projects[i] = cloneProject(project)
	}
	residents := make(map[string]sessionFields, len(s.sessions))
	for id, session := range s.sessions {
		residents[id] = cloneSession(session)
	}
	removedProjects := make(map[string]struct{}, len(s.removedProjects))
	for id := range s.removedProjects {
		removedProjects[id] = struct{}{}
	}
	removed := make(map[string]struct{}, len(s.removed))
	for id := range s.removed {
		removed[id] = struct{}{}
	}
	s.mu.Unlock()
	projectBatch, err := prepareProjectSave(projects, input.Projects, removedProjects)
	if err != nil {
		return nil, err
	}
	bases := make(map[string]*sessionSaveStoredBase)
	tailIDs := make(map[string]bool, len(input.Tails))
	for _, tail := range input.Tails {
		tailIDs[tail.SessionID] = true
	}
	readBase := func(id string) (*sessionSaveStoredBase, error) {
		if base := bases[id]; base != nil {
			return base, nil
		}
		resident := residents[id]
		if resident == nil || sessionDetailLoaded(resident) {
			return nil, errors.New("cold session save base is unavailable")
		}
		base, err := s.readSessionSaveStoredBase(ctx, resident)
		if err == nil {
			bases[id] = base
		}
		return base, err
	}
	for _, row := range input.Sessions {
		id, err := sessionID(row)
		if err != nil {
			return nil, err
		}
		if _, deleted := removed[id]; deleted {
			continue
		}
		resident := residents[id]
		if resident == nil || sessionDetailLoaded(resident) || !tailIDs[id] {
			continue
		}
		if _, err := readBase(id); err != nil {
			return nil, err
		}
	}
	tailBases := make(map[string]sessionFields, len(bases))
	for id, base := range bases {
		if base.baseline.hasDetail {
			tailBases[id] = base.session
		}
	}
	sessions, err := planSessionSavesWithHydration(input, residents, tailBases, contexts, removed, func(current sessionFields) (sessionFields, error) {
		id, err := sessionID(current)
		if err != nil {
			return nil, err
		}
		base, err := readBase(id)
		if err != nil {
			return nil, err
		}
		if !base.baseline.hasDetail {
			result := cloneSession(current)
			delete(result, "detail_loaded")
			return result, nil
		}
		return hydrateSessionSaveSnapshot(current, base.session)
	})
	if err != nil {
		return nil, err
	}
	sessions.storedBases = make(map[string]sessionSaveStoredBase, len(bases))
	for id, base := range bases {
		baseline := *base.baseline
		sessions.storedBases[id] = sessionSaveStoredBase{session: cloneSession(base.session), baseline: &baseline}
	}
	if err := projectBatch.pruneUnusedProjectless(store, sessions.sessions, now); err != nil {
		return nil, err
	}
	cascade, err := planSessionSaveCascade(sessions)
	if err != nil {
		return nil, err
	}
	return &preparedTaskStateSave{projects: projects, projectBatch: projectBatch, sessions: sessions, cascade: cascade}, nil
}

// commitTaskStateSave commits the planned storage work. The caller must hold
// any cross-service retirement gates required for the cascade and archive IDs.
func (s *LiveSessions) commitTaskStateSave(ctx context.Context, plan *preparedTaskStateSave) ([]sessionFields, error) {
	if plan == nil || plan.sessions == nil || plan.cascade == nil || plan.projectBatch == nil {
		return nil, errors.New("task state save plan is required")
	}
	changes, err := s.bindSessionSaveChanges(ctx, &sessionSavePlan{changes: plan.cascade.changes, storedBases: plan.cascade.storedBases})
	if err != nil {
		return nil, err
	}
	removals, err := s.bindSessionSaveCascade(ctx, plan.cascade)
	if err != nil {
		return nil, err
	}
	batch := &taskStateCommit{expectedProjects: plan.projects, projects: plan.projectBatch, created: plan.cascade.created, discarded: plan.cascade.discarded, cascadeCandidates: plan.cascade.candidates, expectedStableIDs: plan.stableIDs}
	if err := s.commitTaskStateChanges(ctx, changes, removals, batch); err != nil {
		return nil, err
	}
	removed := make(map[string]bool, len(plan.cascade.ids))
	for _, id := range plan.cascade.ids {
		removed[id] = true
	}
	reply := make([]sessionFields, 0, len(plan.sessions.savedIDs))
	for _, id := range plan.sessions.savedIDs {
		if removed[id] {
			continue
		}
		session, err := s.Get(id)
		if err != nil {
			return nil, err
		}
		if session != nil {
			reply = append(reply, session)
		}
	}
	return reply, nil
}
