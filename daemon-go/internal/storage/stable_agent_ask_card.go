package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strconv"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// RecordAgentAskAnswerIntent binds the answer to the current managed owner.
// The caller must hold the route gate and verify the working host turn first.
func (a *ManagedStableAttachment) RecordAgentAskAnswerIntent(ctx context.Context, turn, card string, outcome json.RawMessage) error {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil {
		return errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped || attachment.needsAck || attachment.gate.terminated || attachment.gate.releasePending || len(attachment.gate.cancelling) != 0 || attachment.gate.active != turn {
		return errors.New("agent question turn requires reconciliation")
	}
	live := attachment.live
	if live == nil || live.db == nil {
		return errors.New("stable runtime task is unavailable")
	}
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return err
	}
	row, err := LoadStableLink(ctx, conn, a.taskID)
	_ = conn.Close()
	if err != nil {
		return err
	}
	if row == nil || *row != attachment.row {
		return errors.New("stable runtime attachment owner changed")
	}
	owner, ok := a.owner.(*runtimeipc.SharedController)
	if !ok || owner == nil || owner.Grant().Epoch == 0 {
		return errors.New("agent question owner epoch is unavailable")
	}
	return recordStableAgentAskAnswerIntent(ctx, live.db, a.taskID, runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}, row.Namespace, row.RuntimeInstance, turn, card, outcome, owner.Grant().Epoch)
}

func checkStableAskEpoch(ctx context.Context, tx *sql.Tx, requestID string, epoch uint64) error {
	if epoch == 0 {
		return errors.New("agent question owner epoch is unavailable")
	}
	var stored string
	if err := tx.QueryRowContext(ctx, `SELECT epoch FROM go_stable_ask_owners WHERE request_id=?`, requestID).Scan(&stored); err != nil || stored != strconv.FormatUint(epoch, 10) {
		return errors.New("agent question owner epoch changed")
	}
	return nil
}

// recordStableAgentAskAnswerIntent reserves an exact answer for an existing
// host-bound card. Its caller must hold the task route and attachment gates,
// and verify the host turn before invoking it. A record is evidence of an
// attempted answer, not evidence that the host received it.
func recordStableAgentAskAnswerIntent(ctx context.Context, db *sql.DB, task string, session runtimeipc.SessionRef, namespace, instance, turn, card string, outcome json.RawMessage, epoch uint64) error {
	var value struct {
		Outcome string `json:"outcome"`
		Result  struct {
			Type string `json:"type"`
		} `json:"result"`
	}
	if db == nil || session.Generation > math.MaxInt64 || !validIngressOutcome(outcome) || json.Unmarshal(outcome, &value) != nil || value.Outcome != "completed" || value.Result.Type != "agentAskResult" {
		return errors.New("invalid agent question outcome")
	}
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if _, err = tx.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_ask_answer_intents (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, outcome_json TEXT NOT NULL)`); err != nil {
		return err
	}
	var requestID string
	if err := tx.QueryRowContext(ctx, `SELECT request_id FROM go_stable_ask_cards WHERE task_id=? AND card_id=?`, task, card).Scan(&requestID); err != nil {
		return errors.New("agent question card is unavailable")
	}
	if err := checkStableAskEpoch(ctx, tx, requestID, epoch); err != nil {
		return err
	}
	result, err := tx.ExecContext(ctx, `INSERT INTO go_stable_ask_answer_intents SELECT c.request_id,c.task_id,? FROM go_stable_ask_cards c JOIN go_stable_ask_hosts h ON h.request_id=c.request_id JOIN stable_runtime_receipts r ON r.request_id=c.request_id WHERE c.task_id=? AND c.runtime_session_id=? AND c.generation=? AND c.runtime_instance=? AND c.turn_id=? AND c.card_id=? AND c.questions_json!='null' AND h.namespace=? AND h.runtime_instance=? AND r.session_id=c.task_id AND r.generation=c.generation AND r.outcome=? ON CONFLICT(request_id) DO NOTHING`, string(outcome), task, session.SessionID, int64(session.Generation), instance, turn, card, namespace, instance, string(stableIngressPending))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if count == 0 {
		var stored string
		err = tx.QueryRowContext(ctx, `SELECT i.outcome_json FROM go_stable_ask_answer_intents i JOIN go_stable_ask_cards c ON c.request_id=i.request_id AND c.task_id=i.task_id JOIN go_stable_ask_hosts h ON h.request_id=c.request_id JOIN stable_runtime_receipts r ON r.request_id=c.request_id WHERE c.task_id=? AND c.runtime_session_id=? AND c.generation=? AND c.runtime_instance=? AND c.turn_id=? AND c.card_id=? AND c.questions_json!='null' AND h.namespace=? AND h.runtime_instance=? AND r.outcome=?`, task, session.SessionID, int64(session.Generation), instance, turn, card, namespace, instance, string(stableIngressPending)).Scan(&stored)
		if err != nil || stored != string(outcome) {
			return errors.New("agent question answer intent requires reconciliation")
		}
	}
	return tx.Commit()
}

// completeStableAgentAsk writes the answer and forwarded receipt together.
// A saved intent may be recovered after a crash only while the original host,
// grant, turn, and owner evidence still permit takeover.
func completeStableAgentAsk(ctx context.Context, db *sql.DB, task string, session runtimeipc.SessionRef, requestID, class string, outcome json.RawMessage, epoch uint64) error {
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if err := checkStableAskEpoch(ctx, tx, requestID, epoch); err != nil {
		return err
	}
	var hasIntents bool
	if err = tx.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_ask_answer_intents')`).Scan(&hasIntents); err != nil {
		return err
	}
	if hasIntents {
		var intent, intentTask string
		err = tx.QueryRowContext(ctx, `SELECT task_id,outcome_json FROM go_stable_ask_answer_intents WHERE request_id=?`, requestID).Scan(&intentTask, &intent)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return err
		}
		if err == nil && (intentTask != task || intent != string(outcome)) {
			return errors.New("agent question answer differs from its durable intent")
		}
	}
	if _, err = tx.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_ask_answers (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, outcome_json TEXT NOT NULL)`); err != nil {
		return err
	}
	result, err := tx.ExecContext(ctx, `INSERT INTO go_stable_ask_answers SELECT request_id,task_id,? FROM go_stable_ask_cards WHERE request_id=? AND task_id=? AND runtime_session_id=? AND generation=? AND questions_json!='null'`, string(outcome), requestID, task, session.SessionID, int64(session.Generation))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return errors.New("agent question card requires reconciliation")
	}
	result, err = tx.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome=? WHERE request_id=? AND session_id=? AND generation=? AND class=? AND outcome=?`, string(outcome), requestID, task, int64(session.Generation), class, string(stableIngressPending))
	if err != nil {
		return err
	}
	count, err = result.RowsAffected()
	if err != nil || count != 1 {
		return errors.New("agent question receipt changed")
	}
	return tx.Commit()
}

