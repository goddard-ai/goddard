package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// AssistantOriginInTransaction returns the latest visible human prompt in
// the coordinator's current running turn. The caller holds the reservation
// through the dependent admission write.
func AssistantOriginInTransaction(ctx context.Context, conn *sql.Conn, supervisor string) (string, error) {
	var id string
	err := conn.QueryRowContext(ctx, `
		SELECT m.id FROM session_details d
		JOIN sessions s ON s.id=d.session_id
		JOIN messages m ON m.session_id=d.session_id
			AND m.turn_id=json_extract(d.data,'$.turns[#-1].id')
		WHERE d.session_id=? AND s.boss_managed=1 AND s.archived_at IS NULL
			AND json_extract(d.data,'$.turns[#-1].status')='running'
			AND m.role='user' AND m.hidden=0 AND m.sent_by_task IS NULL
		ORDER BY m.position DESC LIMIT 1`, supervisor).Scan(&id)
	if errors.Is(err, sql.ErrNoRows) {
		return "", errors.New("an Assistant needs an originating user prompt in the active Boss turn")
	}
	if err != nil {
		return "", err
	}
	return wireuuid.Normalize(id)
}

func validateAssistantOrigin(ctx context.Context, conn *sql.Conn, state, queued json.RawMessage) error {
	var employee struct {
		WorkGoal, SupervisorID string
		Ticket                 struct{ AssistantPrompt string }
	}
	if err := json.Unmarshal(queued, &employee); err != nil {
		return err
	}
	if employee.WorkGoal != "assistant" {
		return nil
	}
	var roster struct{ SessionID string }
	if err := json.Unmarshal(state, &roster); err != nil {
		return err
	}
	if roster.SessionID == "" || roster.SessionID != employee.SupervisorID {
		return errors.New("only the active Boss chat can summon an Assistant")
	}
	id, err := AssistantOriginInTransaction(ctx, conn, roster.SessionID)
	if err != nil {
		return err
	}
	if id != employee.Ticket.AssistantPrompt {
		return errors.New("Assistant originating prompt changed before admission")
	}
	return nil
}
