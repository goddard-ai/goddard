//go:build darwin || linux

package startup

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
)

func deliverBossAssistantAnswers(ctx context.Context, db *sql.DB, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate) error {
	raw, revision, err := boss.ReadSnapshot(ctx, db)
	if err != nil || len(raw) == 0 {
		return err
	}
	var roster struct {
		SessionID string
		Employees []struct {
			SessionID, SupervisorID, State, WorkGoal string
			Cancelled                                bool
			Blocker                                  *json.RawMessage
			Ticket                                   struct{ AssistantPrompt string }
		}
	}
	if err := json.Unmarshal(raw, &roster); err != nil {
		return err
	}
	for _, employee := range roster.Employees {
		if employee.WorkGoal != "assistant" || employee.State != "working" || employee.Cancelled ||
			employee.Blocker != nil || employee.SupervisorID != roster.SessionID || employee.Ticket.AssistantPrompt == "" {
			continue
		}
		const answerQuery = `
			SELECT m.content FROM session_details d JOIN messages m ON m.session_id=d.session_id
				AND m.turn_id=json_extract(d.data,'$.turns[#-1].id')
			WHERE d.session_id=? AND json_extract(d.data,'$.turns[#-1].status')='completed'
				AND m.role='assistant' AND m.hidden=0 AND m.streaming=0
			ORDER BY m.position DESC LIMIT 1`
		var answer string
		err := db.QueryRowContext(ctx, answerQuery, employee.SessionID).Scan(&answer)
		if errors.Is(err, sql.ErrNoRows) || (err == nil && strings.TrimSpace(answer) == "") {
			continue
		}
		if err != nil {
			return err
		}
		err = func() error {
			lease, err := gate.TryObserve()
			if err != nil {
				return err
			}
			defer lease.Close()
			return runtime.PostBossAssistantAnswer(ctx, roster.SessionID, employee.SessionID, employee.Ticket.AssistantPrompt, answer, func(ctx context.Context, conn *sql.Conn) error {
				if err := lease.EnsureCoordinatorInTransaction(ctx, conn, roster.SessionID); err != nil {
					return err
				}
				_, current, err := boss.ReadSnapshotInTransaction(ctx, conn)
				if err != nil {
					return err
				}
				if current != revision {
					return errors.New("Boss roster changed before Assistant answer delivery")
				}
				var currentAnswer string
				if err := conn.QueryRowContext(ctx, answerQuery, employee.SessionID).Scan(&currentAnswer); err != nil {
					return err
				}
				if currentAnswer != answer {
					return errors.New("Boss Assistant answer changed before delivery")
				}
				return nil
			})
		}()
		if err != nil {
			return err
		}
	}
	return nil
}
