package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// A reported result releases the switch fence only when the complete stored
// request, settlement, host receipt and reporting identity still agree.
func hasUnreportedAgentSteer(ctx context.Context, conn *sql.Conn, task string) (bool, error) {
	return hasUnreportedAgentSteerWhere(ctx, conn, `(source_task=? OR target_task=?)`, task, task)
}

func hasUnreportedAgentSteerForHost(ctx context.Context, conn *sql.Conn, namespace, instance string) (bool, error) {
	return hasUnreportedAgentSteerWhere(ctx, conn, `namespace=? AND runtime_instance=?`, namespace, instance)
}

func hasUnreportedAgentSteerWhere(ctx context.Context, conn *sql.Conn, where string, args ...any) (bool, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_intents')`).Scan(&exists); err != nil || !exists {
		return false, err
	}
	type item struct {
		source, target, namespace, instance, deadline, epoch string
		generation                                           int64
		request                                              runtimeipc.ForwardedRequest
	}
	var invalidTombstone bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_agent_steer_intents WHERE `+where+` AND phase='redacted' AND (subject_json IS NOT 'null' OR action_json IS NOT 'null' OR receipt_json IS NOT NULL))`, args...).Scan(&invalidTombstone); err != nil || invalidTombstone {
		return invalidTombstone, err
	}
	rows, err := conn.QueryContext(ctx, `SELECT request_id,source_task,target_task,namespace,runtime_instance,source_session,source_generation,grant_id,class,subject_json,deadline_ms,epoch FROM go_stable_agent_steer_intents WHERE `+where+` AND (phase IS NULL OR phase!='redacted')`, args...)
	if err != nil {
		return false, err
	}
	var items []item
	for rows.Next() {
		var v item
		var subject string
		if err = rows.Scan(&v.request.RequestID, &v.source, &v.target, &v.namespace, &v.instance, &v.request.Session.SessionID, &v.generation, &v.request.GrantID, &v.request.Class, &subject, &v.deadline, &v.epoch); err != nil {
			rows.Close()
			return false, err
		}
		v.request.Subject = json.RawMessage(subject)
		items = append(items, v)
	}
	err = rows.Err()
	_ = rows.Close()
	if err != nil {
		return false, err
	}
	for _, v := range items {
		deadline, deadlineErr := strconv.ParseUint(v.deadline, 10, 64)
		epoch, epochErr := strconv.ParseUint(v.epoch, 10, 64)
		if deadlineErr != nil || epochErr != nil || v.generation < 0 {
			return true, nil
		}
		v.request.DeadlineMS = deadline
		v.request.Session.Generation = uint64(v.generation)
		recovered, err := loadAgentSteerForRequest(ctx, conn, v.source, v.target, v.namespace, v.instance, epoch, v.request)
		if err != nil || recovered == nil || !recovered.reported {
			return true, nil
		}
	}
	return false, nil
}
