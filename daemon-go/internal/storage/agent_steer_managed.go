package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"reflect"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// prepareManagedAgentSteerUnderControl performs the nonblocking preparation
// phase only. The caller holds the source controller ingress gate and any
// Boss/rotation operation gate; authorize reads current transaction-local
// authority. It must not dispatch or report success until later phases have
// implemented durable attempts and receipt reconciliation.
func (m *StableRuntimeManager) prepareManagedAgentSteerUnderControl(ctx context.Context, settings AgentPromptSettings, controller agentPromptController, inspector agentPromptInspector, source, target string, request runtimeipc.ForwardedRequest, command, delivery string, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error, advance ...agentSteerFenceAdvance) (*agentSteerIntent, error) {
	if len(advance) > 1 {
		return nil, errors.New("invalid agent steer compatibility advance")
	}
	var guard agentSteerFenceAdvance
	if len(advance) == 1 {
		guard = advance[0]
	}
	return m.withManagedAgentSteerUnderControl(ctx, settings, controller, inspector, source, target, request, command, delivery, nowMS, authorize, guard, nil, nil)
}

// beginManagedAgentSteerAttemptUnderControl rechecks the host, task owners,
// settings and attributed input before committing the one-way attempt. The
// caller still holds the Boss/rotation gate and may contact the host only
// after this returns successfully and its transaction has committed.
func (m *StableRuntimeManager) beginManagedAgentSteerAttemptUnderControl(ctx context.Context, settings AgentPromptSettings, controller agentPromptController, inspector agentPromptInspector, prepared agentSteerIntent, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error) (*agentSteerIntent, error) {
	return m.withManagedAgentSteerUnderControl(ctx, settings, controller, inspector, prepared.Source, prepared.Target, prepared.Request, prepared.Command, prepared.Delivery, nowMS, authorize, nil, &prepared, nil)
}

// beginAndDispatchManagedAgentSteerUnderControl reserves the command stream
// before committing the attempt, then holds both active task owners and the
// session write gate until the single host send returns. It does not publish
// or settle ingress; the caller must retain and reconcile an uncertain result.
func (m *StableRuntimeManager) beginAndDispatchManagedAgentSteerUnderControl(ctx context.Context, settings AgentPromptSettings, controller *runtimeipc.SharedController, inspector agentPromptInspector, prepared agentSteerIntent, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error) (*agentSteerIntent, *runtimeipc.CommandReceipt, error) {
	if ctx == nil || controller == nil {
		return nil, nil, errors.New("agent steer controller is unavailable")
	}
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	var attempted *agentSteerIntent
	var receipt *runtimeipc.CommandReceipt
	err := controller.WithTrySingleCommand(ctx, func(send func(string, *runtimeipc.SessionRef, json.RawMessage) (runtimeipc.CommandReceipt, error)) error {
		var err error
		attempted, err = m.withManagedAgentSteerUnderControl(ctx, settings, controller, inspector, prepared.Source, prepared.Target, prepared.Request, prepared.Command, prepared.Delivery, nowMS, authorize, nil, &prepared, func(intent agentSteerIntent) error {
			action, err := runtimeipc.SteerAction(intent.Delivery, intent.Turn, intent.Input)
			if err != nil {
				return err
			}
			value, err := send(intent.Command, &intent.TargetSession, action)
			if err == nil {
				receipt = &value
			}
			return err
		})
		return err
	})
	return attempted, receipt, err
}

