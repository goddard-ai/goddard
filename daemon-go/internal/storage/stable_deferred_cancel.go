package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// A Stop can precede the host's turnStarted event even after submission was
// accepted. Keep its original command identity until that turn can be stopped.
const stableDeferredCancelSchema = `CREATE TABLE IF NOT EXISTS go_stable_deferred_cancels (
 task_id TEXT PRIMARY KEY, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL, submit_command_id TEXT NOT NULL, turn_id TEXT NOT NULL,
 cancel_command_id TEXT NOT NULL UNIQUE, phase TEXT NOT NULL CHECK(phase IN ('prepared','attempting','accepted')),
 cancel_receipt_json TEXT
)`

const stableDeferredCancelHistorySchema = `CREATE TABLE IF NOT EXISTS go_stable_deferred_cancel_history (
 cancel_command_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL,
 runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, submit_command_id TEXT NOT NULL,
 turn_id TEXT NOT NULL, submit_receipt_json TEXT NOT NULL, cancel_receipt_json TEXT
)`

// An empty submit identity represents an inherited host turn whose original
// submission is not owned by Go. Its terminal source event must be recorded
// with the transcript checkpoint; inventory absence alone proves nothing.
const stableDeferredCancelTerminalSchema = `CREATE TABLE IF NOT EXISTS go_stable_deferred_cancel_terminals (
 cancel_command_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL,
 runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, turn_id TEXT NOT NULL,
 sequence INTEGER NOT NULL, kind TEXT NOT NULL
)`

type deferredStableCancel struct {
	instance, session, submit, turn, command, phase string
	generation                                      uint64
	receipt                                         sql.NullString
}

var ErrDeferredCancellationUnsettled = errors.New("deferred cancellation outcome requires reconciliation")

func deferredCancelCommandExists(ctx context.Context, conn *sql.Conn, first, second string) (bool, error) {
	var exists bool
	for _, table := range []string{"go_stable_deferred_cancels", "go_stable_deferred_cancel_history"} {
		if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)`, table).Scan(&exists); err != nil {
			return false, err
		}
		if !exists {
			continue
		}
		// Table names are fixed above; command identities remain parameters.
		if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM `+table+` WHERE cancel_command_id IN (?,?))`, first, second).Scan(&exists); err != nil || exists {
			return exists, err
		}
	}
	return false, nil
}

func loadDeferredStableCancel(ctx context.Context, conn *sql.Conn, row StableLink) (*deferredStableCancel, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_deferred_cancels')`).Scan(&exists); err != nil || !exists {
		return nil, err
	}
	var item deferredStableCancel
	err := conn.QueryRowContext(ctx, `SELECT runtime_instance,runtime_session_id,generation,submit_command_id,turn_id,cancel_command_id,phase,cancel_receipt_json FROM go_stable_deferred_cancels WHERE task_id=?`, row.SessionID).Scan(&item.instance, &item.session, &item.generation, &item.submit, &item.turn, &item.command, &item.phase, &item.receipt)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if item.instance != row.RuntimeInstance || item.session != row.RuntimeSessionID || item.generation != row.Generation || !oneOf(item.phase, "prepared", "attempting", "accepted") {
		return nil, errors.New("deferred cancellation owner changed")
	}
	ids := []string{item.turn, item.command}
	if item.submit != "" {
		ids = append(ids, item.submit)
	}
	for _, value := range ids {
		id, err := wireuuid.Normalize(value)
		if err != nil || id != value {
			return nil, errors.New("invalid deferred cancellation identity")
		}
	}
	if (item.phase == "accepted" && !item.receipt.Valid) || (item.phase == "prepared" && item.receipt.Valid) {
		return nil, errors.New("invalid deferred cancellation receipt")
	}
	if item.receipt.Valid {
		var receipt runtimeipc.CommandReceipt
		if json.Unmarshal([]byte(item.receipt.String), &receipt) != nil || receipt.CommandID != item.command || !json.Valid(receipt.Disposition) {
			return nil, errors.New("invalid deferred cancellation receipt")
		}
		fields, err := strictFields(receipt.Disposition, "state", "code", "detail")
		if err != nil {
			return nil, errors.New("invalid deferred cancellation receipt")
		}
		state := jsonString(fields["state"])
		var code, detail string
		rejected := state == "rejected" && json.Unmarshal(fields["code"], &code) == nil && code != "" && saveNonNull(fields["detail"]) && json.Unmarshal(fields["detail"], &detail) == nil
		if (item.phase == "accepted" && state != "providerAccepted") || (item.phase == "attempting" && !rejected) {
			return nil, errors.New("invalid deferred cancellation receipt")
		}
	}
	return &item, nil
}

