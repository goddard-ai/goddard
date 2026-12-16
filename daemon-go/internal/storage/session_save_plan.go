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
	storedBases   map[string]sessionSaveStoredBase
	residents     map[string]sessionFields
}

// planSessionSavesWithStoredBases binds every cold detail read to the same
// baseline later checked by bindSessionSaveChanges.
func planSessionSavesWithStoredBases(input *SessionSaveInput, residents map[string]sessionFields, bases map[string]*sessionSaveStoredBase, contexts map[string]sessionSaveContext, removed map[string]struct{}) (*sessionSavePlan, error) {
	snapshots := make(map[string]sessionFields, len(bases))
	captured := make(map[string]sessionSaveStoredBase, len(bases))
	for id, base := range bases {
		if base == nil || base.baseline == nil {
			return nil, errors.New("invalid stored session save base")
		}
		baseID, err := sessionID(base.session)
		if err != nil || baseID != id || base.baseline.id != id || !sessionDetailLoaded(base.session) {
			return nil, errors.New("stored session save base identity mismatch")
		}
		baseline := *base.baseline
		captured[id] = sessionSaveStoredBase{session: cloneSession(base.session), baseline: &baseline}
		if baseline.hasDetail {
			snapshots[id] = captured[id].session
		}
	}
	plan, err := planSessionSavesWithHydration(input, residents, snapshots, contexts, removed, func(current sessionFields) (sessionFields, error) {
		id, err := sessionID(current)
		if err != nil {
			return nil, err
		}
		base, ok := captured[id]
		if !ok {
			return nil, errors.New("stored session save base is required")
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
	plan.storedBases = captured
	return plan, nil
}

// hydrateSessionSaveSnapshot applies detached stored detail to the current
// cold row, preserving list changes made earlier in the same save.
func hydrateSessionSaveSnapshot(current, stored sessionFields) (sessionFields, error) {
	id, err := sessionID(current)
	if err != nil {
		return nil, err
	}
	storedID, err := sessionID(stored)
	if err != nil || storedID != id || !sessionDetailLoaded(stored) {
		return nil, errors.New("invalid stored session detail")
	}
	rows, err := savedObjects(stored, "messages")
	if err != nil {
		return nil, err
	}
	messages := make([]map[string]any, 0, len(rows))
	for _, row := range rows {
		message, ok := decodeEmbeddedMessage(mustMarshalSave(row))
		if !ok {
			return nil, errors.New("invalid stored session message")
		}
		messages = append(messages, message)
	}
	return mergeSessionDetail(current, stored, messages)
}

// planSessionSaves applies incoming rows in wire order, including duplicate
// IDs. The owner supplies detached snapshots and any cold transcript bases.
func planSessionSaves(input *SessionSaveInput, residents, bases map[string]sessionFields, contexts map[string]sessionSaveContext, removed map[string]struct{}) (*sessionSavePlan, error) {
	return planSessionSavesWithHydration(input, residents, bases, contexts, removed, nil)
}

// planSessionSavesWithHydration keeps cold snapshots cold until the merge calls
// hydrate. The owner must bind the resulting changes to matching live write
// baselines before commit and retry if the snapshot changes in the meantime.
func planSessionSavesWithHydration(input *SessionSaveInput, residents, bases map[string]sessionFields, contexts map[string]sessionSaveContext, removed map[string]struct{}, hydrate func(sessionFields) (sessionFields, error)) (*sessionSavePlan, error) {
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
	plan := &sessionSavePlan{residents: make(map[string]sessionFields, len(residents))}
	for id, session := range residents {
		plan.residents[id] = cloneSession(session)
	}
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
			var load func(sessionFields) (sessionFields, error)
			if hydrate != nil {
				load = func(current sessionFields) (sessionFields, error) {
					loaded, err := hydrate(cloneSession(current))
					if err == nil {
						loadedID, idErr := sessionID(loaded)
						if idErr != nil || loadedID != id {
							return nil, errors.New("hydrated session identity mismatch")
						}
						working[id] = cloneSession(loaded)
					}
					return loaded, err
				}
			}
			candidate, accepted, err := mergeExistingSessionSaveWithHydration(existing, candidate, contexts[id], load)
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
