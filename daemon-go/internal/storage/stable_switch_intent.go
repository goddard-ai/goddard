package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type switchStopIntent struct {
	Command, Instance, Session string
	Generation                 uint64
}

type agentRetirementEvidence struct {
	Root       string                          `json:"root"`
	Descriptor string                          `json:"descriptor"`
	Evidence   runtimeipc.AgentIngressEvidence `json:"evidence"`
}

const agentRetirementSchema = `CREATE TABLE IF NOT EXISTS go_stable_agent_retirements (
 task_id TEXT PRIMARY KEY, command_id TEXT NOT NULL, evidence_json TEXT NOT NULL)`

func loadAgentRetirement(ctx context.Context, conn *sql.Conn, task, command string) (*agentRetirementEvidence, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_retirements')`).Scan(&exists); err != nil || !exists {
		return nil, err
	}
	var raw, storedCommand string
	err := conn.QueryRowContext(ctx, `SELECT command_id,evidence_json FROM go_stable_agent_retirements WHERE task_id=?`, task).Scan(&storedCommand, &raw)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if storedCommand != command {
		return nil, errors.New("agent retirement command changed")
	}
	var proof agentRetirementEvidence
	if json.Unmarshal([]byte(raw), &proof) != nil || proof.Root == "" || proof.Descriptor == "" || proof.Evidence.ClaimID == "" || proof.Evidence.GrantID == "" {
		return nil, errors.New("invalid agent retirement evidence")
	}
	return &proof, nil
}

func loadSwitchStop(ctx context.Context, conn *sql.Conn, task string) (*switchStopIntent, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_switch_stops')`).Scan(&exists); err != nil || !exists {
		return nil, err
	}
	var intent switchStopIntent
	err := conn.QueryRowContext(ctx, `SELECT command_id,runtime_instance,runtime_session_id,generation FROM go_stable_switch_stops WHERE task_id=?`, task).Scan(&intent.Command, &intent.Instance, &intent.Session, &intent.Generation)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	for _, id := range []*string{&intent.Command, &intent.Instance, &intent.Session} {
		normalized, err := wireuuid.Normalize(*id)
		if err != nil || normalized != *id {
			return nil, errors.New("invalid provider stop identity")
		}
	}
	return &intent, nil
}

// Only a definitive refusal proves this stop cannot later terminate the host.
func switchStopDefinitivelyRefused(receipt *runtimeipc.CommandReceipt, command string) bool {
	if receipt == nil || receipt.CommandID != command {
		return false
	}
	fields, err := strictFields(receipt.Disposition, "state", "outcome", "code", "detail", "eventSequence")
	if err != nil {
		return false
	}
	switch jsonString(fields["state"]) {
	case "rejected":
		var detail string
		return oneOf(jsonString(fields["code"]), "unknownSession", "generationMismatch", "fenced", "held", "providerRefused", "spawnFailed", "invalidAction", "requiresReplacement", "alreadyResolved", "unknownRequest", "interrupted", "capacity", "stale") && saveNonNull(fields["detail"]) && json.Unmarshal(fields["detail"], &detail) == nil
	default:
		return false
	}
}

// A completed receipt and a terminated inventory establish the original stop.
func switchStopCompleted(receipt *runtimeipc.CommandReceipt, command string) bool {
	if receipt == nil || receipt.CommandID != command {
		return false
	}
	fields, err := strictFields(receipt.Disposition, "state", "outcome", "eventSequence")
	if err != nil || jsonString(fields["state"]) != "terminal" {
		return false
	}
	outcome, err := strictFields(fields["outcome"], "kind")
	if err != nil || jsonString(outcome["kind"]) != "completed" {
		return false
	}
	if saveNonNull(fields["eventSequence"]) {
		var seq uint64
		if json.Unmarshal(fields["eventSequence"], &seq) != nil {
			return false
		}
	}
	return true
}

func clearRefusedSwitchStop(ctx context.Context, conn *sql.Conn, row StableLink, intent switchStopIntent) error {
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	if stored == nil || *stored != row {
		return ErrSessionWriteConflict
	}
	if err = deleteSwitchStop(ctx, conn, row, intent.Command); err != nil {
		return err
	}
	_, err = conn.ExecContext(ctx, "COMMIT")
	return err
}

// The original stop command is durable before host contact. A missing host
// receipt never permits another command identity or a replacement provider.
const stableSwitchStopSchema = `CREATE TABLE IF NOT EXISTS go_stable_switch_stops (
 task_id TEXT PRIMARY KEY, command_id TEXT NOT NULL UNIQUE,
 runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL)`

