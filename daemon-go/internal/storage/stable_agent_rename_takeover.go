package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strconv"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/renamecard"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type recoveredAgentRename struct {
	card    string
	payload json.RawMessage
	option  string
	applied bool
}

// ClaimPreparedAgentRename rechecks the live host request under the controller
// gate before transferring ownership. The caller holds the route and
// cross-process publication gates until it publishes or resumes the card.
func (a *ManagedStableAttachment) ClaimPreparedAgentRename(ctx context.Context, runtime string, expected *runtimeipc.InspectedIngress) (string, json.RawMessage, string, bool, error) {
	if a == nil || expected == nil {
		return "", nil, "", false, errors.New("agent rename recovery evidence is unavailable")
	}
	a.mu.Lock()
	owner, ok := a.owner.(*runtimeipc.SharedController)
	a.mu.Unlock()
	if !ok || owner == nil {
		return "", nil, "", false, errors.New("agent rename controller is unavailable")
	}
	var recovered *recoveredAgentRename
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
			return errors.New("agent rename host evidence changed")
		}
		a.mu.Lock()
		defer a.mu.Unlock()
		if a.closed || a.manager == nil || a.attachment == nil || a.owner != owner {
			return errors.New("agent rename attachment changed")
		}
		a.manager.mu.Lock()
		selected := a.manager.attachments[a.taskID] == a
		a.manager.mu.Unlock()
		if !selected {
			return errors.New("agent rename attachment changed")
		}
		attachment := a.attachment
		attachment.mu.Lock()
		defer attachment.mu.Unlock()
		if attachment.stopped || attachment.needsAck || attachment.gate.terminated || attachment.gate.releasePending || attachment.live == nil || attachment.live.db == nil {
			return errors.New("agent rename runtime requires reconciliation")
		}
		attachment.live.writeMu.Lock()
		defer attachment.live.writeMu.Unlock()
		namespace, instance := owner.Identity()
		if attachment.row.Namespace != namespace || attachment.row.RuntimeInstance != instance || attachment.row.RuntimeSessionID != current.Request.Session.SessionID || attachment.row.Generation != current.Request.Session.Generation {
			return errors.New("agent rename host binding changed")
		}
		recovered, err = takeoverPreparedAgentRename(ctx, attachment.live.db, a.taskID, namespace, instance, runtime, current, owner.Grant().Epoch, uint64(time.Now().UnixMilli()))
		return err
	})
	if err != nil {
		return "", nil, "", false, err
	}
	if recovered == nil {
		return "", nil, "", false, errors.New("agent rename recovery requires reconciliation")
	}
	return recovered.card, recovered.payload, recovered.option, recovered.applied, nil
}

