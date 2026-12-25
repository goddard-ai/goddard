package storage

import (
	"context"
	"database/sql"
	"errors"
	"math"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// CompletedAgentAsk checks the exact card a reconnecting client still holds.
// It never treats a missing card or an answer intent alone as settlement.
func (a *ManagedStableAttachment) CompletedAgentAsk(ctx context.Context, card string) (bool, error) {
	id, err := wireuuid.Normalize(strings.TrimPrefix(card, "agent-ask-"))
	if err != nil || card != "agent-ask-"+id {
		return false, errors.New("invalid agent question identity")
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil {
		return false, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return false, errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped || attachment.live == nil || attachment.live.db == nil {
		return false, errors.New("stable runtime attachment is stopped")
	}
	owner, ok := a.owner.(*runtimeipc.SharedController)
	if !ok || owner == nil {
		return false, errors.New("agent question controller is unavailable")
	}
	namespace, instance := owner.Identity()
	live := attachment.live
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return false, err
	}
	defer conn.Close()
	row, err := LoadStableLink(ctx, conn, a.taskID)
	if err != nil {
		return false, err
	}
	if row == nil || *row != attachment.row || row.Namespace != namespace || row.RuntimeInstance != instance || row.Status != "live" {
		return false, errors.New("stable runtime attachment owner changed")
	}
	return completedStableAgentAsk(ctx, conn, *row, card)
}

// completedStableAgentAsk recognizes only an exact, non-redacted committed
// user answer bound to the current task, runtime link, card and receipt.
func completedStableAgentAsk(ctx context.Context, conn *sql.Conn, row StableLink, card string) (bool, error) {
	if row.Generation > math.MaxInt64 {
		return false, nil
	}
	var tables int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('go_stable_ask_admissions','go_stable_ask_hosts','go_stable_ask_cards','go_stable_ask_answer_intents','go_stable_ask_answers')`).Scan(&tables); err != nil {
		return false, err
	}
	if tables != 5 {
		return false, nil
	}
	var outcome string
	err := conn.QueryRowContext(ctx, `SELECT r.outcome FROM go_stable_ask_cards c
JOIN go_stable_ask_admissions a ON a.request_id=c.request_id AND a.task_id=c.task_id AND a.runtime_session_id=c.runtime_session_id AND a.generation=c.generation
JOIN go_stable_ask_hosts h ON h.request_id=c.request_id AND h.runtime_instance=c.runtime_instance
JOIN go_stable_ask_answer_intents i ON i.request_id=c.request_id AND i.task_id=c.task_id
JOIN go_stable_ask_answers z ON z.request_id=c.request_id AND z.task_id=c.task_id AND z.outcome_json=i.outcome_json
JOIN stable_runtime_receipts r ON r.request_id=c.request_id AND r.session_id=c.task_id AND r.generation=c.generation AND r.class=a.class AND r.outcome=z.outcome_json
JOIN stable_runtime_links l ON l.session_id=c.task_id AND l.namespace=h.namespace AND l.runtime_instance=h.runtime_instance AND l.runtime_session_id=c.runtime_session_id AND l.generation=c.generation AND l.status='live'
WHERE c.card_id=? AND c.task_id=? AND c.runtime_session_id=? AND c.generation=? AND c.runtime_instance=? AND h.namespace=? AND c.questions_json!='null' AND a.subject_json!='null'`, card, row.SessionID, row.RuntimeSessionID, int64(row.Generation), row.RuntimeInstance, row.Namespace).Scan(&outcome)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	return validRecoveredAgentAskIntent([]byte(outcome)), nil
}