func (m *StableRuntimeManager) withManagedAgentSteerUnderControl(ctx context.Context, settings AgentPromptSettings, controller agentPromptController, inspector agentPromptInspector, source, target string, request runtimeipc.ForwardedRequest, command, delivery string, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error, advance agentSteerFenceAdvance, prepared *agentSteerIntent, dispatch func(agentSteerIntent) error) (*agentSteerIntent, error) {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || settings == nil || controller == nil || inspector == nil || nowMS == nil || authorize == nil {
		return nil, errors.New("agent steer preparation is unavailable")
	}
	var result *agentSteerIntent
	err := settings.withAgentPromptTools(func() error {
		namespace, instance := controller.Identity()
		epoch := controller.Grant().Epoch
		observed, err := inspector.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
		if err != nil {
			return err
		}
		fields, err := strictFields(request.Subject, "type", "taskId", "threadId", "provider", "prompt", "delivery")
		if err != nil || jsonString(fields["type"]) != "agentPrompt" || !matchesPromptTarget(fields, target) || strings.TrimSpace(jsonString(fields["prompt"])) == "" {
			return errors.New("invalid agent steer request")
		}
		if !m.mu.TryLock() {
			return errAgentPromptGateBusy
		}
		candidate := m.attachments[target]
		m.mu.Unlock()
		if candidate == nil || !candidate.mu.TryLock() {
			return errAgentPromptGateBusy
		}
		attachment := candidate.attachment
		if attachment == nil || !attachment.mu.TryLock() {
			candidate.mu.Unlock()
			return errAgentPromptGateBusy
		}
		link := attachment.row
		attachment.mu.Unlock()
		candidate.mu.Unlock()
		ref := runtimeipc.SessionRef{SessionID: link.RuntimeSessionID, Generation: link.Generation}
		pending, err := agentPromptPendingSnapshot(ctx, controller, epoch, ref)
		if err != nil {
			return err
		}
		targetRuntime := ""
		if source != target {
			if err = m.live.db.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, target).Scan(&targetRuntime); err != nil {
				return err
			}
		}
		withOwners := m.withAgentPromptOwners
		if dispatch != nil {
			if prepared == nil {
				return errors.New("agent steer dispatch requires a prepared intent")
			}
			withOwners = m.withAgentPromptActiveOwners
		}
		return withOwners(ctx, source, target, func(sender, recipient *ManagedStableAttachment) error {
			if sender.owner != controller || sender.ingress == nil || sender.ingress.life == nil || sender.ingress.life.Err() != nil || sender.ingress.session != request.Session || sender.attachment.needsAck || sender.attachment.gate.releasePending || sender.attachment.epoch != epoch || sender.attachment.row.Namespace != namespace || sender.attachment.row.RuntimeInstance != instance || sender.attachment.row.RuntimeSessionID != request.Session.SessionID || sender.attachment.row.Generation != request.Session.Generation {
				return errors.New("agent steer source owner changed")
			}
			if recipient != candidate || recipient.owner != controller || recipient.attachment.row != link || recipient.attachment.epoch != epoch || link.Namespace != namespace || link.RuntimeInstance != instance {
				return errAgentPromptGateBusy
			}
			gate := recipient.attachment.gate
			if recipient.attachment.needsAck || gate.releasePending || len(gate.inherited) != 0 || len(gate.cancelling) != 0 || recipient.localHold || recipient.switchStopConfirmed {
				return errAgentPromptGateBusy
			}
			if pending.RuntimeInstance != instance || pending.Session != ref || pending.Status != "live" || pending.OpenTurns == nil || pending.HighWater != link.AppliedSeq {
				return errAgentPromptGateBusy
			}
			if len(pending.OpenTurns) != 1 || gate.active == "" || pending.OpenTurns[0] != gate.active {
				return errAgentPromptSteerRequired
			}
			live := m.live
			if !live.writeMu.TryLock() {
				return errAgentPromptGateBusy
			}
			defer live.writeMu.Unlock()
			if !live.mu.TryLock() {
				return errAgentPromptGateBusy
			}
			sourceTrack, targetTrack := live.updates[source], live.updates[target]
			sourceState, targetState := live.sessions[source], live.sessions[target]
			if sourceTrack == nil || targetTrack == nil || sourceState == nil || targetState == nil || sourceTrack.reserved || targetTrack.reserved || sourceTrack.ephemeral || sourceTrack.cold || sourceTrack.missingDetail || sourceTrack.dirty || targetTrack.ephemeral || targetTrack.cold || targetTrack.missingDetail || targetTrack.dirty || sourceTrack.baseline == nil || targetTrack.baseline == nil || !sessionDetailLoaded(sourceState) || !sessionDetailLoaded(targetState) || metadataBool(sourceState, "boss_managed") || metadataBool(sourceState, "incognito") || targetTrack.columns.ArchivedAt != nil || metadataBool(targetState, "boss_managed") || metadataBool(targetState, "incognito") || metadataBool(targetState, "quarantined") {
				live.mu.Unlock()
				return ErrSessionWriteConflict
			}
			selector, _ := promptSelector(fields)
			if prepared == nil && selector.thread != "" && !selector.matchesCursor(targetState["provider_cursor"]) {
				live.mu.Unlock()
				return errAgentPromptIngressUncertain
			}
			senderEvidence := live.agentPromptSenderLocked(source)
			product := ""
			if prepared != nil {
				var turns []map[string]json.RawMessage
				if json.Unmarshal(targetState["turns"], &turns) != nil || len(turns) == 0 || jsonString(turns[len(turns)-1]["status"]) != "running" {
					live.mu.Unlock()
					return errors.New("agent steer product turn is not running")
				}
				product = jsonString(turns[len(turns)-1]["id"])
			}
			sourceTrack.reserved = true
			targetTrack.reserved = true
			live.mu.Unlock()
			defer func() {
				live.mu.Lock()
				sourceTrack.reserved = false
				targetTrack.reserved = false
				live.mu.Unlock()
			}()
			input := jsonString(fields["prompt"])
			if source != target {
				input = agentPromptEnvelope(target, senderEvidence, input)
			}
			intent := agentSteerIntent{Request: request, Source: source, Target: target, Namespace: namespace, Instance: instance, TargetSession: ref, Command: command, Delivery: delivery, Turn: gate.active, Input: input, Epoch: epoch}
			cert := &agentPromptRouteCertification{source: agentPromptRouteProof{link: sender.attachment.row, runtime: sender.ingressRuntime, epoch: epoch}}
			if source != target {
				cert.target = &agentPromptRouteProof{link: link, runtime: targetRuntime, epoch: epoch}
			}
			if prepared == nil {
				if err := prepareCertifiedAgentSteer(ctx, live.db, intent, observed, nowMS, authorize, cert, advance); err != nil {
					return err
				}
			} else {
				if !reflect.DeepEqual(intent, *prepared) {
					return errors.New("prepared agent steer changed before dispatch")
				}
				intent.ProductTurn = product
				if err := beginCertifiedAgentSteerAttempt(ctx, live.db, intent, observed, nowMS, authorize, cert); err != nil {
					return err
				}
			}
			result = &intent
			if dispatch != nil {
				return withCertifiedAgentSteerDispatch(ctx, live.db, cert, intent, dispatch)
			}
			return nil
		})
	})
	return result, err
}

