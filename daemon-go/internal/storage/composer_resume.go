package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
)

// ComposerResume captures the session queue in the same transaction that
// transfers its agent messages into the employee's next admission.
type ComposerResume struct {
	Started bool
	Parked  []struct{ ID, Content string }
}

func ReadComposerResume(ctx context.Context, conn *sql.Conn, id string) (ComposerResume, error) {
	var out ComposerResume
	columns, err := querySessionColumns(ctx, conn, id)
	if err != nil {
		return out, err
	}
	if len(columns) != 1 || !columns[0].BossManaged {
		return out, errors.New("employee session is missing")
	}
	if workspace := columns[0].Workspace; workspace != nil {
		var data struct {
			Kind      string
			AdoptedBy *string `json:"adoptedBy"`
		}
		if err := json.Unmarshal([]byte(*workspace), &data); err != nil {
			return out, err
		}
		if data.AdoptedBy != nil {
			return out, errors.New("the employee's worktree was adopted; summon a fresh employee instead of resuming it")
		}
	}
	rows, err := loadDetailRowsInTransaction(ctx, conn, id)
	if err != nil || rows == nil {
		return out, err
	}
	restored, err := RestoreDetailText(rows)
	if err != nil {
		return out, err
	}
	detail, err := decodeDetailFields(restored)
	if err != nil {
		return out, err
	}
	projection, err := ProjectSession(columns[0])
	if err != nil {
		return out, err
	}
	raw, err := json.Marshal(projection)
	if err != nil {
		return out, err
	}
	var skeleton map[string]json.RawMessage
	if err = json.Unmarshal(raw, &skeleton); err != nil {
		return out, err
	}
	session, err := mergeSessionDetail(skeleton, detail, DecodeStoredMessages(rows.Messages))
	if err != nil {
		return out, err
	}
	out.Started = sessionStarted(session)
	queue, err := savedQueue(session)
	if err != nil {
		return out, err
	}
	for _, entry := range queue {
		fields, ok := decodeQueuedMessage(entry.raw)
		if !ok {
			return out, errors.New("invalid parked employee prompt")
		}
		if fields["source"] != nil {
			out.Parked = append(out.Parked, struct{ ID, Content string }{entry.id, fields["content"].(string)})
		}
	}
	return out, nil
}