// Select only the submitted command for the currently running product turn.
// Unknown or multiple identities cannot safely be treated as cancellation.
func candidateDeferredCancel(ctx context.Context, conn *sql.Conn, row StableLink, snapshot map[string]json.RawMessage, runtimeTurn string) (*StableSubmissionIntent, error) {
	var turns []map[string]json.RawMessage
	if json.Unmarshal(snapshot["turns"], &turns) != nil {
		return nil, errors.New("invalid task transcript")
	}
	if len(turns) == 0 || jsonString(turns[len(turns)-1]["status"]) != "running" {
		return nil, nil
	}
	productTurn := jsonString(turns[len(turns)-1]["id"])
	intents, err := ListStableSubmissionIntents(ctx, conn, row.SessionID)
	if err != nil {
		return nil, err
	}
	var candidate *StableSubmissionIntent
	for i := range intents {
		intent := &intents[i]
		if intent.RuntimeInstance != row.RuntimeInstance || intent.RuntimeSessionID != row.RuntimeSessionID || intent.Generation != row.Generation || intent.Phase != "attempting" || intent.Submission.ProductTurnID != productTurn || (runtimeTurn != "" && intent.Submission.RuntimeTurnID != runtimeTurn) {
			continue
		}
		if intent.Receipt != nil {
			fields, e := strictFields(intent.Receipt.Disposition, "state", "outcome", "eventSequence")
			if e != nil {
				return nil, e
			}
			state := jsonString(fields["state"])
			if oneOf(state, "rejected", "dispatchPending") {
				continue
			}
			if state == "terminal" {
				outcome, e := strictFields(fields["outcome"], "kind")
				if e != nil || !oneOf(jsonString(outcome["kind"]), "completed", "cancelled", "interrupted", "refused") {
					return nil, errors.New("invalid runtime submission outcome")
				}
				if !saveNonNull(fields["eventSequence"]) {
					if jsonString(outcome["kind"]) == "refused" {
						continue
					}
				} else {
					var sequence *uint64
					if json.Unmarshal(fields["eventSequence"], &sequence) != nil || sequence == nil || *sequence == 0 {
						return nil, errors.New("invalid runtime submission event sequence")
					}
					if *sequence <= row.AppliedSeq {
						continue
					}
				}
			}
		}
		if candidate != nil {
			return nil, errors.New("multiple submissions require cancellation reconciliation")
		}
		candidate = intent
	}
	return candidate, nil
}

func isUntrackedStableTurn(ctx context.Context, conn *sql.Conn, row StableLink, turn string) (bool, error) {
	intents, err := ListStableSubmissionIntents(ctx, conn, row.SessionID)
	if err != nil {
		return false, err
	}
	for _, intent := range intents {
		if intent.RuntimeInstance == row.RuntimeInstance && intent.RuntimeSessionID == row.RuntimeSessionID && intent.Generation == row.Generation && intent.Submission.RuntimeTurnID == turn {
			return false, nil
		}
	}
	return true, nil
}

func validateDeferredCancelCommand(ctx context.Context, conn *sql.Conn, submission StableSubmission, command string) error {
	id, err := wireuuid.Normalize(command)
	if err != nil || id != command || command == submission.SubmitCommandID || command == submission.PermitCommandID {
		return errors.New("invalid deferred cancellation command")
	}
	if collision, err := agentSteerCommandExists(ctx, conn, command, command); err != nil {
		return err
	} else if collision {
		return errors.New("deferred cancellation command identity was already used")
	}
	var collision, submissionTable bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_submission_intents')`).Scan(&submissionTable); err != nil {
		return err
	}
	if submissionTable {
		if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_submission_intents WHERE submit_command_id=? OR permit_command_id=?)`, command, command).Scan(&collision); err != nil {
			return err
		}
	}
	if collision {
		return errors.New("deferred cancellation command identity was already used")
	}
	if collision, err = deferredCancelCommandExists(ctx, conn, command, command); err != nil || collision {
		if err != nil {
			return err
		}
		return errors.New("deferred cancellation command identity was already used")
	}
	if collision, err = switchStopCommandExists(ctx, conn, command, command); err != nil || collision {
		if err != nil {
			return err
		}
		return errors.New("deferred cancellation command identity was already used")
	}
	if collision, err = configCommandExists(ctx, conn, command, command); err != nil || collision {
		if err != nil {
			return err
		}
		return errors.New("deferred cancellation command identity was already used")
	}
	return nil
}

func insertDeferredStableCancel(ctx context.Context, conn *sql.Conn, row StableLink, submission StableSubmission, command string) error {
	if err := validateDeferredCancelCommand(ctx, conn, submission, command); err != nil {
		return err
	}
	if _, err := conn.ExecContext(ctx, stableDeferredCancelSchema); err != nil {
		return err
	}
	_, err := conn.ExecContext(ctx, `INSERT INTO go_stable_deferred_cancels VALUES(?,?,?,?,?,?,?,'prepared',NULL)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, submission.SubmitCommandID, submission.RuntimeTurnID, command)
	return err
}