// Retain SQLite's writer reservation through the send as well as the local
// task gates. Another process can otherwise delete or replace a route after
// the attempt commits but before the host sees the action.
func withCertifiedAgentSteerDispatch(ctx context.Context, db *sql.DB, cert *agentPromptRouteCertification, intent agentSteerIntent, dispatch func(agentSteerIntent) error) error {
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	if err = cert.begin(ctx, conn, intent.Source, intent.Target); err != nil {
		return err
	}
	outcome, found, err := readStableAgentPromptReceipt(ctx, conn, intent.Source, intent.Request.Session, intent.Request, intent.Namespace, intent.Instance)
	if err != nil {
		return err
	}
	if !found || !bytes.Equal(outcome, stableIngressPending) {
		return errors.New("agent steer ingress receipt changed before dispatch")
	}
	action, err := runtimeipc.SteerAction(intent.Delivery, intent.Turn, intent.Input)
	if err != nil {
		return err
	}
	var current bool
	err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_agent_steer_intents WHERE request_id=? AND command_id=? AND delivery_id=? AND source_task=? AND target_task=? AND namespace=? AND runtime_instance=? AND source_session=? AND source_generation=? AND grant_id=? AND class=? AND subject_json=? AND deadline_ms=? AND target_session=? AND target_generation=? AND turn_id=? AND product_turn_id=? AND action_json=? AND epoch=? AND phase='attempting' AND receipt_json IS NULL)`, intent.Request.RequestID, intent.Command, intent.Delivery, intent.Source, intent.Target, intent.Namespace, intent.Instance, intent.Request.Session.SessionID, int64(intent.Request.Session.Generation), intent.Request.GrantID, intent.Request.Class, string(intent.Request.Subject), strconv.FormatUint(intent.Request.DeadlineMS, 10), intent.TargetSession.SessionID, int64(intent.TargetSession.Generation), intent.Turn, intent.ProductTurn, string(action), strconv.FormatUint(intent.Epoch, 10)).Scan(&current)
	if err != nil {
		return err
	}
	if !current {
		return errors.New("agent steer attempt changed before dispatch")
	}
	return dispatch(intent)
}