// takeoverPreparedAgentRename advances the request's durable owner only when
// the host, grant, live route, exact card and answer evidence agree. It does
// not publish the card or execute the rename.
func takeoverPreparedAgentRename(ctx context.Context, db *sql.DB, task, namespace, instance, runtime string, observed *runtimeipc.InspectedIngress, epoch, nowMS uint64) (*recoveredAgentRename, error) {
	if db == nil || observed == nil || epoch < 2 || !observed.Forwarded || observed.GrantAuthorized == nil || !*observed.GrantAuthorized || observed.GrantExpiresAtMS == nil || *observed.GrantExpiresAtMS <= nowMS || observed.Request.DeadlineMS <= nowMS || observed.Request.Session.Generation > math.MaxInt64 || !isDeferredAgentRename(observed.Request) {
		return nil, nil
	}
	var disposition struct {
		State string `json:"state"`
	}
	if json.Unmarshal(observed.Disposition, &disposition) != nil || disposition.State != "forwarded" {
		return nil, nil
	}
	for _, id := range []string{task, instance, runtime, observed.Request.RequestID, observed.Request.Session.SessionID} {
		normal, err := wireuuid.Normalize(id)
		if err != nil || normal != id || id == "00000000-0000-0000-0000-000000000000" {
			return nil, nil
		}
	}
	if namespace == "" {
		return nil, nil
	}
	var command struct{ Type, Title string }
	if json.Unmarshal(observed.Request.Subject, &command) != nil || command.Type != "agentRenameSelf" {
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
	var tables int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('go_stable_rename_cards','go_stable_rename_route_claims')`).Scan(&tables); err != nil {
		return nil, err
	}
	if tables != 2 {
		return nil, nil
	}
	if err = ensureStableRenameIntentSchema(ctx, conn); err != nil {
		return nil, err
	}
	r := observed.Request
	var oldEpoch, priorRuntime, card, payload string
	var intentTask, intentCard, option sql.NullString
	var applied sql.NullInt64
	err = conn.QueryRowContext(ctx, `SELECT o.epoch,q.prior_runtime_id,c.card_id,c.payload_json,i.task_id,i.card_id,i.option_id,i.applied FROM go_stable_ask_admissions a
JOIN go_stable_ask_hosts h ON h.request_id=a.request_id
JOIN go_stable_ask_owners o ON o.request_id=a.request_id
JOIN go_stable_rename_cards c ON c.request_id=a.request_id AND c.task_id=a.task_id AND c.runtime_instance=h.runtime_instance AND c.runtime_session_id=a.runtime_session_id AND c.generation=a.generation
JOIN go_stable_rename_route_claims q ON q.request_id=a.request_id AND q.task_id=a.task_id AND q.namespace=h.namespace AND q.runtime_instance=h.runtime_instance AND q.runtime_session_id=a.runtime_session_id AND q.generation=a.generation AND q.prior_epoch=o.epoch
LEFT JOIN go_stable_rename_intents i ON i.request_id=a.request_id
JOIN stable_runtime_receipts r ON r.request_id=a.request_id AND r.session_id=a.task_id AND r.generation=a.generation AND r.class=a.class
JOIN stable_runtime_links l ON l.session_id=a.task_id AND l.namespace=h.namespace AND l.runtime_instance=h.runtime_instance AND l.runtime_session_id=a.runtime_session_id AND l.generation=a.generation AND l.status='live'
JOIN go_stable_daemon_routes d ON d.task_id=a.task_id AND d.namespace=h.namespace AND d.runtime_instance=h.runtime_instance AND d.host_session_id=a.runtime_session_id AND d.generation=a.generation
WHERE a.request_id=? AND a.task_id=? AND a.runtime_session_id=? AND a.generation=? AND a.grant_id=? AND a.class=? AND a.subject_json=? AND a.deadline_ms=? AND h.namespace=? AND h.runtime_instance=? AND q.claimed_epoch=? AND d.daemon_runtime_id=? AND d.controller_epoch=? AND d.state='active' AND d.write_fence_version=5 AND d.checkpoint_pending=0 AND r.outcome=?`, r.RequestID, task, r.Session.SessionID, int64(r.Session.Generation), r.GrantID, r.Class, string(r.Subject), strconv.FormatUint(r.DeadlineMS, 10), namespace, instance, strconv.FormatUint(epoch, 10), runtime, strconv.FormatUint(epoch, 10), string(stableIngressPending)).Scan(&oldEpoch, &priorRuntime, &card, &payload, &intentTask, &intentCard, &option, &applied)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if oldEpoch != strconv.FormatUint(epoch-1, 10) {
		return nil, nil
	}
	priorID, err := wireuuid.Normalize(priorRuntime)
	if err != nil || priorID != priorRuntime || priorID == "00000000-0000-0000-0000-000000000000" {
		return nil, nil
	}
	if _, err = renamecard.Validate(json.RawMessage(payload), card, command.Title); err != nil {
		return nil, nil
	}
	if option.Valid != applied.Valid || option.Valid != intentTask.Valid || option.Valid != intentCard.Valid {
		return nil, nil
	}
	if option.Valid && (intentTask.String != task || intentCard.String != card || (option.String != "once" && option.String != "always" && option.String != "deny") || (applied.Int64 != 0 && applied.Int64 != 1) || (option.String == "deny" && applied.Int64 != 0)) {
		return nil, nil
	}
	var before int64
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
		return nil, err
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_ask_owners SET epoch=? WHERE request_id=? AND epoch=?`, strconv.FormatUint(epoch, 10), r.RequestID, oldEpoch)
	if err != nil {
		return nil, err
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return nil, errors.New("agent rename ownership changed")
	}
	result, err = conn.ExecContext(ctx, `DELETE FROM go_stable_rename_route_claims WHERE request_id=? AND task_id=? AND prior_epoch=? AND claimed_epoch=?`, r.RequestID, task, oldEpoch, strconv.FormatUint(epoch, 10))
	if err != nil {
		return nil, err
	}
	count, err = result.RowsAffected()
	if err != nil || count != 1 {
		return nil, errors.New("agent rename route claim changed")
	}
	var after int64
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
		return nil, err
	}
	if after-before != 2 {
		return nil, errors.New("agent rename ownership had unexpected side effects")
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		return nil, err
	}
	return &recoveredAgentRename{card: card, payload: json.RawMessage(payload), option: option.String, applied: applied.Valid && applied.Int64 == 1}, nil
}
