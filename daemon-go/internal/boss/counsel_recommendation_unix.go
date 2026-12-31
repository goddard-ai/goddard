//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type counselSource struct {
	SessionID string `json:"sessionId"`
	UpdatedAt uint64 `json:"updatedAt"`
}

func counselText(action planFields, key string, limit int) (string, error) {
	text, err := continuityRequired[string](action, key)
	if err != nil || strings.TrimSpace(text) == "" || utf8.RuneCountInString(text) > limit {
		return "", fmt.Errorf("Counsel %s must contain 1–%d characters", key, limit)
	}
	return strings.TrimSpace(text), nil
}

// Recommendation edits preserve unknown fields and retain dismissed records
// because a retry with identical evidence must not recreate a dismissed card.
func proposeCounsel(ctx context.Context, conn *sql.Conn, session string, records []planFields, action planFields, now uint64) ([]planFields, error) {
	title, err := counselText(action, "title", 160)
	if err != nil {
		return nil, err
	}
	reason, err := counselText(action, "reason", 2000)
	if err != nil {
		return nil, err
	}
	instruction, err := counselText(action, "instruction", 6000)
	if err != nil {
		return nil, err
	}
	ids, err := continuityRequired[[]string](action, "sources")
	if err != nil || len(ids) < 1 || len(ids) > 5 {
		return nil, errors.New("provide one to five source sessions")
	}
	replaces, err := optionalPlanUUID(action, "replaces")
	if err != nil {
		return nil, err
	}
	sources := make([]counselSource, len(ids))
	seen := map[string]bool{}
	for i, id := range ids {
		task, err := wireuuid.Normalize(id)
		if err != nil {
			return nil, err
		}
		if task == session {
			return nil, errors.New("Counsel's own suggestions are not source evidence")
		}
		if seen[task] {
			return nil, errors.New("Counsel source sessions must be distinct")
		}
		seen[task] = true
		sources[i].SessionID = task
		if err = conn.QueryRowContext(ctx, "SELECT updated_at FROM sessions WHERE id=?", task).Scan(&sources[i].UpdatedAt); err != nil {
			if errors.Is(err, sql.ErrNoRows) {
				return nil, fmt.Errorf("unknown Counsel source session %s", task)
			}
			return nil, err
		}
	}
	proposed := 0
	var previous planFields
	for _, record := range records {
		status, err := continuityRequired[string](record, "status")
		if err != nil {
			return nil, err
		}
		if status == "proposed" {
			proposed++
		}
		if replaces != "" {
			id, err := continuityUUID(record, "id")
			if err != nil {
				return nil, err
			}
			if id == replaces {
				if status != "proposed" && status != "later" {
					return nil, errors.New("only pending recommendations can be revised")
				}
				previous = record
				if status == "proposed" {
					proposed--
				}
			}
			continue
		}
		text, err := continuityRequired[string](record, "instruction")
		if err != nil {
			return nil, err
		}
		if text == instruction {
			old, err := continuityRequired[[]counselSource](record, "sources")
			if err != nil {
				return nil, err
			}
			if slices.Equal(sources, old) {
				return nil, nil
			}
		}
	}
	if replaces != "" && previous == nil {
		return nil, errors.New("unknown recommendation to revise")
	}
	if proposed >= 3 {
		return nil, errors.New("Counsel already has three pending recommendations; revise or resolve one first")
	}
	var anchor *string
	if session != "" {
		err = conn.QueryRowContext(ctx, "SELECT id FROM messages WHERE session_id=? ORDER BY position DESC LIMIT 1", session).Scan(&anchor)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return nil, err
		}
	}
	id, err := wireuuid.New()
	if err != nil {
		return nil, err
	}
	raw, err := json.Marshal(map[string]any{
		"id": id, "revision": 1, "title": title, "reason": reason, "instruction": instruction, "sources": sources,
		"status": "proposed", "createdAt": now, "updatedAt": now, "bossSessionId": nil, "completionEvidence": nil, "anchor": anchor, "deliveryError": nil, "approvedRevision": nil,
	})
	if err != nil {
		return nil, err
	}
	record, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	if previous != nil {
		if err = advanceRecommendation(previous, "dismissed", now); err != nil {
			return nil, err
		}
	}
	return append(records, record), nil
}