func ensureNoPendingSwitchStop(ctx context.Context, conn *sql.Conn, task string) error {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_switch_stops')`).Scan(&exists); err != nil || !exists {
		return err
	}
	var pending bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_switch_stops WHERE task_id=?)`, task).Scan(&pending); err != nil {
		return err
	}
	if pending {
		return errors.New("provider stop requires reconciliation")
	}
	return nil
}

func switchStopCommandExists(ctx context.Context, conn *sql.Conn, first, second string) (bool, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_switch_stops')`).Scan(&exists); err != nil || !exists {
		return false, err
	}
	var collision bool
	err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_switch_stops WHERE command_id IN (?,?))`, first, second).Scan(&collision)
	return collision, err
}

func insertSwitchStop(ctx context.Context, conn *sql.Conn, row StableLink, command string, agent ...*agentRetirementEvidence) error {
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	if _, err := conn.ExecContext(ctx, stableSwitchStopSchema); err != nil {
		return err
	}
	if err := ensureNoPendingSwitchStop(ctx, conn, row.SessionID); err != nil {
		return err
	}
	if collision, err := agentSteerCommandExists(ctx, conn, command, command); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	if collision, err := deferredCancelCommandExists(ctx, conn, command, command); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	if collision, err := configCommandExists(ctx, conn, command, command); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_submission_intents')`).Scan(&exists); err != nil {
		return err
	}
	if exists {
		var collision bool
		if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_submission_intents WHERE submit_command_id=? OR permit_command_id=?)`, command, command).Scan(&collision); err != nil {
			return err
		}
		if collision {
			return errors.New("runtime command identity was already used")
		}
	}
	result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_switch_stops(task_id,command_id,runtime_instance,runtime_session_id,generation)
 SELECT session_id,?,runtime_instance,runtime_session_id,generation FROM stable_runtime_links
 WHERE session_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND applied_seq=? AND status='live'`, command, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), int64(row.AppliedSeq))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return ErrSessionWriteConflict
	}
	if len(agent) > 0 && agent[0] != nil {
		if _, err = conn.ExecContext(ctx, agentRetirementSchema); err != nil {
			return err
		}
		raw, e := json.Marshal(agent[0])
		if e != nil {
			return e
		}
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_retirements(task_id,command_id,evidence_json) VALUES(?,?,?)`, row.SessionID, command, string(raw)); err != nil {
			return err
		}
	}
	_, err = conn.ExecContext(ctx, "COMMIT")
	return err
}

func deleteSwitchStop(ctx context.Context, conn *sql.Conn, row StableLink, command string) error {
	result, err := conn.ExecContext(ctx, `DELETE FROM go_stable_switch_stops WHERE task_id=? AND command_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, command, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return ErrSessionWriteConflict
	}
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_retirements')`).Scan(&exists); err != nil {
		return err
	}
	if exists {
		if _, err := conn.ExecContext(ctx, `DELETE FROM go_stable_agent_retirements WHERE task_id=? AND command_id=?`, row.SessionID, command); err != nil {
			return err
		}
	}
	return nil
}

// An uncertain outcome is recoverable only with independent evidence for
// this exact generation. A missing or mismatched command is insufficient.
func switchStopUncertain(receipt *runtimeipc.CommandReceipt, command string) bool {
	if receipt == nil || receipt.CommandID != command {
		return false
	}
	fields, err := strictFields(receipt.Disposition, "state", "stage", "detail")
	return err == nil && jsonString(fields["state"]) == "uncertain" && jsonString(fields["stage"]) == "outcomeUnknown" && jsonString(fields["detail"]) != ""
}

func confirmRequestedStopEvent(ctx context.Context, host StableRuntimeReader, epoch uint64, row StableLink) (bool, error) {
	cursor := runtimeipc.EventCursor{SessionID: row.RuntimeSessionID, Generation: row.Generation, Applied: row.AppliedSeq}
	page, err := host.Events(ctx, epoch, cursor, 0)
	if err != nil {
		return false, err
	}
	last, err := validateStablePage(row, page)
	if err != nil || len(page.Events) == 0 || last != page.HighWater {
		return false, err
	}
	envelope, err := strictFields(page.Events[len(page.Events)-1], "event")
	if err != nil {
		return false, err
	}
	event, err := strictFields(envelope["event"], "kind", "reason")
	if err != nil || jsonString(event["kind"]) != "terminated" {
		return false, nil
	}
	reason, err := strictFields(event["reason"], "kind")
	return err == nil && jsonString(reason["kind"]) == "requested", err
}
