package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// settleManagedAgentSteer records an accepted direct-task steer in the
// target transcript and completes its pending ingress receipt atomically.
// The caller must publish the returned event and report the durable receipt;
// this private path does neither and does not dispatch or retry the action.
func (m *StableRuntimeManager) settleManagedAgentSteer(ctx context.Context, controller *runtimeipc.SharedController, intent agentSteerIntent, now uint64) (json.RawMessage, error) {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil || now > math.MaxInt64 {
		return nil, errors.New("agent steer settlement is unavailable")
	}
	var event json.RawMessage
	err := controller.WithIngressControl(ctx, func() error {
		var e error
		event, e = m.settleManagedAgentSteerUnderControl(ctx, controller, intent, now)
		return e
	})
	return event, err
}

func (m *StableRuntimeManager) settleManagedAgentSteerUnderControl(ctx context.Context, controller *runtimeipc.SharedController, intent agentSteerIntent, now uint64) (json.RawMessage, error) {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil || now > math.MaxInt64 {
		return nil, errors.New("agent steer settlement is unavailable")
	}
	if !m.live.writeMu.TryLock() {
		return nil, errAgentPromptGateBusy
	}
	if !m.live.mu.TryLock() {
		m.live.writeMu.Unlock()
		return nil, errAgentPromptGateBusy
	}
	track := m.live.updates[intent.Target]
	if track == nil || track.reserved || track.cold || track.missingDetail || track.ephemeral || track.baseline == nil || !sessionDetailLoaded(m.live.sessions[intent.Target]) {
		m.live.mu.Unlock()
		m.live.writeMu.Unlock()
		return nil, ErrSessionWriteConflict
	}
	snapshot, columns := cloneSession(m.live.sessions[intent.Target]), cloneColumns(track.columns)
	m.live.mu.Unlock()
	m.live.writeMu.Unlock()
	var event json.RawMessage
	err := func() error {
		namespace, instance := controller.Identity()
		epoch := controller.Grant().Epoch
		if namespace != intent.Namespace || instance != intent.Instance || epoch != intent.Epoch {
			return errors.New("agent steer settlement host changed")
		}
		var targetRuntime string
		if intent.Source != intent.Target {
			if err := m.live.db.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, intent.Target).Scan(&targetRuntime); err != nil {
				return err
			}
		}
		return m.withAgentPromptOwners(ctx, intent.Source, intent.Target, func(sender, recipient *ManagedStableAttachment) error {
			if sender.owner != controller || recipient == nil || recipient.owner != controller || sender.attachment.epoch != epoch || recipient.attachment.epoch != epoch {
				return errors.New("agent steer settlement owner changed")
			}
			source, target := sender.attachment.row, recipient.attachment.row
			if source.Namespace != namespace || source.RuntimeInstance != instance || source.RuntimeSessionID != intent.Request.Session.SessionID || source.Generation != intent.Request.Session.Generation || target.Namespace != namespace || target.RuntimeInstance != instance || target.RuntimeSessionID != intent.TargetSession.SessionID || target.Generation != intent.TargetSession.Generation {
				return errors.New("agent steer settlement runtime changed")
			}
			cert := &agentPromptRouteCertification{source: agentPromptRouteProof{link: source, runtime: sender.ingressRuntime, epoch: epoch}}
			if intent.Source != intent.Target {
				cert.target = &agentPromptRouteProof{link: target, runtime: targetRuntime, epoch: epoch}
			}
			fields, err := strictFields(intent.Request.Subject, "type", "taskId", "threadId", "provider", "prompt")
			if err != nil || jsonString(fields["type"]) != "agentPrompt" || !matchesPromptTarget(fields, intent.Target) {
				return errors.New("invalid agent steer request")
			}
			message := jsonString(fields["prompt"])
			updated, candidate, err := projectAcceptedAgentSteer(columns, snapshot, intent, message, now)
			if err != nil {
				return err
			}
			change := LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: updated, certifyRoute: &target, certifyEpoch: epoch}
			if err = m.live.applySessionChangesWithTree(ctx, []LiveSessionChange{change}, nil, func(ctx context.Context, conn *sql.Conn) error {
				return settleAcceptedAgentSteer(ctx, conn, cert, intent)
			}, "", false, nil, nil, true); err != nil {
				return err
			}
			event, err = agentSteerAcceptedPayload(intent, message)
			return err
		})
	}()
	return event, err
}

// Match the stored message ID across controller and daemon replacement.
// Without this ID a desktop client falls back to its pending composer FIFO.
func agentSteerAcceptedPayload(intent agentSteerIntent, message string) (json.RawMessage, error) {
	return json.Marshal(map[string]any{"message": message, "sentByTask": intent.Source, "hidden": false, "reportTrigger": nil, "submissionId": intent.Delivery})
}

