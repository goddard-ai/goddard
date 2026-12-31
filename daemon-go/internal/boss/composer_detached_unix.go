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
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// QueueDetachedEmployee resumes an idle assignment whose host has retired,
// e.g. after a permission change. The caller holds the task lifecycle and
// checked that no route owns the task. Re-enter admission because the former
// host can no longer anchor the assignment's resource claims.
func (l *PromptAuthorityLease) QueueDetachedEmployee(ctx context.Context, conn *sql.Conn, task string, input ControlPrompt, human bool) ([]string, error) {
	id, err := wireuuid.Normalize(input.ID)
	if err != nil {
		return nil, err
	}
	if strings.TrimSpace(input.Prompt) == "" || input.Delivery != "queue" && input.Delivery != "interrupt" || human && input.Sender != "" {
		return nil, errors.New("invalid detached employee prompt")
	}
	var stale []string
	err = queueAttemptTransaction(ctx, conn, func() error {
		if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
			return err
		}
		row, err := readLiveComposer(ctx, conn, task)
		if err != nil {
			return err
		}
		if row == nil {
			return errors.New("employee is no longer working")
		}
		grant, err := activeEmployeeAssignment(row.employee)
		if err != nil || grant == nil || continuityPresent(row.employee["resourceRelease"]) {
			return errors.New("employee assignment is unavailable")
		}
		if input.Sender != "" {
			if err = l.requireControl(ctx, conn, row.state, row.employee, input.Sender); err != nil {
				return err
			}
		}
		if err = storage.RequireRetiredRuntime(ctx, conn, task); err != nil {
			return err
		}
		var idle bool
		if err = conn.QueryRowContext(ctx, `SELECT s.status='idle' AND s.archived_at IS NULL AND coalesce(json_extract(d.data,'$.turns[#-1].status')!='running',1) FROM sessions s JOIN session_details d ON d.session_id=s.id WHERE s.id=? AND s.boss_managed=1`, task).Scan(&idle); err != nil {
			return err
		}
		if !idle {
			return storage.ErrAgentPromptScheduleUnavailable
		}
		session, err := storage.ReadComposerResume(ctx, conn, task)
		if err != nil {
			return err
		}
		if !session.Started {
			return errors.New("employee has not started")
		}
		delete(row.ticket, "pendingPrompts")
		stale, err = requeueEmployeeTicket(row.state, row.employee, row.ticket, task, input.Prompt, session, uint64(time.Now().Unix()), false)
		if err != nil {
			return err
		}
		input.ID = id
		row.ticket["humanInteraction"], _ = json.Marshal(human)
		return l.saveEmployeeReceipt(ctx, conn, row, input)
	})
	if err != nil {
		return nil, err
	}
	return stale, nil
}
