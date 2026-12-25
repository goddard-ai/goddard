package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/renamecard"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// CompletedAgentRename checks whether the exact retained card has a durable,
// authenticated outcome. An answer intent by itself is not a settlement.
func (a *ManagedStableAttachment) CompletedAgentRename(ctx context.Context, card string) (bool, error) {
	id, err := wireuuid.Normalize(strings.TrimPrefix(card, "agent-rename-"))
	if err != nil || card != "agent-rename-"+id {
		return false, errors.New("invalid agent rename identity")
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
		return false, errors.New("agent rename controller is unavailable")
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
	return completedStableAgentRename(ctx, conn, *row, card)
}

func completedStableAgentRename(ctx context.Context, conn *sql.Conn, row StableLink, card string) (bool, error) {
	if row.Generation > math.MaxInt64 {
		return false, nil
	}
	var tables int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('go_stable_ask_admissions','go_stable_ask_hosts','go_stable_rename_cards','go_stable_rename_intents')`).Scan(&tables); err != nil || tables != 4 {
		return false, err
	}
	var subject, payload, option, outcome string
	var applied int64
	err := conn.QueryRowContext(ctx, `SELECT a.subject_json,c.payload_json,i.option_id,i.applied,r.outcome FROM go_stable_rename_cards c
JOIN go_stable_ask_admissions a ON a.request_id=c.request_id AND a.task_id=c.task_id AND a.runtime_session_id=c.runtime_session_id AND a.generation=c.generation
JOIN go_stable_ask_hosts h ON h.request_id=c.request_id AND h.runtime_instance=c.runtime_instance
JOIN go_stable_rename_intents i ON i.request_id=c.request_id AND i.task_id=c.task_id AND i.card_id=c.card_id
JOIN stable_runtime_receipts r ON r.request_id=c.request_id AND r.session_id=c.task_id AND r.generation=c.generation AND r.class=a.class
JOIN stable_runtime_links l ON l.session_id=c.task_id AND l.namespace=h.namespace AND l.runtime_instance=h.runtime_instance AND l.runtime_session_id=c.runtime_session_id AND l.generation=c.generation AND l.status='live'
WHERE c.card_id=? AND c.task_id=? AND c.runtime_session_id=? AND c.generation=? AND c.runtime_instance=? AND h.namespace=?`, card, row.SessionID, row.RuntimeSessionID, int64(row.Generation), row.RuntimeInstance, row.Namespace).Scan(&subject, &payload, &option, &applied, &outcome)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	var command struct{ Type, Title string }
	if json.Unmarshal([]byte(subject), &command) != nil || command.Type != "agentRenameSelf" {
		return false, nil
	}
	if _, err := renamecard.Validate(json.RawMessage(payload), card, command.Title); err != nil {
		return false, nil
	}
	var result struct {
		Outcome string `json:"outcome"`
		Detail  string `json:"detail"`
		Result  struct {
			Type string `json:"type"`
		} `json:"result"`
	}
	if json.Unmarshal([]byte(outcome), &result) != nil {
		return false, nil
	}
	return result.Outcome == "completed" && result.Result.Type == "ack" && (option == "once" || option == "always") && applied == 1 ||
		result.Outcome == "failed" && result.Detail == fmt.Sprintf("the rename to %q was declined", command.Title) && option == "deny" && applied == 0, nil
}
