package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strconv"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/renamecard"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// PrepareAgentRenameCard records the card before it is published. The caller
// holds the runtime route and cross-process publication gates. A prepared
// card is not evidence of either publication or user approval.
func (a *ManagedStableAttachment) PrepareAgentRenameCard(ctx context.Context, requestID, card string, payload json.RawMessage) error {
	authority, ok := runtimeipc.IngressAuthorityFromContext(ctx)
	if !ok {
		return errors.New("agent rename owner evidence is unavailable")
	}
	if _, valid := renameIngressAuthority(ctx, requestID, authority.Request.Subject, authority.Epoch); !valid {
		return errors.New("agent rename owner evidence is unavailable")
	}
	cardID, err := wireuuid.Normalize(strings.TrimPrefix(card, "agent-rename-"))
	var command struct{ Type, Title string }
	if err != nil || card != "agent-rename-"+cardID || json.Unmarshal(authority.Request.Subject, &command) != nil || command.Type != "agentRenameSelf" {
		return errors.New("invalid agent rename card")
	}
	if _, err := renamecard.Validate(payload, card, command.Title); err != nil {
		return errors.New("invalid agent rename card")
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
	if attachment.stopped || attachment.needsAck || attachment.gate.terminated || attachment.gate.releasePending || attachment.live == nil || attachment.live.db == nil {
		return errors.New("agent rename runtime requires reconciliation")
	}
	owner, ok := a.owner.(*runtimeipc.SharedController)
	if !ok || owner == nil || owner.Grant().Epoch != authority.Epoch {
		return errors.New("agent rename owner changed")
	}
	namespace, instance := owner.Identity()
	if namespace != authority.Namespace || instance != authority.Instance {
		return errors.New("agent rename owner changed")
	}
	attachment.live.writeMu.Lock()
	defer attachment.live.writeMu.Unlock()
	return prepareStableAgentRenameCard(ctx, attachment.live.db, attachment.row, authority, card, payload)
}

func prepareStableAgentRenameCard(ctx context.Context, db *sql.DB, row StableLink, authority runtimeipc.IngressAuthority, card string, payload json.RawMessage) error {
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	if stored == nil || *stored != row {
		return errors.New("stable runtime attachment owner changed")
	}
	if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_rename_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, card_id TEXT NOT NULL UNIQUE, payload_json TEXT NOT NULL)`); err != nil {
		return err
	}
	r := authority.Request
	result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_rename_cards SELECT a.request_id,a.task_id,h.runtime_instance,a.runtime_session_id,a.generation,?,? FROM go_stable_ask_admissions a
JOIN go_stable_ask_hosts h ON h.request_id=a.request_id
JOIN go_stable_ask_owners o ON o.request_id=a.request_id
JOIN stable_runtime_receipts r ON r.request_id=a.request_id AND r.session_id=a.task_id AND r.generation=a.generation AND r.class=a.class
JOIN go_stable_daemon_routes d ON d.task_id=a.task_id AND d.namespace=h.namespace AND d.runtime_instance=h.runtime_instance AND d.host_session_id=a.runtime_session_id AND d.generation=a.generation
WHERE a.request_id=? AND a.task_id=? AND a.runtime_session_id=? AND a.generation=? AND a.grant_id=? AND a.class=? AND a.subject_json=? AND a.deadline_ms=? AND h.namespace=? AND h.runtime_instance=? AND o.epoch=? AND d.controller_epoch=? AND d.state IN ('active','dirty') AND d.write_fence_version=5 AND d.checkpoint_pending=0 AND r.outcome=?`, card, string(payload), r.RequestID, row.SessionID, r.Session.SessionID, int64(r.Session.Generation), r.GrantID, r.Class, string(r.Subject), strconv.FormatUint(r.DeadlineMS, 10), authority.Namespace, authority.Instance, strconv.FormatUint(authority.Epoch, 10), strconv.FormatUint(authority.Epoch, 10), string(stableIngressPending))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return errors.New("agent rename admission requires reconciliation")
	}
	_, err = conn.ExecContext(ctx, `COMMIT`)
	return err
}

