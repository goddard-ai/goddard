//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// RetireAnsweredAssistant persists teardown intent, then settles the
// admission after the caller has retired its runtime and reservations.
func (l *PromptAuthorityLease) RetireAnsweredAssistant(ctx context.Context, conn *sql.Conn, task string, settle bool) (json.RawMessage, error) {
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
		var exists bool
		err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM messages
			WHERE id=? AND session_id=? AND role='assistant' AND turn_id IS NULL
				AND json_extract(notice,'$.type')='bossAnswer' AND json_extract(notice,'$.prompt')=?)`,
			task, assistant.SupervisorID, assistant.Ticket.AssistantPrompt).Scan(&exists)
		if err != nil {
			return err
		}
		if !exists {
			return errors.New("Boss Assistant answer has not been delivered")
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
			employee["expiry"] = json.RawMessage(`{"cause":"finished","resumable":false,"parkedPrompts":0}`)
			return true, nil
		}
		if expiry.Cause != "finished" || (state != "finishing" && state != "expired") {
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
