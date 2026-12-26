package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// RecordWorkspaceLanding updates the source task's work activity and marks
// every task on the landed checkout. It leaves transcript and task cursors
// unchanged. The Git outcome is already authoritative when this runs.
func (s *LiveSessions) RecordWorkspaceLanding(ctx context.Context, task, checkout, outcome string, now time.Time) (bool, error) {
	switch outcome {
	case "landed", "alreadyLanded", "rebaseConflict", "submitted":
	default:
		return false, nil
	}
	task, err := wireuuid.Normalize(task)
	if err != nil {
		return false, err
	}
	if task == "00000000-0000-0000-0000-000000000000" {
		task = ""
	}
	for attempt := 0; ; attempt++ {
		changed, err := s.applyWorkspaceLanding(ctx, task, checkout, outcome, now)
		if !errors.Is(err, ErrSessionWriteConflict) || attempt == 4 {
			return changed, err
		}
		select {
		case <-ctx.Done():
			return false, ctx.Err()
		case <-time.After(5 * time.Millisecond):
		}
	}
}

func (s *LiveSessions) applyWorkspaceLanding(ctx context.Context, task, checkout, outcome string, now time.Time) (bool, error) {
	projects, sessions := s.CatalogSnapshot()
	localProjects := make(map[string]bool)
	for _, project := range projects {
		if project.Path == checkout {
			localProjects[project.ID] = true
		}
	}
	matches := func(session sessionFields) (bool, bool) {
		workspace, _ := decodeWorkspace(session["workspace"])
		if path, ok := workspace["path"].(string); ok {
			return path == checkout, true
		}
		return localProjects[metadataString(session, "project_id")], false
	}
	idNeedsUpdate := func(snapshot sessionFields, id string) (record, mark bool) {
		match, hasCheckout := matches(snapshot)
		if !match {
			return false, false
		}
		record = outcome != "alreadyLanded" && (task == id || task == "" && hasCheckout)
		mark = (outcome == "landed" || outcome == "alreadyLanded") && !saveNonNull(snapshot["landed_at"])
		return record, mark
	}
	var changes []LiveSessionChange
	for _, session := range sessions {
		id := metadataString(session.Projection, "id")
		record, mark := idNeedsUpdate(session.Projection, id)
		if !record && !mark {
			continue
		}
		snapshot, columns, err := s.BeginColdSessionUpdate(ctx, id)
		if errors.Is(err, sql.ErrNoRows) {
			continue
		}
		if err != nil {
			return false, err
		}
		record, mark = idNeedsUpdate(snapshot, id)
		if !record && !mark {
			continue
		}
		candidate := cloneSession(snapshot)
		if record {
			at := uint64(max(now.UnixMilli(), 0))
			if old := decodeWorkActivity(string(snapshot["work_activity"])); old != nil {
				at = max(at, min(old.At, math.MaxUint64-1)+1)
			}
			activity := taskWorkActivity{At: at, Landed: outcome == "landed" || outcome == "submitted"}
			if outcome == "rebaseConflict" {
				pending := "pending"
				activity.LandConflict = &pending
			}
			encoded, err := json.Marshal(activity)
			if err != nil {
				return false, err
			}
			raw := string(encoded)
			candidate["work_activity"], columns.WorkActivity = encoded, &raw
		}
		if mark {
			at := uint64(max(now.Unix(), 0))
			candidate["landed_at"], _ = json.Marshal(at)
			columns.LandedAt = &at
		}
		changes = append(changes, LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: columns})
	}
	if len(changes) == 0 {
		return false, nil
	}
	if err := s.ApplySessionUpdates(ctx, changes); err != nil {
		return false, err
	}
	return true, nil
}
