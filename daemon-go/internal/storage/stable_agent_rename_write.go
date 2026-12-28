package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ApplyDeferredAgentRename checks the host, route, admission and controller
// epoch in the same transaction as the task metadata write. A replaced owner
// cannot commit after the replacement claims the route's durable epoch.
func (s *LiveSessions) ApplyDeferredAgentRename(ctx context.Context, change LiveSessionChange, requestID string, subject json.RawMessage, epoch uint64, requireApproval bool) error {
	id, err := wireuuid.Normalize(requestID)
	if err != nil || id != requestID || epoch == 0 || !json.Valid(subject) || s == nil || s.db == nil {
		return errors.New("agent rename owner evidence is unavailable")
	}
	authority, ok := renameIngressAuthority(ctx, requestID, subject, epoch)
	if !ok {
		return errors.New("agent rename owner evidence is unavailable")
	}
	task, err := sessionID(change.Expected)
	if err != nil {
		return err
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	row, err := LoadStableLink(ctx, conn, task)
	_ = conn.Close()
	if err != nil {
		return err
	}
	if row == nil || row.Status != "live" {
		return errors.New("agent rename runtime is unavailable")
	}
	change.certifyRoute = row
	change.certifyEpoch = epoch
	return s.applySessionChanges(ctx, []LiveSessionChange{change}, nil, func(ctx context.Context, conn *sql.Conn) error {
		if err := verifyPermissionOwner(ctx, conn, authority, task); err != nil {
			return err
		}
		if requireApproval {
			if err := ensureStableRenameIntentSchema(ctx, conn); err != nil {
				return err
			}
			result, err := conn.ExecContext(ctx, `UPDATE go_stable_rename_intents SET applied=1 WHERE request_id=? AND task_id=? AND option_id IN ('once','always') AND applied=0 AND EXISTS (SELECT 1 FROM go_stable_rename_cards c WHERE c.request_id=go_stable_rename_intents.request_id AND c.task_id=go_stable_rename_intents.task_id AND c.card_id=go_stable_rename_intents.card_id AND c.payload_json!='null')`, id, task)
			if err != nil {
				return err
			}
			count, err := result.RowsAffected()
			if err != nil || count != 1 {
				return errors.New("agent rename approval requires reconciliation")
			}
		}
		return nil
	})
}

func verifyPermissionOwner(ctx context.Context, conn *sql.Conn, authority runtimeipc.IngressAuthority, task string) error {
	id, subject, epoch := authority.Request.RequestID, authority.Request.Subject, authority.Epoch
	var valid bool
	err := conn.QueryRowContext(ctx, `SELECT EXISTS(
SELECT 1 FROM go_stable_ask_admissions a
JOIN go_stable_ask_hosts h ON h.request_id=a.request_id
JOIN go_stable_ask_owners o ON o.request_id=a.request_id
JOIN stable_runtime_receipts r ON r.request_id=a.request_id AND r.session_id=a.task_id AND r.generation=a.generation AND r.class=a.class
JOIN stable_runtime_links l ON l.session_id=a.task_id AND l.namespace=h.namespace AND l.runtime_instance=h.runtime_instance AND l.runtime_session_id=a.runtime_session_id AND l.generation=a.generation AND l.status='live'
JOIN go_stable_daemon_routes d ON d.task_id=a.task_id AND d.namespace=h.namespace AND d.runtime_instance=h.runtime_instance AND d.host_session_id=a.runtime_session_id AND d.generation=a.generation
WHERE a.request_id=? AND a.task_id=? AND a.runtime_session_id=? AND a.generation=? AND a.grant_id=? AND a.class=? AND a.subject_json=? AND a.deadline_ms=? AND h.namespace=? AND h.runtime_instance=? AND o.epoch=? AND d.controller_epoch=? AND d.state IN ('active','dirty') AND d.write_fence_version=5 AND d.checkpoint_pending=0 AND r.outcome=?)`, id, task, authority.Request.Session.SessionID, int64(authority.Request.Session.Generation), authority.Request.GrantID, authority.Request.Class, string(subject), strconv.FormatUint(authority.Request.DeadlineMS, 10), authority.Namespace, authority.Instance, strconv.FormatUint(epoch, 10), strconv.FormatUint(epoch, 10), string(stableIngressPending)).Scan(&valid)
	if err != nil {
		return err
	}
	if !valid {
		return errors.New("agent permission owner changed")
	}

	return nil
}

// ApplyDeferredAgentArchive checks the sender's route in the transaction
// that archives the approved targets, which may differ from the sender.
func (s *LiveSessions) ApplyDeferredAgentArchive(ctx context.Context, task, requestID string, subject json.RawMessage, changes []LiveSessionChange, removals []map[string]json.RawMessage) error {
	a, ok := runtimeipc.IngressAuthorityFromContext(ctx)
	if !ok || !isDeferredAgentArchive(a.Request) {
		return errors.New("agent archive authority is unavailable")
	}
	authority, ok := renameIngressAuthority(ctx, requestID, subject, a.Epoch)
	if !ok {
		return errors.New("invalid archive approval owner")
	}
	return s.applySessionChangesWithTree(ctx, changes, removals, func(ctx context.Context, conn *sql.Conn) error {
		return verifyPermissionOwner(ctx, conn, authority, task)
	}, "", true, nil, nil)
}