func advanceRecommendation(record planFields, status string, now uint64) error {
	revision, err := continuityRequired[uint64](record, "revision")
	if err != nil || revision == ^uint64(0) {
		return errors.New("invalid recommendation revision")
	}
	record["revision"], _ = json.Marshal(revision + 1)
	record["updatedAt"], _ = json.Marshal(now)
	record["status"], _ = json.Marshal(status)
	return nil
}

func currentRecommendation(records []planFields, action planFields) (planFields, string, error) {
	target, err := continuityUUID(action, "id")
	if err != nil {
		return nil, "", err
	}
	expected, err := continuityRequired[uint64](action, "expectedRevision")
	if err != nil {
		return nil, "", err
	}
	for _, record := range records {
		id, err := continuityUUID(record, "id")
		if err != nil {
			return nil, "", err
		}
		if id != target {
			continue
		}
		revision, err := continuityRequired[uint64](record, "revision")
		if err != nil || revision != expected {
			return nil, "", errors.New("recommendation changed; refresh before deciding")
		}
		status, err := continuityRequired[string](record, "status")
		return record, status, err
	}
	return nil, "", errors.New("unknown Counsel recommendation")
}

func saveRecommendations(state, counsel planFields, records []planFields) (json.RawMessage, error) {
	var err error
	counsel["recommendations"], err = json.Marshal(records)
	if err != nil {
		return nil, err
	}
	if _, err = incrementEnqueueCounter(counsel, "revision"); err != nil {
		return nil, err
	}
	state["counsel"], err = json.Marshal(counsel)
	if err != nil {
		return nil, err
	}
	if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
		return nil, err
	}
	return json.Marshal(state)
}

// CounselRecommendation binds source timestamps and the message anchor to
// the same SQLite snapshot as the advice. This path never delivers a message.
func (g *PromptAuthorityGate) CounselRecommendation(ctx context.Context, db *sql.DB, caller string, action planFields, fresh func() (json.RawMessage, error)) (json.RawMessage, error) {
	lease, err := g.TryObserve()
	if err != nil {
		return nil, err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	var result json.RawMessage
	err = queueAttemptTransaction(ctx, conn, func() error {
		raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		expected := &revision
		if len(raw) == 0 && caller == "" && fresh != nil {
			raw, err = fresh()
			if err != nil {
				return err
			}
			expected = nil
		}
		state, err := continuityObject(raw)
		if err != nil {
			return err
		}
		counsel, err := counselFields(state)
		if err != nil {
			return err
		}
		session, err := optionalPlanUUID(counsel, "sessionId")
		if err != nil {
			return err
		}
		if caller != "" && caller != session {
			return errors.New("only Counsel or the human can inspect or propose advice")
		}
		records, err := continuityRequired[[]planFields](counsel, "recommendations")
		if err != nil {
			return err
		}
		now := uint64(time.Now().Unix())
		switch string(action["type"]) {
		case `"propose"`:
			records, err = proposeCounsel(ctx, conn, session, records, action, now)
			if err != nil {
				return err
			}
			if records == nil {
				result = raw
				return nil
			}
		case `"complete"`:
			record, status, err := currentRecommendation(records, action)
			if err != nil {
				return err
			}
			if status != "sent" {
				return errors.New("only the current sent recommendation can be completed")
			}
			evidence, err := counselText(action, "evidence", 2000)
			if err != nil {
				return err
			}
			record["completionEvidence"], _ = json.Marshal(evidence)
			if err = advanceRecommendation(record, "completed", now); err != nil {
				return err
			}
		default:
			return errors.New("unknown Counsel recommendation operation")
		}
		result, err = saveRecommendations(state, counsel, records)
		if err != nil {
			return err
		}
		_, err = lease.SaveSnapshotInTransaction(ctx, conn, expected, result)
		return err
	})
	if err != nil {
		return nil, err
	}
	return result, nil
}
