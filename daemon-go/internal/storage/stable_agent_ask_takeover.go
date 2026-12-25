package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type recoveredAgentAsk struct {
	card      string
	questions json.RawMessage
	intent    json.RawMessage
}

// validRecoveredAgentAskIntent accepts only the canonical shape produced by
// the desktop reply path. The exact bytes are later checked at commit.
func validRecoveredAgentAskIntent(raw []byte) bool {
	var value map[string]any
	if json.Unmarshal(raw, &value) != nil || len(value) != 2 || value["outcome"] != "completed" {
		return false
	}
	result, ok := value["result"].(map[string]any)
	if !ok || len(result) != 2 || result["type"] != "agentAskResult" {
		return false
	}
	answer, ok := result["outcome"].(map[string]any)
	if !ok {
		return false
	}
	switch answer["type"] {
	case "cancelled":
		if len(answer) != 1 {
			return false
		}
	case "clarified":
		if _, ok := answer["content"].(string); !ok || len(answer) != 2 {
			return false
		}
	case "answers":
		rows, ok := answer["answers"].([]any)
		if !ok || len(answer) != 2 {
			return false
		}
		for _, row := range rows {
			entry, ok := row.(map[string]any)
			if !ok || len(entry) != 2 {
				return false
			}
			if _, ok := entry["questionId"].(string); !ok {
				return false
			}
			choices, ok := entry["answers"].([]any)
			if !ok {
				return false
			}
			for _, choice := range choices {
				if _, ok := choice.(string); !ok {
					return false
				}
			}
		}
	default:
		return false
	}
	canonical, err := json.Marshal(value)
	return err == nil && bytes.Equal(raw, canonical)
}

// takeoverPreparedAgentAsk transfers the durable writer fence, but does not
// publish or execute anything. The caller must hold the current service and
// task route gates, authenticate the inspected host, and verify that turn is
// still working and the original grant is live. A missing owner or an uncertain
// host observation never authorizes reconstruction. A recorded answer is
// returned for durable completion without reopening the card.
func takeoverPreparedAgentAsk(ctx context.Context, db *sql.DB, task, namespace, instance, turn string, observed *runtimeipc.InspectedIngress, epoch, nowMS uint64) (*recoveredAgentAsk, error) {
	if db == nil || observed == nil || epoch == 0 || !observed.Forwarded || observed.GrantAuthorized == nil || !*observed.GrantAuthorized || observed.GrantExpiresAtMS == nil || *observed.GrantExpiresAtMS <= nowMS || observed.Request.Session.Generation > math.MaxInt64 || observed.Request.DeadlineMS <= nowMS || !isDeferredAgentAsk(observed.Request) {
		return nil, nil
	}
	var disposition struct {
		State string `json:"state"`
	}
	if json.Unmarshal(observed.Disposition, &disposition) != nil || disposition.State != "forwarded" {
		return nil, nil
	}
	turnID, err := wireuuid.Normalize(turn)
	if err != nil || turnID != turn {
		return nil, nil
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return nil, err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	// These tables may not exist when no answer has ever been attempted.
	if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_ask_answer_intents (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, outcome_json TEXT NOT NULL)`); err != nil {
		return nil, err
	}
	if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_ask_answers (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, outcome_json TEXT NOT NULL)`); err != nil {
		return nil, err
	}
	if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_ask_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, turn_id TEXT NOT NULL, card_id TEXT NOT NULL UNIQUE, questions_json TEXT NOT NULL)`); err != nil {
		return nil, err
	}
	r := observed.Request
	var oldEpoch string
	var card, questions, intent, intentTask sql.NullString
	err = conn.QueryRowContext(ctx, `SELECT o.epoch,c.card_id,c.questions_json,i.outcome_json,i.task_id FROM go_stable_ask_admissions a
