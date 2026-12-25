package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strconv"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type recoveredAgentSteer struct {
	intent   agentSteerIntent
	phase    string
	receipt  *runtimeipc.CommandReceipt
	settled  bool
	reported bool
	expired  bool
}

// loadAgentSteerForRequest reconstructs only an exact, same-host and
// same-epoch request. It is read-only: the caller must revalidate ownership
// under its lifecycle gates before dispatch, settlement, or reporting.
func loadAgentSteerForRequest(ctx context.Context, conn *sql.Conn, source, target, namespace, instance string, epoch uint64, request runtimeipc.ForwardedRequest) (*recoveredAgentSteer, error) {
	if ctx == nil || conn == nil || namespace == "" || epoch == 0 {
		return nil, errors.New("agent steer recovery is unavailable")
	}
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_intents')`).Scan(&exists); err != nil || !exists {
		return nil, err
	}
	var r recoveredAgentSteer
	var sourceGeneration, targetGeneration int64
	var storedSource, storedTarget, storedNamespace, storedInstance, sourceSession, grant, class, subject, deadline, targetSession, action, storedEpoch string
	var product, receipt sql.NullString
	err := conn.QueryRowContext(ctx, `SELECT command_id,delivery_id,source_task,target_task,namespace,runtime_instance,source_session,source_generation,grant_id,class,subject_json,deadline_ms,target_session,target_generation,turn_id,product_turn_id,action_json,epoch,phase,receipt_json FROM go_stable_agent_steer_intents WHERE request_id=?`, request.RequestID).Scan(&r.intent.Command, &r.intent.Delivery, &storedSource, &storedTarget, &storedNamespace, &storedInstance, &sourceSession, &sourceGeneration, &grant, &class, &subject, &deadline, &targetSession, &targetGeneration, &r.intent.Turn, &product, &action, &storedEpoch, &r.phase, &receipt)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	invalid := errors.New("agent steer recovery identity requires reconciliation")
	if r.phase == "redacted" || sourceGeneration < 0 || targetGeneration < 0 || storedSource != source || storedTarget != target || storedNamespace != namespace || storedInstance != instance || sourceSession != request.Session.SessionID || uint64(sourceGeneration) != request.Session.Generation || grant != request.GrantID || class != request.Class || subject != string(request.Subject) || deadline != strconv.FormatUint(request.DeadlineMS, 10) || storedEpoch != strconv.FormatUint(epoch, 10) {
		return nil, invalid
	}
	for _, id := range []string{request.RequestID, source, target, instance, sourceSession, grant, targetSession, r.intent.Command, r.intent.Delivery, r.intent.Turn} {
		normal, e := wireuuid.Normalize(id)
		if e != nil || normal != id || id == "00000000-0000-0000-0000-000000000000" {
			return nil, invalid
		}
	}
	var decoded struct {
		Op, DeliveryID, TurnID, Input string
	}
	if json.Unmarshal([]byte(action), &decoded) != nil || decoded.Op != "steer" || decoded.DeliveryID != r.intent.Delivery || decoded.TurnID != r.intent.Turn || strings.TrimSpace(decoded.Input) == "" {
		return nil, invalid
	}
	canonical, err := runtimeipc.SteerAction(decoded.DeliveryID, decoded.TurnID, decoded.Input)
	if err != nil || !bytes.Equal(canonical, []byte(action)) {
		return nil, invalid
	}
	if !oneOf(r.phase, "prepared", "attempting", "recorded") || (r.phase == "prepared") != !product.Valid || (r.phase == "recorded") != receipt.Valid {
		return nil, invalid
	}
	if product.Valid {
		normal, e := wireuuid.Normalize(product.String)
		if e != nil || normal != product.String || normal == "00000000-0000-0000-0000-000000000000" {
			return nil, invalid
		}
		r.intent.ProductTurn = product.String
	}
	if receipt.Valid {
		var value runtimeipc.CommandReceipt
		if json.Unmarshal([]byte(receipt.String), &value) != nil || value.CommandID != r.intent.Command || !validAgentSteerDisposition(value.Disposition) {
			return nil, invalid
		}
		r.receipt = &value
	}
	r.intent.Request, r.intent.Source, r.intent.Target = request, source, target
	r.intent.Request.Subject = append(json.RawMessage(nil), request.Subject...)
	r.intent.Namespace, r.intent.Instance, r.intent.Epoch = namespace, instance, epoch
	r.intent.TargetSession = runtimeipc.SessionRef{SessionID: targetSession, Generation: uint64(targetGeneration)}
	r.intent.Input = decoded.Input
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_settlements')`).Scan(&exists); err != nil {
		return nil, err
	}
	if exists {
		var command, delivery string
		err = conn.QueryRowContext(ctx, `SELECT command_id,delivery_id FROM go_stable_agent_steer_settlements WHERE request_id=?`, request.RequestID).Scan(&command, &delivery)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return nil, err
		}
		if err == nil {
			if command != r.intent.Command || delivery != r.intent.Delivery {
				return nil, invalid
			}
			r.settled = true
		}
	}
	outcome, found, err := readStableAgentPromptReceipt(ctx, conn, source, request.Session, request, namespace, instance)
	if err != nil {
		return nil, err
	}
	var admissionEpoch string
	if err = conn.QueryRowContext(ctx, `SELECT epoch FROM go_stable_agent_prompt_admissions WHERE request_id=?`, request.RequestID).Scan(&admissionEpoch); errors.Is(err, sql.ErrNoRows) {
		return nil, invalid
	} else if err != nil {
		return nil, err
	}
	if admissionEpoch != storedEpoch {
		return nil, invalid
	}
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_expirations')`).Scan(&exists); err != nil {
		return nil, err
	}
	if exists {
		var command, delivery string
		err = conn.QueryRowContext(ctx, `SELECT command_id,delivery_id FROM go_stable_agent_steer_expirations WHERE request_id=?`, request.RequestID).Scan(&command, &delivery)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return nil, err
		}
		if err == nil {
			if command != r.intent.Command || delivery != r.intent.Delivery || r.phase != "prepared" || r.settled {
				return nil, invalid
			}
			r.expired, r.reported = true, true
		}
	}
	if !found || (r.expired && string(outcome) != agentSteerExpiredOutcome) || (r.settled && (r.phase != "recorded" || string(outcome) != `{"outcome":"completed","result":{"type":"ack"}}`)) || (!r.settled && !r.expired && !bytes.Equal(outcome, stableIngressPending)) {
		return nil, invalid
	}
	if r.settled {
		fields, e := strictFields(r.receipt.Disposition, "state")
		if e != nil || !oneOf(jsonString(fields["state"]), "providerAccepted", "rejected") {
			return nil, invalid
		}
	}
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_reports')`).Scan(&exists); err != nil {
		return nil, err
	}
	if exists {
		var command, delivery string
		err = conn.QueryRowContext(ctx, `SELECT command_id,delivery_id FROM go_stable_agent_steer_reports WHERE request_id=?`, request.RequestID).Scan(&command, &delivery)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return nil, err
		}
		if err == nil {
			if !r.settled || r.expired || command != r.intent.Command || delivery != r.intent.Delivery {
				return nil, invalid
			}
			r.reported = true
		}
	}
	return &r, nil
}
