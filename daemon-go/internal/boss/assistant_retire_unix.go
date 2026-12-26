//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// AssistantTerminalResult reads the last turn and its final visible answer
// from the same committed transcript snapshot.
const AssistantTerminalResult = `
	SELECT json_extract(d.data,'$.turns[#-1].status'), COALESCE((
		SELECT m.content FROM messages m WHERE m.session_id=d.session_id
			AND m.turn_id=json_extract(d.data,'$.turns[#-1].id')
			AND m.role='assistant' AND m.hidden=0 AND m.streaming=0
		ORDER BY m.position DESC LIMIT 1
	),'')
	FROM session_details d WHERE d.session_id=?
		AND json_extract(d.data,'$.turns[#-1].status') IN ('completed','failed')`

// RetireCompletedAssistant persists teardown intent, then settles the
// admission after the caller has retired its runtime and reservations.
func (l *PromptAuthorityLease) RetireCompletedAssistant(ctx context.Context, conn *sql.Conn, task, cause string, settle bool) (json.RawMessage, error) {
	if cause != "finished" && cause != "failed" {
		return nil, errors.New("invalid Boss Assistant expiry cause")
	}
	verify := func(ctx context.Context, conn *sql.Conn, _, entry json.RawMessage) error {
		var assistant struct {
			WorkGoal, SupervisorID string
			Cancelled              bool
			Ticket                 struct{ AssistantPrompt string }
		}
		if err := json.Unmarshal(entry, &assistant); err != nil {
			return err
		}
		if assistant.WorkGoal != "assistant" || assistant.Cancelled || assistant.Ticket.AssistantPrompt == "" {
			return errors.New("Boss Assistant is not eligible for retirement")
		}
		var status, answer string
		if err := conn.QueryRowContext(ctx, AssistantTerminalResult, task).Scan(&status, &answer); err != nil {
			return err
		}
		if (cause == "failed") != (status == "failed") {
			return errors.New("Boss Assistant verdict changed before retirement")
		}
		if status == "completed" && strings.TrimSpace(answer) != "" {
			var exists bool
			err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM messages
				WHERE id=? AND session_id=? AND role='assistant' AND turn_id IS NULL AND content=?
					AND json_extract(notice,'$.type')='bossAnswer' AND json_extract(notice,'$.prompt')=?)`,
				task, assistant.SupervisorID, answer, assistant.Ticket.AssistantPrompt).Scan(&exists)
			if err != nil {
				return err
			}
			if !exists {
				return errors.New("Boss Assistant answer has not been delivered")
			}
		}
		if settle {
			link, err := storage.LoadStableLink(ctx, conn, task)
			if err != nil {
				return err
			}
			if link != nil {
				return errors.New("Boss Assistant still owns a runtime")
			}
		}
		return nil
	}
	return l.changeActiveEmployeeStop(ctx, conn, task, verify, func(_ map[string]json.RawMessage, employee map[string]json.RawMessage) (bool, error) {
		state, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return false, err
		}
		var expiry struct{ Cause string }
		if continuityPresent(employee["expiry"]) {
			if err := json.Unmarshal(employee["expiry"], &expiry); err != nil {
				return false, err
			}
		}
		if !settle && state == "working" {
			employee["state"] = json.RawMessage(`"finishing"`)
			employee["expiry"], _ = json.Marshal(map[string]any{"cause": cause, "resumable": false, "parkedPrompts": 0})
			return true, nil
		}
		if expiry.Cause != cause || (state != "finishing" && state != "expired") {
			return false, errors.New("Boss Assistant is settling for another cause")
		}
		if state == "expired" || !settle {
			return false, nil
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return false, err
		}
		delete(ticket, "reservation")
		delete(ticket, "pendingReservation")
		delete(ticket, "blockedBy")
		employee["ticket"], _ = json.Marshal(ticket)
		employee["state"] = json.RawMessage(`"expired"`)
		employee["expired"] = json.RawMessage("true")
		employee["expiredAt"], _ = json.Marshal(time.Now().Unix())
		delete(employee, "queuedAt")
		return true, nil
	})
}
