package storage

import (
	"context"
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// RecordAcceptedUserSteer consumes a queued user submission only after the
// caller has verified provider acceptance and fenced runtime ownership.
// A false result leaves the queue intact when no turn is active.
func (s *LiveSessions) RecordAcceptedUserSteer(ctx context.Context, task, submissionID, message string, now, millis uint64) (bool, error) {
	id, err := wireuuid.Normalize(submissionID)
	if err != nil || id == "00000000-0000-0000-0000-000000000000" {
		return false, errors.New("invalid steer submission identity")
	}
	snapshot, columns, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return false, err
	}
	if !sessionDetailLoaded(snapshot) {
		return false, errors.New("task detail is unavailable")
	}
	columns, candidate, err := projectAcceptedUserSteer(columns, snapshot, id, message, "", nil, nil, now, millis)
	if err != nil || candidate == nil {
		return false, err
	}
	if err = s.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: columns}}); err != nil {
		return false, err
	}
	return true, nil
}

// Replay uses the product turn originally bound to the native delivery.
// A late confirmation must never be assigned to a newer running turn.
func projectAcceptedUserSteer(columns SessionColumns, snapshot sessionFields, id, message, boundTurn string, sender *string, report map[string]any, now, millis uint64) (SessionColumns, sessionFields, error) {
	var turns, messages []map[string]json.RawMessage
	if json.Unmarshal(snapshot["turns"], &turns) != nil || json.Unmarshal(snapshot["messages"], &messages) != nil {
		return columns, nil, errors.New("invalid task transcript")
	}
	if boundTurn == "" {
		if len(turns) == 0 || jsonString(turns[len(turns)-1]["status"]) != "running" {
			return columns, nil, nil
		}
		boundTurn = jsonString(turns[len(turns)-1]["id"])
	} else {
		found := false
		for _, t := range turns {
			if jsonString(t["id"]) == boundTurn {
				found = true
				break
			}
		}
		if !found {
			return columns, nil, errors.New("steer turn is missing")
		}
	}
	turn, err := wireuuid.Normalize(boundTurn)
	if err != nil {
		return columns, nil, errors.New("invalid active turn identity")
	}
	queue, err := savedQueue(snapshot)
	if err != nil {
		return columns, nil, err
	}
	var selected map[string]any
	kept := make([]json.RawMessage, 0, len(queue))
	for _, item := range queue {
		if item.id == id {
			if selected == nil {
				selected, _ = decodeQueuedMessage(item.raw)
			}
			continue
		}
		kept = append(kept, item.raw)
	}
	candidate := cloneSession(snapshot)
	candidate["queued_messages"], err = json.Marshal(kept)
	if err != nil {
		return columns, nil, err
	}
	matching := -1
	for i, stored := range messages {
		if jsonString(stored["id"]) == id {
			if jsonString(stored["role"]) != "user" || (saveNonNull(stored["turn_id"]) && jsonString(stored["turn_id"]) != turn) {
				return columns, nil, errors.New("steer message identity changed")
			}
			matching = i
			break
		}
	}
	already := matching >= 0 && jsonString(messages[matching]["turn_id"]) == turn && jsonString(messages[matching]["content"]) == message
	if !already {
		var target map[string]json.RawMessage
		if matching >= 0 {
			target = messages[matching]
		} else {
			target = map[string]json.RawMessage{}
			target["id"], _ = json.Marshal(id)
			target["created_at"], _ = json.Marshal(now)
			messages = append(messages, target)
		}
		if sender != nil {
			target["sent_by_task"], _ = json.Marshal(*sender)
		}
		if report != nil {
			target["hidden"] = json.RawMessage("true")
			target["report_trigger"], _ = json.Marshal(report)
		}
		target["role"], _ = json.Marshal("user")
		target["content"], _ = json.Marshal(message)
		target["turn_id"], _ = json.Marshal(turn)
		target["streaming"] = json.RawMessage("false")
		if selected != nil {
			for _, key := range []string{"display_content", "attachments", "atoms"} {
				if value, ok := selected[key]; ok {
					target[key], _ = json.Marshal(value)
				} else {
					delete(target, key)
				}
			}
		}
		candidate["messages"], err = json.Marshal(messages)
		if err != nil {
			return columns, nil, err
		}
		columns.UpdatedAt = now
		candidate["updated_at"], _ = json.Marshal(now)
		if report != nil {
			return columns, candidate, nil
		}
		columns.LastReplyAt = &now
		candidate["last_reply_at"], _ = json.Marshal(now)
		var activity *taskWorkActivity
		if saveNonNull(snapshot["work_activity"]) {
			activity = decodeWorkActivity(string(snapshot["work_activity"]))
			if activity == nil {
				return columns, nil, errors.New("invalid work activity")
			}
		}
		if activity == nil || activity.LandConflict == nil {
			at := millis
			if activity != nil {
				next := activity.At
				if next < math.MaxUint64 {
					next++
				}
				if next > at {
					at = next
				}
			}
			raw, _ := json.Marshal(map[string]any{"at": at, "landed": false})
			candidate["work_activity"] = raw
			value := string(raw)
			columns.WorkActivity = &value
		}
	}

	return columns, candidate, nil
}
