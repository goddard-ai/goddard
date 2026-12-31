package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// reportSettledAgentSteerUnderControl publishes and reports only an exact,
// already-settled steer. The caller holds the controller ingress gate.
// publish must be nonblocking, route-fenced, and idempotent for delivery ID;
// it must not access this database. A failed report can then retry safely.
func (m *StableRuntimeManager) reportSettledAgentSteerUnderControl(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, source, target string, request runtimeipc.ForwardedRequest, publish func(string, string, string, string, json.RawMessage) error, release func(string, string, string)) error {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil || service == nil || publish == nil {
		return errors.New("agent steer reporting is unavailable")
	}
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	namespace, instance := controller.Identity()
	epoch := controller.Grant().Epoch
	observed, err := service.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
	if err != nil {
		return err
	}
	if observed == nil || !observed.Forwarded || observed.Request.RequestID != request.RequestID || observed.Request.Session != request.Session || observed.Request.GrantID != request.GrantID || observed.Request.Class != request.Class || observed.Request.DeadlineMS != request.DeadlineMS || !bytes.Equal(observed.Request.Subject, request.Subject) {
		return errors.New("agent steer host request changed")
	}
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	recovered, err := loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, epoch, request)
	if err != nil || recovered == nil || !recovered.settled {
		return errors.New("agent steer settlement requires reconciliation")
	}
	if recovered.reported {
		return nil
	}
	readProof := func(task string) (agentPromptRouteProof, error) {
		link, e := LoadStableLink(ctx, conn, task)
		if e != nil || link == nil {
			return agentPromptRouteProof{}, errors.New("agent steer route is unavailable")
		}
		var runtime string
		if e = conn.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, task).Scan(&runtime); e != nil {
			return agentPromptRouteProof{}, e
		}
		return agentPromptRouteProof{link: *link, runtime: runtime, epoch: epoch}, nil
	}
	sourceProof, err := readProof(source)
	if err != nil {
		return err
	}
	targetProof := sourceProof
	if source != target {
		targetProof, err = readProof(target)
		if err != nil {
			return err
		}
	}
	intent := recovered.intent
	if sourceProof.link.Namespace != namespace || sourceProof.link.RuntimeInstance != instance || sourceProof.link.RuntimeSessionID != request.Session.SessionID || sourceProof.link.Generation != request.Session.Generation || targetProof.link.Namespace != namespace || targetProof.link.RuntimeInstance != instance || targetProof.link.RuntimeSessionID != intent.TargetSession.SessionID || targetProof.link.Generation != intent.TargetSession.Generation {
		return errors.New("agent steer reporting route changed")
	}
	cert := &agentPromptRouteCertification{source: sourceProof}
	if source != target {
		cert.target = &targetProof
	}
	if err = cert.begin(ctx, conn, source, target); err != nil {
		return err
	}
	fields, err := strictFields(request.Subject, "prompt")
	if err != nil {
		return err
	}
	receiptFields, err := strictFields(recovered.receipt.Disposition, "state", "detail")
	if err != nil {
		return err
	}
	kind := "steerAccepted"
	var payload json.RawMessage
	if jsonString(receiptFields["state"]) == "rejected" {
		kind = "steerRejected"
		payload, err = json.Marshal(map[string]any{"message": jsonString(fields["prompt"]), "submissionId": intent.Delivery, "reason": jsonString(receiptFields["detail"]), "reasonI18n": nil, "hidden": false})
	} else {
		payload, err = agentSteerAcceptedPayload(intent, jsonString(fields["prompt"]))
	}
	if err != nil {
		return err
	}
	var disposition struct {
		State  string          `json:"state"`
		Result json.RawMessage `json:"result"`
	}
	if json.Unmarshal(observed.Disposition, &disposition) != nil {
		return errors.New("invalid agent steer host disposition")
	}
	if disposition.State == "completed" {
		if err = validateAgentSteerHostResult(disposition.Result); err != nil {
			return err
		}
	} else if disposition.State != "forwarded" && disposition.State != "uncertain" {
		return errors.New("agent steer host outcome changed")
	}
	if err = publish(target, targetProof.runtime, intent.Delivery, kind, payload); err != nil {
		return err
	}
	if disposition.State != "completed" {
		record, err := service.ServiceResult(ctx, epoch, request.RequestID, json.RawMessage(`{"outcome":"completed","result":{"type":"ack"}}`))
		if err != nil {
			return err
		}
		var result struct {
			Disposition struct {
				State  string          `json:"state"`
				Result json.RawMessage `json:"result"`
			} `json:"disposition"`
		}
		if json.Unmarshal(record, &result) != nil || result.Disposition.State != "completed" || validateAgentSteerHostResult(result.Disposition.Result) != nil {
			return errors.New("agent steer host did not confirm completion")
		}
		// ServiceResult can report success while the host has buffered an
		// undurable journal write. Inspection refuses while persistence is
		// unhealthy, so require it to observe the same completed result.
		confirmed, err := service.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
		if err != nil || confirmed == nil || confirmed.Request.RequestID != request.RequestID || confirmed.Request.Session != request.Session || confirmed.Request.GrantID != request.GrantID || confirmed.Request.Class != request.Class || confirmed.Request.DeadlineMS != request.DeadlineMS || !bytes.Equal(confirmed.Request.Subject, request.Subject) {
			return errors.New("agent steer host completion is not durable")
		}
		if json.Unmarshal(confirmed.Disposition, &disposition) != nil || disposition.State != "completed" || validateAgentSteerHostResult(disposition.Result) != nil {
			return errors.New("agent steer host completion changed")
		}
	}
	if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_agent_steer_reports (request_id TEXT PRIMARY KEY, command_id TEXT NOT NULL, delivery_id TEXT NOT NULL)`); err != nil {
		return err
	}
	var before, after int64
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_reports(request_id,command_id,delivery_id) VALUES(?,?,?)`, request.RequestID, intent.Command, intent.Delivery); err != nil {
		return err
	}
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil || after-before != 1 {
		return errors.New("agent steer report had unexpected write effects")
	}
	present, err := daemonRouteFencesPresent(ctx, conn)
	if err != nil || !present {
		return errors.New("agent steer route fences changed")
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		return err
	}
	if release != nil {
		release(target, targetProof.runtime, intent.Delivery)
	}
	return nil
}

func validateAgentSteerHostResult(raw json.RawMessage) error {
	var result map[string]json.RawMessage
	fields, err := strictFields(raw, "type")
	if err != nil || json.Unmarshal(raw, &result) != nil || len(result) != 1 || jsonString(fields["type"]) != "ack" {
		return errors.New("agent steer host result changed")
	}
	return nil
}