func insertUntrackedStableCancel(ctx context.Context, conn *sql.Conn, row StableLink, turn, command string) error {
	id, err := wireuuid.Normalize(turn)
	if err != nil || id != turn {
		return errors.New("invalid untracked runtime turn")
	}
	if err = validateDeferredCancelCommand(ctx, conn, StableSubmission{}, command); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, stableDeferredCancelSchema); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, stableDeferredCancelTerminalSchema); err != nil {
		return err
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO go_stable_deferred_cancels VALUES(?,?,?,?,? ,?,?,'prepared',NULL)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, "", turn, command)
	return err
}

// This runs in the same transaction as the transcript and cursor update.
func recordUntrackedCancelTerminal(ctx context.Context, conn *sql.Conn, row StableLink, supplied bool, events []StableResourceLifecycleEvent) error {
	item, err := loadDeferredStableCancel(ctx, conn, row)
	if err != nil || item == nil || item.submit != "" {
		return err
	}
	if !supplied {
		return errors.New("untracked cancellation requires runtime source events")
	}
	for _, event := range events {
		if event.TurnID != item.turn || (event.Kind != "turnCompleted" && event.Kind != "turnCancelled") {
			continue
		}
		if event.Sequence == 0 {
			return errors.New("invalid untracked cancellation sequence")
		}
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_deferred_cancel_terminals VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(cancel_command_id) DO NOTHING`, item.command, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, item.turn, event.Sequence, event.Kind); err != nil {
			return err
		}
		var task, instance, session, turn, kind string
		var generation, sequence uint64
		if err = conn.QueryRowContext(ctx, `SELECT task_id,runtime_instance,runtime_session_id,generation,turn_id,sequence,kind FROM go_stable_deferred_cancel_terminals WHERE cancel_command_id=?`, item.command).Scan(&task, &instance, &session, &generation, &turn, &sequence, &kind); err != nil {
			return err
		}
		if task != row.SessionID || instance != row.RuntimeInstance || session != row.RuntimeSessionID || generation != row.Generation || turn != item.turn || sequence == 0 || sequence > event.Sequence || !oneOf(kind, "turnCompleted", "turnCancelled") {
			return errors.New("untracked cancellation terminal owner changed")
		}
	}
	return nil
}

func (a *ManagedStableAttachment) deferredOpenTurns(ctx context.Context, row StableLink) ([]string, error) {
	inventory, err := a.stream.Reconcile(ctx, a.attachment.epoch)
	if err != nil {
		return nil, err
	}
	live := a.attachment.live
	live.mu.Lock()
	track := live.updates[row.SessionID]
	provider := ""
	if track != nil {
		provider = track.columns.Provider
	}
	live.mu.Unlock()
	var details stableInventoryRequests
	if err = reconcileStableInventoryState(inventory, a.attachment.epoch, row, provider, nil, nil, true, &details, false, a.attachment.agentEvidence); err != nil {
		return nil, err
	}
	return details.OpenTurns, nil
}

func (a *ManagedStableAttachment) deferredTurnIsOpen(ctx context.Context, row StableLink, turn string) (bool, error) {
	turns, err := a.deferredOpenTurns(ctx, row)
	if err != nil {
		return false, err
	}
	for _, open := range turns {
		if open == turn {
			return true, nil
		}
	}
	return false, nil
}

// advanceDeferredCancel runs under the managed task gate after replay has been
// checkpointed and acknowledged. It never replaces an attempted command ID.
func (a *ManagedStableAttachment) advanceDeferredCancel(ctx context.Context) (runtimeipc.CommandReceipt, error) {
	var empty runtimeipc.CommandReceipt
	if a.stream == nil || a.attachment == nil {
		return empty, nil
	}
	attachment := a.attachment
	attachment.mu.Lock()
	row, stopped := attachment.row, attachment.stopped || attachment.gate.terminated
	attachment.mu.Unlock()
	if stopped {
		return empty, nil
	}
	live := attachment.live
	live.writeMu.Lock()
	var cleared string
	defer func() {
		live.writeMu.Unlock()
		if cleared != "" {
			attachment.mu.Lock()
			delete(attachment.gate.cancelling, cleared)
			if attachment.gate.active == cleared {
				attachment.gate.active = ""
			}
			attachment.mu.Unlock()
		}
	}()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return empty, err
	}
	defer conn.Close()
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil {
		return empty, err
	}
	if stored == nil || *stored != row {
		return empty, errors.New("deferred cancellation owner changed")
	}
	item, err := loadDeferredStableCancel(ctx, conn, row)
	if err != nil || item == nil {
		return empty, err
	}
	var submitReceipt *runtimeipc.CommandReceipt
	var settled bool
	if item.submit == "" {
		var task, instance, session, turn, kind string
		var generation, sequence uint64
		err = conn.QueryRowContext(ctx, `SELECT task_id,runtime_instance,runtime_session_id,generation,turn_id,sequence,kind FROM go_stable_deferred_cancel_terminals WHERE cancel_command_id=?`, item.command).Scan(&task, &instance, &session, &generation, &turn, &sequence, &kind)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return empty, err
		}
		if err == nil {
			if task != row.SessionID || instance != row.RuntimeInstance || session != row.RuntimeSessionID || generation != row.Generation || turn != item.turn || sequence == 0 || !oneOf(kind, "turnCompleted", "turnCancelled") {
				return empty, errors.New("untracked cancellation terminal owner changed")
			}
			settled = sequence <= row.AppliedSeq
		}
	} else {
		intent, err := LoadStableSubmissionIntent(ctx, conn, row.SessionID, item.submit)
		if err != nil || intent == nil || intent.RuntimeInstance != row.RuntimeInstance || intent.RuntimeSessionID != row.RuntimeSessionID || intent.Generation != row.Generation || intent.Submission.RuntimeTurnID != item.turn {
			return empty, errors.New("deferred cancellation submission changed")
		}
		submitReceipt, err = a.stream.Command(ctx, item.submit)
		if err != nil {
			return empty, err
		}
		if submitReceipt == nil || submitReceipt.CommandID != item.submit {
			return empty, errors.New("deferred cancellation submission requires reconciliation")
		}
		if intent.Receipt == nil || !reflect.DeepEqual(*intent.Receipt, *submitReceipt) {
			if err = recordStableSubmissionReceipt(ctx, conn, row.SessionID, item.submit, *submitReceipt); err != nil {
				return empty, err
			}
		}
		fields, err := strictFields(submitReceipt.Disposition, "state", "outcome", "eventSequence", "code", "detail")
		if err != nil {
			return empty, err
		}
		state := jsonString(fields["state"])
		if state == "rejected" {
			var code, detail string
			if json.Unmarshal(fields["code"], &code) != nil || code == "" || !saveNonNull(fields["detail"]) || json.Unmarshal(fields["detail"], &detail) != nil {
				return empty, errors.New("invalid deferred submission rejection")
			}
			settled = true
		}
		if state == "terminal" {
			outcome, e := strictFields(fields["outcome"], "kind")
			if e != nil || !oneOf(jsonString(outcome["kind"]), "completed", "cancelled", "interrupted", "refused") {
				return empty, errors.New("invalid deferred submission outcome")
			}
			var seq *uint64
			if !saveNonNull(fields["eventSequence"]) {
				settled = jsonString(outcome["kind"]) == "refused"
			} else if json.Unmarshal(fields["eventSequence"], &seq) != nil || seq == nil || *seq == 0 {
				return empty, errors.New("invalid deferred submission event sequence")
			} else if *seq <= row.AppliedSeq {
				settled = true
			}
		}
	}
	if settled {
		if item.phase == "attempting" && !item.receipt.Valid {
			receipt, e := a.stream.Command(ctx, item.command)
			if e != nil {
				return empty, e
			}
			if receipt != nil {
				if receipt.CommandID != item.command || !json.Valid(receipt.Disposition) {
					return empty, errors.New("deferred cancellation receipt identity changed")
				}
				encoded, e := json.Marshal(receipt)
				if e != nil {
					return empty, e
				}
				item.receipt = sql.NullString{String: string(encoded), Valid: true}
			}
		}
		encoded, e := json.Marshal(submitReceipt)
		if e != nil {
			return empty, e
		}
		if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			return empty, err
		}
		defer conn.ExecContext(context.Background(), "ROLLBACK")
		if _, err = conn.ExecContext(ctx, stableDeferredCancelHistorySchema); err != nil {
			return empty, err
		}
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_deferred_cancel_history VALUES(?,?,?,?,?,?,?,?,?)`, item.command, row.SessionID, item.instance, item.session, item.generation, item.submit, item.turn, string(encoded), item.receipt); err != nil {
			return empty, err
		}
		result, e := conn.ExecContext(ctx, `DELETE FROM go_stable_deferred_cancels WHERE task_id=? AND cancel_command_id=?`, row.SessionID, item.command)
		if e != nil {
			return empty, e
		}
		if count, e := result.RowsAffected(); e != nil || count != 1 {
			return empty, errors.New("deferred cancellation changed")
		}
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			return empty, err
		}
		cleared = item.turn
		return empty, nil
	}
	if item.phase == "accepted" {
		return empty, nil
	}
	if item.phase == "attempting" {
		if item.receipt.Valid {
			// A rejected cancel does not prove that the old turn's final
			// event has been replayed. Keep the fence until it is durable.
			return empty, nil
		}
		receipt, err := a.stream.Command(ctx, item.command)
		if err != nil || receipt == nil || receipt.CommandID != item.command {
			return empty, ErrDeferredCancellationUnsettled
		}
		return a.recordDeferredCancelReceipt(ctx, conn, row, *item, *receipt)
	}
	open, err := a.deferredTurnIsOpen(ctx, row, item.turn)
	if err != nil {
		return empty, err
	}
	if !open {
		return empty, nil
	}
	if receipt, e := a.stream.Command(ctx, item.command); e != nil || receipt != nil {
		return empty, errors.New("deferred cancellation command identity is unavailable")
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_deferred_cancels SET phase='attempting' WHERE task_id=? AND cancel_command_id=? AND phase='prepared'`, row.SessionID, item.command)
	if err != nil {
		return empty, err
	}
	if count, e := result.RowsAffected(); e != nil || count != 1 {
		return empty, errors.New("deferred cancellation changed")
	}
	action, _ := json.Marshal(map[string]string{"op": "cancelTurn", "turnId": item.turn})
	ref := &runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
	receipt, err := a.owner.Execute(ctx, item.command, ref, action)
	if err != nil {
		return empty, err
	}
	return a.recordDeferredCancelReceipt(ctx, conn, row, *item, receipt)
}

func (a *ManagedStableAttachment) recordDeferredCancelReceipt(ctx context.Context, conn *sql.Conn, row StableLink, item deferredStableCancel, receipt runtimeipc.CommandReceipt) (runtimeipc.CommandReceipt, error) {
	if receipt.CommandID != item.command {
		return runtimeipc.CommandReceipt{}, errors.New("deferred cancellation receipt identity changed")
	}
	fields, err := strictFields(receipt.Disposition, "state", "code", "detail")
	if err == nil && jsonString(fields["state"]) == "rejected" {
		var code, detail string
		if json.Unmarshal(fields["code"], &code) == nil && code != "" && saveNonNull(fields["detail"]) && json.Unmarshal(fields["detail"], &detail) == nil {
			encoded, err := json.Marshal(receipt)
			if err != nil {
				return receipt, err
			}
			result, err := conn.ExecContext(ctx, `UPDATE go_stable_deferred_cancels SET cancel_receipt_json=? WHERE task_id=? AND cancel_command_id=? AND phase='attempting' AND cancel_receipt_json IS NULL`, string(encoded), row.SessionID, item.command)
			if err != nil {
				return receipt, err
			}
			if count, e := result.RowsAffected(); e != nil || count != 1 {
				return receipt, errors.New("deferred cancellation changed")
			}
			return receipt, nil
		}
	}
	if err != nil || jsonString(fields["state"]) != "providerAccepted" {
		return receipt, ErrDeferredCancellationUnsettled
	}
	encoded, err := json.Marshal(receipt)
	if err != nil {
		return receipt, err
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_deferred_cancels SET phase='accepted',cancel_receipt_json=? WHERE task_id=? AND cancel_command_id=? AND phase='attempting'`, string(encoded), row.SessionID, item.command)
	if err != nil {
		return receipt, err
	}
	if count, e := result.RowsAffected(); e != nil || count != 1 {
		return receipt, errors.New("deferred cancellation changed")
	}
	return receipt, nil
}