func projectAcceptedAgentSteer(columns SessionColumns, snapshot map[string]json.RawMessage, intent agentSteerIntent, message string, now uint64) (SessionColumns, map[string]json.RawMessage, error) {
	// Acceptance is an observed fact, so a subsequent archive must not erase
	// the message that the provider already received.
	if !sessionDetailLoaded(snapshot) || message == "" {
		return columns, nil, errors.New("agent steer target requires reconciliation")
	}
	var turns, messages []map[string]json.RawMessage
	if json.Unmarshal(snapshot["turns"], &turns) != nil || json.Unmarshal(snapshot["messages"], &messages) != nil {
		return columns, nil, errors.New("invalid agent steer transcript")
	}
	turnFound := false
	for _, turn := range turns {
		turnFound = turnFound || jsonString(turn["id"]) == intent.ProductTurn
	}
	if !turnFound {
		return columns, nil, errors.New("agent steer product turn is unavailable")
	}
	for _, existing := range messages {
		if jsonString(existing["id"]) == intent.Delivery {
			return columns, nil, errors.New("agent steer message identity already exists")
		}
	}
	queue, err := savedQueue(snapshot)
	if err != nil {
		return columns, nil, err
	}
	for _, entry := range queue {
		if entry.id == intent.Delivery {
			return columns, nil, errors.New("agent steer message identity is already queued")
		}
	}
	encoded, err := json.Marshal(map[string]any{"id": intent.Delivery, "turn_id": intent.ProductTurn, "role": "user", "content": message, "created_at": now, "streaming": false, "sent_by_task": intent.Source})
	if err != nil {
		return columns, nil, err
	}
	var entry map[string]json.RawMessage
	if err = json.Unmarshal(encoded, &entry); err != nil {
		return columns, nil, err
	}
	messages = append(messages, entry)
	candidate := cloneSession(snapshot)
	candidate["messages"], err = json.Marshal(messages)
	if err != nil {
		return columns, nil, err
	}
	columns = cloneColumns(columns)
	columns.UpdatedAt, columns.LastReplyAt = now, clonePtr(&now)
	candidate["updated_at"], _ = json.Marshal(now)
	candidate["last_reply_at"], _ = json.Marshal(now)
	return columns, candidate, nil
}

func settleAcceptedAgentSteer(ctx context.Context, conn *sql.Conn, cert *agentPromptRouteCertification, intent agentSteerIntent) error {
	if err := cert.begin(ctx, conn, intent.Source, intent.Target); err != nil {
		return err
	}
	outcome, found, err := readStableAgentPromptReceipt(ctx, conn, intent.Source, intent.Request.Session, intent.Request, intent.Namespace, intent.Instance)
	if err != nil || !found || !bytes.Equal(outcome, stableIngressPending) {
		return errors.New("agent steer ingress receipt changed")
	}
	action, err := runtimeipc.SteerAction(intent.Delivery, intent.Turn, intent.Input)
	if err != nil {
		return err
	}
	var receiptJSON string
	err = conn.QueryRowContext(ctx, `SELECT receipt_json FROM go_stable_agent_steer_intents WHERE request_id=? AND command_id=? AND delivery_id=? AND source_task=? AND target_task=? AND namespace=? AND runtime_instance=? AND source_session=? AND source_generation=? AND grant_id=? AND class=? AND subject_json=? AND deadline_ms=? AND target_session=? AND target_generation=? AND turn_id=? AND product_turn_id=? AND action_json=? AND epoch=? AND phase='recorded'`, intent.Request.RequestID, intent.Command, intent.Delivery, intent.Source, intent.Target, intent.Namespace, intent.Instance, intent.Request.Session.SessionID, int64(intent.Request.Session.Generation), intent.Request.GrantID, intent.Request.Class, string(intent.Request.Subject), strconv.FormatUint(intent.Request.DeadlineMS, 10), intent.TargetSession.SessionID, int64(intent.TargetSession.Generation), intent.Turn, intent.ProductTurn, string(action), strconv.FormatUint(intent.Epoch, 10)).Scan(&receiptJSON)
	if err != nil {
		return err
	}
	var receipt runtimeipc.CommandReceipt
	if json.Unmarshal([]byte(receiptJSON), &receipt) != nil || receipt.CommandID != intent.Command || !validAgentSteerDisposition(receipt.Disposition) {
		return errors.New("invalid agent steer receipt")
	}
	fields, err := strictFields(receipt.Disposition, "state")
	if err != nil || jsonString(fields["state"]) != "providerAccepted" {
		return errors.New("agent steer is not confirmed accepted")
	}
	if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_agent_steer_settlements (request_id TEXT PRIMARY KEY, command_id TEXT NOT NULL, delivery_id TEXT NOT NULL)`); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_settlements(request_id,command_id,delivery_id) VALUES(?,?,?)`, intent.Request.RequestID, intent.Command, intent.Delivery); err != nil {
		return err
	}
	completed := `{"outcome":"completed","result":{"type":"ack"}}`
	result, err := conn.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome=? WHERE request_id=? AND session_id=? AND generation=? AND class=? AND outcome=?`, completed, intent.Request.RequestID, intent.Source, int64(intent.Request.Session.Generation), intent.Request.Class, string(stableIngressPending))
	if err != nil {
		return err
	}
	if count, e := result.RowsAffected(); e != nil || count != 1 {
		return errors.New("agent steer ingress settlement changed")
	}
	var after int64
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
		return err
	}
	want := int64(2)
	if cert.sourceClean && !cert.same {
		want++
	}
	if after-cert.before != want {
		return errors.New("agent steer settlement had unexpected write effects")
	}
	if cert.sourceClean && !cert.same {
		if err = finishDaemonRouteWrite(ctx, conn, cert.source.link, cert.source.epoch, false); err != nil {
			return err
		}
	}
	present, err := daemonRouteFencesPresent(ctx, conn)
	if err != nil || !present {
		return errors.New("agent steer route fences changed")
	}
	return nil
}
