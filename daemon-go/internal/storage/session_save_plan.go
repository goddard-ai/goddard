package storage

import (
	"errors"
	"math"
)

// sessionSavePlan is only the session-merge portion of a task-state save.
// Its caller must coordinate project pruning, archive cascades and the other
// runtime owners before committing it alongside the project batch.
type sessionSavePlan struct {
	changes       []LiveSessionChange
	created       []*newSessionSave
	savedIDs      []string
	newlyArchived []string
	sessions      map[string]sessionFields
}

// planSessionSaves applies incoming rows in wire order, including duplicate
// IDs. The owner supplies detached snapshots and any cold transcript bases;
// resident sessions that need full-detail merging must already be hydrated.
func planSessionSaves(input *SessionSaveInput, residents, bases map[string]sessionFields, contexts map[string]sessionSaveContext, removed map[string]struct{}) (*sessionSavePlan, error) {
	if input == nil {
		return nil, errors.New("session save input is required")
	}
	working := make(map[string]sessionFields, len(residents))
	for id, session := range residents {
		actual, err := sessionID(session)
		if err != nil || actual != id {
			return nil, errors.New("invalid resident session")
		}
		working[id] = cloneSession(session)
	}
	cold := make(map[string]sessionFields, len(bases))
	for id, base := range bases {
		cold[id] = cloneSession(base)
	}
	tails := make(map[string]SessionSaveTail, len(input.Tails))
	for _, tail := range input.Tails {
		tails[tail.SessionID] = tail
	}
	plan := &sessionSavePlan{}
	order := []string{}
	touched := make(map[string]bool)
	for _, row := range input.Sessions {
		id, err := sessionID(row)
		if err != nil {
			return nil, err
		}
		if _, deleted := removed[id]; deleted {
			continue
		}
		candidate := cloneSession(row)
		if tail, exists := tails[id]; exists {
			delete(tails, id)
			candidate, err = spliceSavedTail(candidate, tail, working, cold)
			if err != nil {
				return nil, err
			}
		}
		existing, exists := working[id]
		if exists {
			candidate, accepted, err := mergeExistingSessionSave(existing, candidate, contexts[id])
			if err != nil {
				return nil, err
			}
			if !accepted {
				continue
			}
			managed := contexts[id].employee || contexts[id].managed || contexts[id].stable || metadataBool(existing, "boss_managed")
			if managed && !saveNonNull(existing["archived_at"]) && saveNonNull(candidate["archived_at"]) {
				plan.newlyArchived = append(plan.newlyArchived, id)
			}
			working[id] = candidate
		} else {
			if !sessionDetailLoaded(candidate) || !sessionStarted(candidate) {
				continue
			}
			// A later duplicate must not hide an invalid initial high-water mark.
			revision, err := saveUint(candidate, "metadata_revision")
			if err != nil || revision >= math.MaxInt64 {
				return nil, errors.New("invalid task metadata revision")
			}
			generation, err := saveUint(candidate, "history_generation")
			if err != nil || generation > math.MaxInt64 {
				return nil, errors.New("invalid task history generation")
			}
			working[id] = candidate
		}
		plan.savedIDs = append(plan.savedIDs, id)
		if !touched[id] {
			touched[id] = true
			order = append(order, id)
		}
	}
	for _, id := range order {
		candidate := working[id]
		if original, exists := residents[id]; exists {
			columns, err := sessionColumnsForSave(candidate)
			if err != nil {
				return nil, err
			}
			plan.changes = append(plan.changes, LiveSessionChange{Expected: cloneSession(original), Candidate: cloneSession(candidate), Columns: columns})
		} else {
			created, err := prepareNewSessionSave(candidate)
			if err != nil {
				return nil, err
			}
			if created == nil {
				return nil, errors.New("admitted session became a draft")
			}
			plan.created = append(plan.created, created)
		}
	}
	plan.sessions = working
	return plan, nil
}
