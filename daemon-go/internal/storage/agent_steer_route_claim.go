package storage

import (
	"context"
	"database/sql"
	"errors"
	"strconv"
)

func ensureAgentSteerRouteClaimSchema(ctx context.Context, conn *sql.Conn) error {
	_, err := conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_agent_steer_route_claims (
 request_id TEXT NOT NULL, claimed_epoch TEXT NOT NULL, prior_epoch TEXT NOT NULL,
 source_task TEXT NOT NULL, target_task TEXT NOT NULL, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL,
 source_session TEXT NOT NULL, source_generation INTEGER NOT NULL, target_session TEXT NOT NULL, target_generation INTEGER NOT NULL,
 source_runtime_id TEXT NOT NULL, target_runtime_id TEXT NOT NULL, PRIMARY KEY(request_id,claimed_epoch))`)
	return err
}

// captureAgentSteerRouteClaims records both clean routes at the ownership
// transition. A claim is evidence only; it cannot authorize a host command.
// Successive transitions can extend an unconsumed claim only while both
// runtime identities and every original binding remain unchanged.
func captureAgentSteerRouteClaims(ctx context.Context, conn *sql.Conn, namespace, instance string, epoch uint64) error {
	if epoch < 2 {
		return nil
	}
	var tables int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('go_stable_agent_steer_intents','go_stable_agent_prompt_admissions','stable_runtime_receipts')`).Scan(&tables); err != nil {
		return err
	}
	if tables != 3 {
		return nil
	}
	if err := ensureAgentSteerRouteClaimSchema(ctx, conn); err != nil {
		return err
	}
	var before int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
		return err
	}
	prior := strconv.FormatUint(epoch-1, 10)
	result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_route_claims
SELECT i.request_id,?,?,i.source_task,i.target_task,i.namespace,i.runtime_instance,i.source_session,i.source_generation,i.target_session,i.target_generation,ds.daemon_runtime_id,dt.daemon_runtime_id
FROM go_stable_agent_steer_intents i
JOIN go_stable_agent_prompt_admissions a ON a.request_id=i.request_id AND a.source_task=i.source_task AND a.target_task=i.target_task AND a.runtime_session_id=i.source_session AND a.generation=i.source_generation AND a.grant_id=i.grant_id AND a.class=i.class AND a.subject_json=i.subject_json AND a.deadline_ms=i.deadline_ms AND a.namespace=i.namespace AND a.runtime_instance=i.runtime_instance AND a.epoch=i.epoch
JOIN stable_runtime_receipts r ON r.request_id=i.request_id AND r.session_id=i.source_task AND r.generation=i.source_generation AND r.class=i.class
JOIN stable_runtime_links ls ON ls.session_id=i.source_task AND ls.namespace=i.namespace AND ls.runtime_instance=i.runtime_instance AND ls.runtime_session_id=i.source_session AND ls.generation=i.source_generation AND ls.status='live'
JOIN stable_runtime_links lt ON lt.session_id=i.target_task AND lt.namespace=i.namespace AND lt.runtime_instance=i.runtime_instance AND lt.runtime_session_id=i.target_session AND lt.generation=i.target_generation AND lt.status='live'
JOIN go_stable_daemon_routes ds ON ds.task_id=i.source_task AND ds.namespace=i.namespace AND ds.runtime_instance=i.runtime_instance AND ds.host_session_id=i.source_session AND ds.generation=i.source_generation
JOIN go_stable_daemon_routes dt ON dt.task_id=i.target_task AND dt.namespace=i.namespace AND dt.runtime_instance=i.runtime_instance AND dt.host_session_id=i.target_session AND dt.generation=i.target_generation
WHERE i.namespace=? AND i.runtime_instance=? AND i.phase IN ('prepared','attempting','recorded') AND i.subject_json!='null' AND i.action_json!='null'
AND (r.outcome=? OR (i.phase='recorded' AND r.outcome=?))
AND ds.state='active' AND ds.write_fence_version=5 AND ds.checkpoint_pending=0 AND ds.controller_epoch=?
AND dt.state='active' AND dt.write_fence_version=5 AND dt.checkpoint_pending=0 AND dt.controller_epoch=?
AND (i.epoch=? OR EXISTS (SELECT 1 FROM go_stable_agent_steer_route_claims p WHERE p.request_id=i.request_id AND p.claimed_epoch=? AND p.prior_epoch=? AND p.source_task=i.source_task AND p.target_task=i.target_task AND p.namespace=i.namespace AND p.runtime_instance=i.runtime_instance AND p.source_session=i.source_session AND p.source_generation=i.source_generation AND p.target_session=i.target_session AND p.target_generation=i.target_generation AND p.source_runtime_id=ds.daemon_runtime_id AND p.target_runtime_id=dt.daemon_runtime_id))
ON CONFLICT(request_id,claimed_epoch) DO NOTHING`, strconv.FormatUint(epoch, 10), prior, namespace, instance, string(stableIngressPending), `{"outcome":"completed","result":{"type":"ack"}}`, prior, prior, prior, prior, strconv.FormatUint(epoch-2, 10))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	var after int64
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
		return err
	}
	if after-before != count {
		return errors.New("agent steer route claim had unexpected side effects")
	}
	return nil
}