JOIN go_stable_ask_hosts h ON h.request_id=a.request_id
JOIN go_stable_ask_owners o ON o.request_id=a.request_id
LEFT JOIN go_stable_ask_cards c ON c.request_id=a.request_id
LEFT JOIN go_stable_ask_answer_intents i ON i.request_id=a.request_id
JOIN stable_runtime_receipts r ON r.request_id=a.request_id AND r.session_id=a.task_id AND r.generation=a.generation AND r.class=a.class
JOIN stable_runtime_links l ON l.session_id=a.task_id AND l.namespace=h.namespace AND l.runtime_instance=h.runtime_instance AND l.runtime_session_id=a.runtime_session_id AND l.generation=a.generation AND l.status='live'
WHERE a.request_id=? AND a.task_id=? AND a.runtime_session_id=? AND a.generation=? AND a.grant_id=? AND a.class=? AND a.subject_json=? AND a.deadline_ms=? AND h.namespace=? AND h.runtime_instance=? AND (c.request_id IS NULL OR (c.task_id=a.task_id AND c.runtime_session_id=a.runtime_session_id AND c.generation=a.generation AND c.runtime_instance=h.runtime_instance AND c.turn_id=? AND c.questions_json!='null')) AND r.outcome=? AND NOT EXISTS(SELECT 1 FROM go_stable_ask_answers z WHERE z.request_id=a.request_id)`, r.RequestID, task, r.Session.SessionID, int64(r.Session.Generation), r.GrantID, r.Class, string(r.Subject), strconv.FormatUint(r.DeadlineMS, 10), namespace, instance, turn, string(stableIngressPending)).Scan(&oldEpoch, &card, &questions, &intent, &intentTask)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	old, err := strconv.ParseUint(oldEpoch, 10, 64)
	if err != nil || old == 0 || strconv.FormatUint(old, 10) != oldEpoch || old >= epoch || card.Valid != questions.Valid {
		return nil, nil
	}
	if card.Valid {
		id, idErr := wireuuid.Normalize(strings.TrimPrefix(card.String, "agent-ask-"))
		var entries []json.RawMessage
		if idErr != nil || card.String != "agent-ask-"+id || !json.Valid([]byte(questions.String)) || bytes.Equal(bytes.TrimSpace([]byte(questions.String)), []byte("null")) || json.Unmarshal([]byte(questions.String), &entries) != nil || len(entries) == 0 {
			return nil, nil
		}
	}
	if intent.Valid && (!card.Valid || !intentTask.Valid || intentTask.String != task || !validRecoveredAgentAskIntent([]byte(intent.String))) {
		return nil, nil
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_ask_owners SET epoch=? WHERE request_id=? AND epoch=?`, strconv.FormatUint(epoch, 10), r.RequestID, oldEpoch)
	if err != nil {
		return nil, err
	}
	n, err := result.RowsAffected()
	if err != nil {
		return nil, err
	}
	if n != 1 {
		return nil, errors.New("agent question ownership changed")
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		return nil, err
	}
	return &recoveredAgentAsk{card: card.String, questions: json.RawMessage(questions.String), intent: json.RawMessage(intent.String)}, nil
}

// ClaimPreparedAgentAsk rechecks the host request and the working turn under
// the controller's service gate, then advances the durable owner epoch. Its
// caller must retain the backend task route gate through card publication.
func (a *ManagedStableAttachment) ClaimPreparedAgentAsk(ctx context.Context, turn string, expected *runtimeipc.InspectedIngress) (string, json.RawMessage, json.RawMessage, error) {
	if a == nil || expected == nil {
		return "", nil, nil, errors.New("agent question recovery evidence is unavailable")
	}
	a.mu.Lock()
	owner, ok := a.owner.(*runtimeipc.SharedController)
	a.mu.Unlock()
	if !ok || owner == nil {
		return "", nil, nil, errors.New("agent question controller is unavailable")
	}
	var recovered *recoveredAgentAsk
	err := owner.WithIngressControl(ctx, func() error {
		stream, err := owner.OpenServiceStream(ctx)
		if err != nil {
			return err
		}
		defer stream.Close()
		current, err := stream.ServiceIngressInspect(ctx, owner.Grant().Epoch, expected.Request.Session, expected.Request.RequestID)
		if err != nil {
			return err
		}
		if current == nil || current.Request.RequestID != expected.Request.RequestID || current.Request.Session != expected.Request.Session || current.Request.GrantID != expected.Request.GrantID || current.Request.Class != expected.Request.Class || current.Request.DeadlineMS != expected.Request.DeadlineMS || !bytes.Equal(current.Request.Subject, expected.Request.Subject) {
			return errors.New("agent question host evidence changed")
		}
		working, err := a.RecoveryWorkingTurnID(ctx)
		if err != nil {
			return err
		}
		if working == "" || working != turn {
			return errors.New("agent question turn changed")
		}
		a.mu.Lock()
		defer a.mu.Unlock()
		if a.closed || a.manager == nil || a.attachment == nil || a.owner != owner {
			return errors.New("agent question attachment changed")
		}
		a.manager.mu.Lock()
		selected := a.manager.attachments[a.taskID] == a
		a.manager.mu.Unlock()
		if !selected {
			return errors.New("agent question attachment changed")
		}
		attachment := a.attachment
		attachment.mu.Lock()
		defer attachment.mu.Unlock()
		if attachment.stopped || attachment.needsAck || attachment.gate.terminated || attachment.gate.releasePending || len(attachment.gate.cancelling) != 0 || attachment.gate.active != turn || attachment.live == nil || attachment.live.db == nil {
			return errors.New("agent question turn requires reconciliation")
		}
		attachment.live.writeMu.Lock()
		defer attachment.live.writeMu.Unlock()
		conn, err := attachment.live.db.Conn(ctx)
		if err != nil {
			return err
		}
		row, err := LoadStableLink(ctx, conn, a.taskID)
		_ = conn.Close()
		if err != nil {
			return err
		}
		if row == nil || *row != attachment.row {
			return errors.New("agent question attachment owner changed")
		}
		namespace, instance := owner.Identity()
		recovered, err = takeoverPreparedAgentAsk(ctx, attachment.live.db, a.taskID, namespace, instance, turn, current, owner.Grant().Epoch, uint64(time.Now().UnixMilli()))
		return err
	})
	if err != nil {
		return "", nil, nil, err
	}
	if recovered == nil {
		return "", nil, nil, errors.New("agent question cannot be safely recovered")
	}
	return recovered.card, recovered.questions, recovered.intent, nil
}
