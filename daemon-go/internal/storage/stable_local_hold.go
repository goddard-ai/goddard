package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"sort"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ErrHostHeldReconciliation keeps the event pump alive while a user-visible
// provider switch can explicitly retire a legacy host-owned queue.
var ErrHostHeldReconciliation = errors.New("host-held submission requires reconciliation")

// This marker distinguishes an intentionally deferred submission from an
// ordinary prepared intent whose enqueue may have been interrupted. Both stay
// phase=prepared until a transaction claims the exact command for dispatch.
const stableLocalHoldSchema = `CREATE TABLE IF NOT EXISTS go_stable_local_holds (
 submit_command_id TEXT PRIMARY KEY,
 task_id TEXT NOT NULL,
 runtime_instance TEXT NOT NULL,
 runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL,
 require_active INTEGER NOT NULL CHECK(require_active IN (0,1)),
 old_turns_json TEXT NOT NULL
)`

func markStableLocalHold(ctx context.Context, conn *sql.Conn, row StableLink, command string, requireActive bool, oldTurns map[string]bool) error {
	if _, err := conn.ExecContext(ctx, stableLocalHoldSchema); err != nil {
		return err
	}
	turns := make([]string, 0, len(oldTurns))
	for id := range oldTurns {
		turns = append(turns, id)
	}
	sort.Strings(turns)
	encoded, err := json.Marshal(turns)
	if err != nil {
		return err
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO go_stable_local_holds(submit_command_id,task_id,runtime_instance,runtime_session_id,generation,require_active,old_turns_json) VALUES(?,?,?,?,?,?,?)`, command, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, requireActive, string(encoded))
	return err
}

// localHeldSubmission is called under the managed task gate. It only returns
// a deliberately held, unattempted command owned by this exact runtime.
func localHeldSubmission(ctx context.Context, conn *sql.Conn, row StableLink) (*StableSubmissionIntent, bool, map[string]bool, error) {
	var present bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_local_holds')`).Scan(&present); err != nil || !present {
		return nil, false, nil, err
	}
	rows, err := conn.QueryContext(ctx, `SELECT h.submit_command_id,h.runtime_instance,h.runtime_session_id,h.generation,h.require_active,h.old_turns_json FROM go_stable_local_holds h JOIN go_stable_submission_intents i ON i.submit_command_id=h.submit_command_id WHERE h.task_id=? AND i.phase='prepared' AND i.state='attempting' AND i.receipt_json IS NULL ORDER BY i.rowid`, row.SessionID)
	if err != nil {
		return nil, false, nil, err
	}
	var command, instance, session string
	var generation uint64
	var requireActive bool
	var encoded string
	if rows.Next() {
		if err = rows.Scan(&command, &instance, &session, &generation, &requireActive, &encoded); err != nil {
			_ = rows.Close()
			return nil, false, nil, err
		}
		if rows.Next() {
			_ = rows.Close()
			return nil, false, nil, errors.New("multiple locally held submissions require reconciliation")
		}
	}
	err = rows.Err()
	_ = rows.Close()
	if err != nil || command == "" {
		return nil, false, nil, err
	}
	if instance != row.RuntimeInstance || session != row.RuntimeSessionID || generation != row.Generation {
		return nil, false, nil, errors.New("locally held submission belongs to another runtime")
	}
	intent, err := LoadStableSubmissionIntent(ctx, conn, row.SessionID, command)
	if err != nil {
		return nil, false, nil, err
	}
	if intent == nil || intent.RuntimeInstance != instance || intent.RuntimeSessionID != session || intent.Generation != generation || intent.Phase != "prepared" || intent.Receipt != nil {
		return nil, false, nil, errors.New("locally held submission requires reconciliation")
	}
	var turns []string
	if json.Unmarshal([]byte(encoded), &turns) != nil || turns == nil {
		return nil, false, nil, errors.New("invalid locally held predecessor turns")
	}
	old := make(map[string]bool, len(turns))
	for _, turn := range turns {
		id, err := wireuuid.Normalize(turn)
		if err != nil || old[id] {
			return nil, false, nil, errors.New("invalid locally held predecessor turn")
		}
		old[id] = true
	}
	return intent, requireActive, old, nil
}