// RecordAgentRenameAnswerIntent persists the user's exact choice before it is
// delivered to the waiting worker. The caller holds the backend runtime gate.
func (a *ManagedStableAttachment) RecordAgentRenameAnswerIntent(ctx context.Context, runtime, card, option string) error {
	if option != "once" && option != "always" && option != "deny" {
		return errors.New("invalid agent rename choice")
	}
	runtimeID, err := wireuuid.Normalize(runtime)
	if err != nil || runtimeID != runtime {
		return errors.New("invalid agent rename runtime")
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
	if attachment.stopped || attachment.needsAck || attachment.gate.terminated || attachment.gate.releasePending || attachment.live == nil || attachment.live.db == nil {
		return errors.New("agent rename runtime requires reconciliation")
	}
	owner, ok := a.owner.(*runtimeipc.SharedController)
	if !ok || owner == nil || owner.Grant().Epoch == 0 {
		return errors.New("agent rename owner is unavailable")
	}
	namespace, instance := owner.Identity()
	if attachment.row.Namespace != namespace || attachment.row.RuntimeInstance != instance {
		return errors.New("agent rename owner changed")
	}
	attachment.live.writeMu.Lock()
	defer attachment.live.writeMu.Unlock()
	return recordStableAgentRenameIntent(ctx, attachment.live.db, attachment.row, runtime, owner.Grant().Epoch, card, option)
}

func recordStableAgentRenameIntent(ctx context.Context, db *sql.DB, row StableLink, runtime string, epoch uint64, card, option string) error {
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	if err = ensureStableRenameIntentSchema(ctx, conn); err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_rename_intents (request_id,task_id,card_id,option_id) SELECT c.request_id,c.task_id,c.card_id,? FROM go_stable_rename_cards c
JOIN go_stable_ask_admissions a ON a.request_id=c.request_id AND a.task_id=c.task_id AND a.runtime_session_id=c.runtime_session_id AND a.generation=c.generation
JOIN go_stable_ask_hosts h ON h.request_id=c.request_id AND h.runtime_instance=c.runtime_instance
JOIN go_stable_ask_owners o ON o.request_id=c.request_id
JOIN stable_runtime_receipts r ON r.request_id=c.request_id AND r.session_id=c.task_id AND r.generation=c.generation AND r.class=a.class
JOIN stable_runtime_links l ON l.session_id=c.task_id AND l.namespace=h.namespace AND l.runtime_instance=c.runtime_instance AND l.runtime_session_id=c.runtime_session_id AND l.generation=c.generation AND l.status='live'
JOIN go_stable_daemon_routes d ON d.task_id=c.task_id AND d.namespace=h.namespace AND d.runtime_instance=c.runtime_instance AND d.host_session_id=c.runtime_session_id AND d.generation=c.generation
WHERE c.task_id=? AND c.card_id=? AND c.runtime_session_id=? AND c.generation=? AND c.payload_json!='null' AND a.subject_json!='null' AND h.namespace=? AND h.runtime_instance=? AND o.epoch=? AND d.controller_epoch=? AND d.daemon_runtime_id=? AND d.state IN ('active','dirty') AND d.write_fence_version=5 AND d.checkpoint_pending=0 AND r.outcome=? ON CONFLICT(request_id) DO NOTHING`, option, row.SessionID, card, row.RuntimeSessionID, int64(row.Generation), row.Namespace, row.RuntimeInstance, strconv.FormatUint(epoch, 10), strconv.FormatUint(epoch, 10), runtime, string(stableIngressPending))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return errors.New("agent rename answer requires reconciliation")
	}
	_, err = conn.ExecContext(ctx, `COMMIT`)
	return err
}

func ensureStableRenameIntentSchema(ctx context.Context, conn *sql.Conn) error {
	if _, err := conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_rename_intents (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, card_id TEXT NOT NULL, option_id TEXT NOT NULL, applied INTEGER NOT NULL DEFAULT 0)`); err != nil {
		return err
	}
	var present bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM pragma_table_info('go_stable_rename_intents') WHERE name='applied')`).Scan(&present); err != nil {
		return err
	}
	if !present {
		return errors.New("agent rename intent schema requires reconciliation")
	}
	return nil
}
