package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
)

// CommitPlanApproval persists the planner badge and hidden handoff with
// the approved roster revision. The caller holds the task and Boss gates.
func (s *LiveSessions) CommitPlanApproval(ctx context.Context, task, file string, frozen, now uint64, legacy bool, report *BossReport, commit func(context.Context, *sql.Conn) error) error {
	row, cols, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if !cols.BossManaged || cols.Planning == nil || (!legacy && cols.ArchivedAt != nil) {
		return errors.New("planning session is unavailable")
	}
	marker := decodePlanning(*cols.Planning)
	if marker == nil || marker.PlanFile != file {
		return errors.New("planning session document changed")
	}
	marker.FinalizedAt = &frozen
	data, err := json.Marshal(marker)
	if err != nil {
		return err
	}
	text := string(data)
	cols.Planning = &text
	cols.UpdatedAt = now
	next := cloneSession(row)
	next["planning"] = data
	next["updated_at"], _ = json.Marshal(now)
	changes := []LiveSessionChange{{Expected: row, Candidate: next, Columns: cols}}
	if report != nil {
		target, chat, err := s.BeginSessionUpdate(ctx, report.Target)
		if err != nil {
			return err
		}
		if report.Sender != task || chat.ID == task || !chat.BossManaged || chat.ArchivedAt != nil || chat.ProjectID != cols.ProjectID || metadataBool(target, "incognito") || metadataBool(target, "quarantined") {
			return errors.New("Boss handoff target is unavailable")
		}
		queued, _, err := appendQueuedAgentMessage(target, report.ID, &report.Sender, report.Content, now, report.Trigger)
		if err != nil {
			return err
		}
		chat.UpdatedAt = now
		changes = append(changes, LiveSessionChange{Expected: target, Candidate: queued, Columns: chat})
	}
	return s.applySessionChanges(ctx, changes, nil, commit)
}