func loadSuppressedHoldTurns(ctx context.Context, conn *sql.Conn, row StableLink) (map[string]bool, error) {
	var present bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_local_holds')`).Scan(&present); err != nil || !present {
		return nil, err
	}
	rows, err := conn.QueryContext(ctx, `SELECT old_turns_json FROM go_stable_local_holds WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	old := map[string]bool{}
	for rows.Next() {
		var encoded string
		if err := rows.Scan(&encoded); err != nil {
			return nil, err
		}
		var turns []string
		if json.Unmarshal([]byte(encoded), &turns) != nil || turns == nil {
			return nil, errors.New("invalid locally held predecessor turns")
		}
		for _, turn := range turns {
			id, err := wireuuid.Normalize(turn)
			if err != nil {
				return nil, errors.New("invalid locally held predecessor turn")
			}
			old[id] = true
		}
	}
	return old, rows.Err()
}

// resumeLocalHold is called only while the managed task gate is held. A
// cancelled or previously attempted intent is never returned by the lookup.
func (a *ManagedStableAttachment) resumeLocalHold(ctx context.Context) error {
	if !a.localHold {
		return nil
	}
	attachment := a.attachment
	attachment.mu.Lock()
	if attachment.stopped || attachment.gate.terminated || len(attachment.gate.inherited) != 0 || len(attachment.gate.cancelling) != 0 || attachment.gate.releasePending {
		attachment.mu.Unlock()
		return nil
	}
	row := attachment.row
	attachment.mu.Unlock()
	attachment.live.writeMu.Lock()
	conn, err := attachment.live.db.Conn(ctx)
	if err != nil {
		attachment.live.writeMu.Unlock()
		return err
	}
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	if err == nil && (stored == nil || *stored != row) {
		err = errors.New("stable runtime attachment owner changed")
	}
	var intent *StableSubmissionIntent
	var requireActive bool
	if err == nil {
		intent, requireActive, _, err = localHeldSubmission(ctx, conn, row)
	}
	_ = conn.Close()
	attachment.live.writeMu.Unlock()
	if err != nil || intent == nil {
		if err == nil {
			a.localHold = false
		}
		return err
	}
	_, err = a.submitSavedPromptLocked(ctx, intent.Submission, true, requireActive, false)
	if err == nil {
		a.localHold = false
	}
	return err
}

// Old-turn events still advance the runtime journal, but must not change a
// newer product turn that is waiting locally for the old turn to settle.
func (a *ManagedStableAttachment) localHoldOldTurns() map[string]bool {
	return a.localHoldTurns
}

// Older experimental daemons may already have handed a held submission to
// the host. The host cannot remove a single pending delivery, so a Stop must
// fence automatic release until that runtime is explicitly reconciled.
const stableStoppedHostHoldSchema = `CREATE TABLE IF NOT EXISTS go_stable_stopped_host_holds (
 submit_command_id TEXT PRIMARY KEY,
 task_id TEXT NOT NULL,
 runtime_instance TEXT NOT NULL,
 runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL
)`

func fenceStoppedHostHolds(ctx context.Context, conn *sql.Conn, row StableLink, turn string, snapshot map[string]json.RawMessage) (bool, error) {
	fenced, err := hasStoppedHostHolds(ctx, conn, row.SessionID)
	if err != nil || fenced {
		return fenced, err
	}
	var turns []map[string]json.RawMessage
	if json.Unmarshal(snapshot["turns"], &turns) != nil {
		return false, errors.New("invalid task transcript")
	}
	productTurn := ""
	if len(turns) > 0 && jsonString(turns[len(turns)-1]["status"]) == "running" {
		productTurn = jsonString(turns[len(turns)-1]["id"])
	}
	intents, err := ListStableSubmissionIntents(ctx, conn, row.SessionID)
	if err != nil {
		return false, err
	}
	for _, intent := range intents {
		matchesTurn := (turn != "" && intent.Submission.RuntimeTurnID == turn) || (productTurn != "" && intent.Submission.ProductTurnID == productTurn)
		if intent.RuntimeInstance != row.RuntimeInstance || intent.RuntimeSessionID != row.RuntimeSessionID || intent.Generation != row.Generation || !matchesTurn || intent.Receipt == nil {
			continue
		}
		fields, err := strictFields(intent.Receipt.Disposition, "state")
		if err != nil {
			return false, err
		}
		if jsonString(fields["state"]) != "dispatchPending" {
			continue
		}
		if _, err = conn.ExecContext(ctx, stableStoppedHostHoldSchema); err != nil {
			return false, err
		}
		if _, err = conn.ExecContext(ctx, `INSERT OR IGNORE INTO go_stable_stopped_host_holds(submit_command_id,task_id,runtime_instance,runtime_session_id,generation) VALUES(?,?,?,?,?)`, intent.Submission.SubmitCommandID, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation); err != nil {
			return false, err
		}
		fenced = true
	}
	return fenced, nil
}

func hasStoppedHostHolds(ctx context.Context, conn *sql.Conn, task string) (bool, error) {
	var present bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_stopped_host_holds')`).Scan(&present); err != nil || !present {
		return false, err
	}
	var held bool
	err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_stopped_host_holds WHERE task_id=?)`, task).Scan(&held)
	return held, err
}

func hasLegacyHostPending(ctx context.Context, conn *sql.Conn, row StableLink) (bool, error) {
	intents, err := ListStableSubmissionIntents(ctx, conn, row.SessionID)
	if err != nil {
		return false, err
	}
	for _, intent := range intents {
		if intent.RuntimeInstance != row.RuntimeInstance || intent.RuntimeSessionID != row.RuntimeSessionID || intent.Generation != row.Generation || intent.Receipt == nil {
			continue
		}
		fields, err := strictFields(intent.Receipt.Disposition, "state")
		if err != nil {
			return false, err
		}
		if jsonString(fields["state"]) == "dispatchPending" {
			return true, nil
		}
	}
	return false, nil
}

// A legacy host can retain deliveries without a corresponding Go intent. Do
// not release any such host queue automatically: its user Stop state cannot be
// established from the host's count alone.
func runtimeHeldCount(raw json.RawMessage, epoch uint64, row StableLink) (uint64, error) {
	fields, err := strictFields(raw, "runtimeInstance", "epoch", "sessions")
	if err != nil {
		return 0, err
	}
	instance, err := wireuuid.Normalize(jsonString(fields["runtimeInstance"]))
	var gotEpoch *uint64
	var sessions []json.RawMessage
	if err != nil || instance != row.RuntimeInstance || json.Unmarshal(fields["epoch"], &gotEpoch) != nil || gotEpoch == nil || *gotEpoch != epoch || json.Unmarshal(fields["sessions"], &sessions) != nil || sessions == nil {
		return 0, errors.New("invalid runtime inventory for dispatch release")
	}
	found := false
	var count uint64
	for _, raw := range sessions {
		entry, err := strictFields(raw, "session", "status", "heldCommands")
		if err != nil {
			return 0, err
		}
		ref, err := strictFields(entry["session"], "sessionId", "generation")
		if err != nil {
			return 0, err
		}
		id, err := wireuuid.Normalize(jsonString(ref["sessionId"]))
		var generation *uint64
		if err != nil || json.Unmarshal(ref["generation"], &generation) != nil || generation == nil {
			return 0, errors.New("invalid runtime session identity")
		}
		if id != row.RuntimeSessionID {
			continue
		}
		if found || *generation != row.Generation {
			return 0, errors.New("runtime session identity changed")
		}
		found = true
		status, err := strictFields(entry["status"], "state")
		var held *uint64
		if err != nil || jsonString(status["state"]) != "live" || json.Unmarshal(entry["heldCommands"], &held) != nil || held == nil {
			return 0, errors.New("invalid runtime held-command inventory")
		}
		count = *held
	}
	if !found {
		return 0, errors.New("runtime session is unavailable")
	}
	return count, nil
}

// qualifyStoppedHostHolds proves that a user-requested provider retirement
// will discard only known submissions already stopped by that user. Count
// equality also rejects an untracked or still-wanted host-held delivery.
func qualifyStoppedHostHolds(ctx context.Context, conn *sql.Conn, row StableLink, epoch uint64, host StableRuntimeReader, reader stableReceiptReader) (map[string]bool, error) {
	present, err := hasStoppedHostHolds(ctx, conn, row.SessionID)
	if err != nil {
		return nil, err
	}
	if host == nil || (present && reader == nil) {
		return nil, errors.New("host-held submission recovery is unavailable")
	}
	if !present {
		inventory, err := host.Reconcile(ctx, epoch)
		if err != nil {
			return nil, err
		}
		held, err := runtimeHeldCount(inventory, epoch, row)
		if err != nil {
			return nil, err
		}
		if held != 0 {
			return nil, errors.New("host has untracked or unstopped queued submissions")
		}
		return nil, nil
	}
	rows, err := conn.QueryContext(ctx, `SELECT submit_command_id,runtime_instance,runtime_session_id,generation FROM go_stable_stopped_host_holds WHERE task_id=?`, row.SessionID)
	if err != nil {
		return nil, err
	}
	ids := map[string]bool{}
	for rows.Next() {
		var id, instance, session string
		var generation uint64
		if err = rows.Scan(&id, &instance, &session, &generation); err != nil {
			_ = rows.Close()
			return nil, err
		}
		canonical, e := wireuuid.Normalize(id)
		if e != nil || canonical != id || ids[id] || instance != row.RuntimeInstance || session != row.RuntimeSessionID || generation != row.Generation {
			_ = rows.Close()
			return nil, errors.New("stopped host-held submission owner changed")
		}
		ids[id] = true
	}
	err = rows.Err()
	_ = rows.Close()
	if err != nil {
		return nil, err
	}
	intents, err := ListStableSubmissionIntents(ctx, conn, row.SessionID)
	if err != nil {
		return nil, err
	}
	known := map[string]StableSubmissionIntent{}
	for _, intent := range intents {
		known[intent.Submission.SubmitCommandID] = intent
	}
	pending := uint64(0)
	for id := range ids {
		intent, ok := known[id]
		if !ok || intent.RuntimeInstance != row.RuntimeInstance || intent.RuntimeSessionID != row.RuntimeSessionID || intent.Generation != row.Generation || intent.Phase != "attempting" || intent.Receipt == nil {
			return nil, errors.New("stopped host-held submission evidence is unavailable")
		}
		receipt, err := reader.Command(ctx, id)
		if err != nil {
			return nil, err
		}
		if receipt == nil || receipt.CommandID != id {
			return nil, errors.New("stopped host-held submission receipt is unavailable")
		}
		fields, err := strictFields(receipt.Disposition, "state")
		if err != nil {
			return nil, err
		}
		if jsonString(fields["state"]) == "dispatchPending" {
			pending++
		}
		// The receipt in the database was refreshed before qualification. A
		// mismatch is uncertain; never infer which delivery the host holds.
		if string(receipt.Disposition) != string(intent.Receipt.Disposition) {
			return nil, errors.New("stopped host-held submission changed during recovery")
		}
	}
	inventory, err := host.Reconcile(ctx, epoch)
	if err != nil {
		return nil, err
	}
	held, err := runtimeHeldCount(inventory, epoch, row)
	if err != nil {
		return nil, err
	}
	if held != pending {
		return nil, errors.New("host has untracked or unstopped queued submissions")
	}
	return ids, nil
}

// Clear the fence only in the same transaction that retires the confirmed
// runtime checkpoint. Original command receipts remain available for rollback.
func clearStoppedHostHoldsAfterRetirement(ctx context.Context, conn *sql.Conn, row StableLink) error {
	present, err := hasStoppedHostHolds(ctx, conn, row.SessionID)
	if err != nil || !present {
		return err
	}
	var foreign bool
	err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_stopped_host_holds WHERE task_id=? AND (runtime_instance<>? OR runtime_session_id<>? OR generation<>?))`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation).Scan(&foreign)
	if err != nil {
		return err
	}
	if foreign {
		return errors.New("stopped host-held submission belongs to another runtime")
	}
	_, err = conn.ExecContext(ctx, `DELETE FROM go_stable_stopped_host_holds WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation)
	return err
}
