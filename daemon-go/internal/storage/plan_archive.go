package storage

import (
	"context"
	"encoding/json"
	"fmt"
	"reflect"
)

// PlanningArchiveDue keeps the periodic check independent of transcript size.
func (s *LiveSessions) PlanningArchiveDue(task, file string, approved, now uint64) bool {
	if now < approved || now-approved < 3600 {
		return false
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	row := s.sessions[task]
	if !metadataBool(row, "boss_managed") || metadataPresent(row, "side_chat_of") || metadataPresent(row, "archived_at") {
		return false
	}
	marker := decodePlanning(string(row["planning"]))
	return marker != nil && marker.PlanFile == file && marker.FinalizedAt != nil && *marker.FinalizedAt == approved
}

// ArchivePlanningSessions uses the same side-chat cascade and write fences
// as an explicit archive. The caller rechecks the roster under the Boss gate
// and holds all task lifecycle gates through the retirement callback.
func (s *LiveSessions) ArchivePlanningSessions(ctx context.Context, tasks []string, now uint64, retire func([]string, func() error) error) error {
	edit, err := DecodeTaskMetadataEdit(json.RawMessage(fmt.Sprintf(`{"type":"archive","archived_at":%d}`, now)))
	if err != nil {
		return err
	}
	updates := make([]TaskMetadataUpdate, 0, len(tasks))
	for _, task := range tasks {
		updates = append(updates, TaskMetadataUpdate{SessionID: task, Edit: edit})
	}
	_, sessions := s.MetadataSnapshot()
	plan, err := PlanTaskMetadataBatch(TaskMetadataContext{Sessions: sessions, Now: func() uint64 { return now }}, updates)
	if err != nil {
		return err
	}
	if len(plan.NewlyArchived) != len(tasks) {
		return ErrSessionWriteConflict
	}
	original := make(map[string]sessionFields, len(sessions))
	for _, row := range sessions {
		original[jsonString(row["id"])] = row
	}
	next := make(map[string]sessionFields, len(plan.Sessions))
	for _, row := range plan.Sessions {
		next[jsonString(row["id"])] = row
	}
	var changes []LiveSessionChange
	var removals []sessionFields
	gone := append(plan.NewlyArchived, plan.CascadedIDs...)
	for _, task := range gone {
		row, cols, err := s.BeginColdSessionUpdate(ctx, task)
		if err != nil {
			return err
		}
		if !reflect.DeepEqual(row, original[task]) {
			return ErrSessionWriteConflict
		}
		candidate := next[task]
		if candidate == nil {
			if cols.BossManaged || cols.SideChatOf == nil {
				return ErrSessionWriteConflict
			}
			removals = append(removals, row)
			continue
		}
		if !cols.BossManaged || cols.Planning == nil || cols.SideChatOf != nil {
			return ErrSessionWriteConflict
		}
		cols, err = TaskMetadataColumns(cols, candidate)
		if err != nil {
			return err
		}
		changes = append(changes, LiveSessionChange{Expected: row, Candidate: candidate, Columns: cols})
	}
	return retire(gone, func() error { return s.ApplyTaskMetadataChanges(ctx, changes, removals) })
}