// PrepareAgentAskCard records a card before publication. The caller holds the
// task route gate and has just verified turn at the committed host cursor.
// A prepared row alone never proves that a card was shown or answered.
func (a *ManagedStableAttachment) PrepareAgentAskCard(ctx context.Context, requestID, turn, card string, questions json.RawMessage) error {
	request, e1 := wireuuid.Normalize(requestID)
	turnID, e2 := wireuuid.Normalize(turn)
	cardID, e3 := wireuuid.Normalize(strings.TrimPrefix(card, "agent-ask-"))
	if e1 != nil || e2 != nil || e3 != nil || card != "agent-ask-"+cardID || !json.Valid(questions) {
		return errors.New("invalid agent question identity")
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil {
		return errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped || attachment.needsAck || attachment.gate.terminated || attachment.gate.releasePending || len(attachment.gate.cancelling) != 0 || attachment.gate.active != turnID {
		return errors.New("agent question turn requires reconciliation")
	}
	live := attachment.live
	if live == nil || live.db == nil {
		return errors.New("stable runtime task is unavailable")
	}
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	row, err := LoadStableLink(ctx, conn, a.taskID)
	if err != nil {
		return err
	}
	if row == nil || *row != attachment.row {
		return errors.New("stable runtime attachment owner changed")
	}
	owner, ok := a.owner.(*runtimeipc.SharedController)
	if !ok || owner == nil || owner.Grant().Epoch == 0 {
		return errors.New("agent question owner epoch is unavailable")
	}
	if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_ask_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, turn_id TEXT NOT NULL, card_id TEXT NOT NULL UNIQUE, questions_json TEXT NOT NULL)`); err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_ask_cards SELECT a.request_id,a.task_id,h.runtime_instance,a.runtime_session_id,a.generation,?,?,? FROM go_stable_ask_admissions a JOIN go_stable_ask_hosts h ON h.request_id=a.request_id JOIN go_stable_ask_owners o ON o.request_id=a.request_id JOIN stable_runtime_receipts r ON r.request_id=a.request_id WHERE a.request_id=? AND a.task_id=? AND a.runtime_session_id=? AND a.generation=? AND h.namespace=? AND h.runtime_instance=? AND o.epoch=? AND r.session_id=a.task_id AND r.generation=a.generation AND r.class=a.class AND r.outcome=?`, turnID, card, string(questions), request, a.taskID, row.RuntimeSessionID, int64(row.Generation), row.Namespace, row.RuntimeInstance, strconv.FormatUint(owner.Grant().Epoch, 10), string(stableIngressPending))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return errors.New("agent question admission requires reconciliation")
	}
	_, err = conn.ExecContext(ctx, `COMMIT`)
	return err
}

// LockAgentAskPublication holds the cross-process gate through durable card
// preparation and hub publication. The backend must close it immediately after.
func (a *ManagedStableAttachment) LockAgentAskPublication(ctx context.Context) (func(), error) {
	if a == nil {
		return nil, errors.New("agent question attachment is unavailable")
	}
	a.mu.Lock()
	owner, ok := a.owner.(*runtimeipc.SharedController)
	closed := a.closed
	a.mu.Unlock()
	if closed || !ok || owner == nil {
		return nil, errors.New("agent question attachment is unavailable")
	}
	file, err := owner.LockAgentAskPublication(ctx)
	if err != nil {
		return nil, err
	}
	return func() { _ = file.Close() }, nil
}
