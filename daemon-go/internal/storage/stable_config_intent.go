package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// Experimental additive journal: a missing host receipt is never permission to
// send a second command or reuse a configuration revision.
const stableConfigIntentSchema = `CREATE TABLE IF NOT EXISTS go_stable_config_intents (
 command_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL,
 runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, revision INTEGER NOT NULL,
 action_json TEXT NOT NULL, receipt_json TEXT, resolved INTEGER NOT NULL DEFAULT 0 CHECK(resolved IN (0,1)),
 activation_verified INTEGER NOT NULL DEFAULT 0 CHECK(activation_verified IN (0,1)),
 UNIQUE(runtime_instance,runtime_session_id,generation,revision))`

func ensureStableConfigIntentSchema(ctx context.Context, conn *sql.Conn) error {
	if _, err := conn.ExecContext(ctx, stableConfigIntentSchema); err != nil {
		return err
	}
	rows, err := conn.QueryContext(ctx, `PRAGMA table_info(go_stable_config_intents)`)
	if err != nil {
		return err
	}
	found := false
	for rows.Next() {
		var cid, notnull, pk int
		var name, kind string
		var defaultValue sql.NullString
		if err = rows.Scan(&cid, &name, &kind, &notnull, &defaultValue, &pk); err != nil {
			_ = rows.Close()
			return err
		}
		found = found || name == "activation_verified"
	}
	err = rows.Err()
	_ = rows.Close()
	if err != nil || found {
		return err
	}
	_, err = conn.ExecContext(ctx, `ALTER TABLE go_stable_config_intents ADD COLUMN activation_verified INTEGER NOT NULL DEFAULT 0 CHECK(activation_verified IN (0,1))`)
	return err
}

type stableConfigIntent struct {
	CommandID, Instance, Session string
	Generation, Revision         uint64
	Action                       json.RawMessage
	Receipt                      *runtimeipc.CommandReceipt
	Resolved                     bool
}

func insertStableConfigIntent(ctx context.Context, conn *sql.Conn, row StableLink, commandID string, revision uint64, action json.RawMessage) error {
	id, err := wireuuid.Normalize(commandID)
	if err != nil || id != commandID || revision == 0 || revision > math.MaxInt64 || !json.Valid(action) {
		return errors.New("invalid runtime configuration intent")
	}
	fields, err := strictFields(action, "op", "revision", "target")
	var actionRevision *uint64
	var target map[string]json.RawMessage
	if err != nil || jsonString(fields["op"]) != "reconfigure" || json.Unmarshal(fields["revision"], &actionRevision) != nil || actionRevision == nil || *actionRevision != revision || json.Unmarshal(fields["target"], &target) != nil || target == nil {
		return errors.New("invalid runtime configuration intent")
	}
	if err = ensureStableConfigIntentSchema(ctx, conn); err != nil {
		return err
	}
	if collision, err := agentSteerCommandExists(ctx, conn, commandID, commandID); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	if collision, err := deferredCancelCommandExists(ctx, conn, commandID, commandID); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	if collision, err := switchStopCommandExists(ctx, conn, commandID, commandID); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	var submissionTable bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_submission_intents')`).Scan(&submissionTable); err != nil {
		return err
	}
	if submissionTable {
		var collision bool
		if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_submission_intents WHERE submit_command_id=? OR permit_command_id=?)`, commandID, commandID).Scan(&collision); err != nil {
			return err
		}
		if collision {
			return errors.New("runtime command identity was already used")
		}
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO go_stable_config_intents(command_id,task_id,runtime_instance,runtime_session_id,generation,revision,action_json) VALUES(?,?,?,?,?,?,?)`, commandID, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, revision, string(action))
	return err
}

func configCommandExists(ctx context.Context, conn *sql.Conn, first, second string) (bool, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_config_intents')`).Scan(&exists); err != nil || !exists {
		return false, err
	}
	var collision bool
	err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_config_intents WHERE command_id IN (?,?))`, first, second).Scan(&collision)
	return collision, err
}

func listUnresolvedStableConfigs(ctx context.Context, conn *sql.Conn, task string) ([]stableConfigIntent, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_config_intents')`).Scan(&exists); err != nil {
		return nil, err
	}
	if !exists {
		return nil, nil
	}
	rows, err := conn.QueryContext(ctx, `SELECT command_id,runtime_instance,runtime_session_id,generation,revision,action_json,receipt_json FROM go_stable_config_intents WHERE task_id=? AND resolved=0 ORDER BY revision`, task)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var intents []stableConfigIntent
	for rows.Next() {
		var item stableConfigIntent
		var generation, revision int64
		var action string
		var receipt sql.NullString
		if err := rows.Scan(&item.CommandID, &item.Instance, &item.Session, &generation, &revision, &action, &receipt); err != nil {
			return nil, err
		}
		if generation < 0 || revision <= 0 || !json.Valid([]byte(action)) {
			return nil, errors.New("invalid runtime configuration intent")
		}
		item.Generation, item.Revision, item.Action = uint64(generation), uint64(revision), json.RawMessage(action)
		if receipt.Valid {
			var decoded runtimeipc.CommandReceipt
			if json.Unmarshal([]byte(receipt.String), &decoded) != nil || decoded.CommandID != item.CommandID || !json.Valid(decoded.Disposition) {
				return nil, errors.New("invalid runtime configuration receipt")
			}
			item.Receipt = &decoded
		}
		intents = append(intents, item)
	}
	return intents, rows.Err()
}

func recordStableConfigReceipt(ctx context.Context, conn *sql.Conn, task string, receipt runtimeipc.CommandReceipt) (bool, error) {
	fields, err := strictFields(receipt.Disposition, "state", "outcome", "code", "detail")
	if err != nil {
		return false, errors.New("invalid runtime configuration receipt")
	}
	state := jsonString(fields["state"])
	// Acceptance is not activation: the adapter may defer a setting until a
	// later turn. Keep the durable fence until the effective revision matches.
	resolved := false
	if state == "rejected" {
		var code, detail *string
		if json.Unmarshal(fields["code"], &code) != nil || code == nil || *code == "" || json.Unmarshal(fields["detail"], &detail) != nil || detail == nil {
			return false, errors.New("invalid runtime configuration receipt")
		}
		resolved = true
	}
	if state == "terminal" {
		outcome, err := strictFields(fields["outcome"], "kind")
		if err != nil || !oneOf(jsonString(outcome["kind"]), "completed", "cancelled", "interrupted", "refused") {
			return false, errors.New("invalid runtime configuration receipt")
		}
		resolved = jsonString(outcome["kind"]) != "completed"
	} else if !resolved && !oneOf(state, "uncertain", "dispatchPending", "recorded", "dispatchAttempted", "providerAccepted") {
		return false, errors.New("invalid runtime configuration receipt")
	}
	encoded, err := json.Marshal(receipt)
	if err != nil {
		return false, err
	}
	res, err := conn.ExecContext(ctx, `UPDATE go_stable_config_intents SET receipt_json=?,resolved=? WHERE task_id=? AND command_id=? AND resolved=0`, string(encoded), resolved, task, receipt.CommandID)
	if err != nil {
		return false, err
	}
	count, err := res.RowsAffected()
	if err != nil || count != 1 {
		return false, errors.New("runtime configuration intent changed")
	}
	return resolved, nil
}

func ensureNoUnresolvedStableConfig(ctx context.Context, conn *sql.Conn, task string) error {
	intents, err := listUnresolvedStableConfigs(ctx, conn, task)
	if err != nil {
		return err
	}
	if len(intents) != 0 {
		return errors.New("earlier runtime configuration requires reconciliation")
	}
	return nil
}

// An accepted command may be followed by work on the same runtime, matching
// the Rust driver. It is still unresolved for rollback and owner replacement.
func ensureNoAmbiguousStableConfig(ctx context.Context, conn *sql.Conn, task string, current *StableLink) error {
	intents, err := listUnresolvedStableConfigs(ctx, conn, task)
	if err != nil {
		return err
	}
	for _, intent := range intents {
		if current == nil || intent.Instance != current.RuntimeInstance || intent.Session != current.RuntimeSessionID || intent.Generation != current.Generation || intent.Receipt == nil {
			return errors.New("earlier runtime configuration requires reconciliation")
		}
		fields, err := strictFields(intent.Receipt.Disposition, "state", "outcome")
		if err != nil {
			return errors.New("earlier runtime configuration requires reconciliation")
		}
		state := jsonString(fields["state"])
		if state == "providerAccepted" {
			continue
		}
		outcome, err := strictFields(fields["outcome"], "kind")
		if state != "terminal" || err != nil || jsonString(outcome["kind"]) != "completed" {
			return errors.New("earlier runtime configuration requires reconciliation")
		}
	}
	return nil
}

func lastStableConfigRevision(ctx context.Context, conn *sql.Conn, row StableLink) (uint64, error) {
	if _, err := conn.ExecContext(ctx, stableConfigIntentSchema); err != nil {
		return 0, err
	}
	var revision int64
	if err := conn.QueryRowContext(ctx, `SELECT COALESCE(MAX(revision),0) FROM go_stable_config_intents WHERE runtime_instance=? AND runtime_session_id=? AND generation=?`, row.RuntimeInstance, row.RuntimeSessionID, row.Generation).Scan(&revision); err != nil {
		return 0, err
	}
	if revision < 0 {
		return 0, errors.New("invalid runtime configuration revision")
	}
	return uint64(revision), nil
}

// Reconciliation reads the original command only; missing or uncertain truth
// stays fenced and is never dispatched again.
func reconcileStableConfigIntents(ctx context.Context, conn *sql.Conn, stream *runtimeipc.Client, row StableLink) error {
	if err := ensureStableConfigIntentSchema(ctx, conn); err != nil {
		return err
	}
	if err := reopenUnverifiedStableConfigs(ctx, conn, row.SessionID); err != nil {
		return err
	}
	intents, err := listUnresolvedStableConfigs(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	for _, intent := range intents {
		if intent.Instance != row.RuntimeInstance || intent.Session != row.RuntimeSessionID || intent.Generation != row.Generation {
			continue
		}
		receipt, err := stream.Command(ctx, intent.CommandID)
		if err != nil {
			return err
		}
		if receipt != nil {
			if _, err = recordStableConfigReceipt(ctx, conn, row.SessionID, *receipt); err != nil {
				return err
			}
			// A later configuration may already have replaced this target. A
			// checkpointed terminal receipt still proves this older command's
			// activation was recorded, independent of the current settings.
			intent.Receipt = receipt
			if stableConfigReceiptApplied(intent, row) {
				if _, err = conn.ExecContext(ctx, `UPDATE go_stable_config_intents SET resolved=1,activation_verified=1 WHERE task_id=? AND command_id=? AND resolved=0`, row.SessionID, intent.CommandID); err != nil {
					return err
				}
			}
		}
	}
	return nil
}

// Older daemons marked acceptance or inventory-only activation as resolved.
// Reopen those records so only the original host command can settle them.
func reopenUnverifiedStableConfigs(ctx context.Context, conn *sql.Conn, task string) error {
	rows, err := conn.QueryContext(ctx, `SELECT command_id,receipt_json FROM go_stable_config_intents WHERE task_id=? AND resolved=1 AND activation_verified=0`, task)
	if err != nil {
		return err
	}
	var reopen []string
	for rows.Next() {
		var command string
		var raw sql.NullString
		if err = rows.Scan(&command, &raw); err != nil {
			_ = rows.Close()
			return err
		}
		var receipt runtimeipc.CommandReceipt
		settled := false
		if raw.Valid && json.Unmarshal([]byte(raw.String), &receipt) == nil && receipt.CommandID == command {
			fields, e := strictFields(receipt.Disposition, "state", "outcome", "code", "detail")
			if e == nil && jsonString(fields["state"]) == "rejected" {
				var code, detail *string
				settled = json.Unmarshal(fields["code"], &code) == nil && code != nil && *code != "" && json.Unmarshal(fields["detail"], &detail) == nil && detail != nil
			} else if e == nil && jsonString(fields["state"]) == "terminal" {
				outcome, e := strictFields(fields["outcome"], "kind")
				settled = e == nil && oneOf(jsonString(outcome["kind"]), "cancelled", "interrupted", "refused")
			}
		}
		if !settled {
			reopen = append(reopen, command)
		}
	}
	err = rows.Err()
	_ = rows.Close()
	if err != nil {
		return err
	}
	for _, command := range reopen {
		if _, err = conn.ExecContext(ctx, `UPDATE go_stable_config_intents SET resolved=0 WHERE task_id=? AND command_id=? AND resolved=1 AND activation_verified=0`, task, command); err != nil {
			return err
		}
	}
	return nil
}

func resolveActivatedStableConfigs(ctx context.Context, conn *sql.Conn, row StableLink, provider string, details stableInventoryRequests) error {
	intents, err := listUnresolvedStableConfigs(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	for _, intent := range intents {
		if intent.Instance != row.RuntimeInstance || intent.Session != row.RuntimeSessionID || intent.Generation != row.Generation {
			continue
		}
		var action struct {
			Op       string `json:"op"`
			Revision uint64 `json:"revision"`
			Target   struct {
				Provider *string              `json:"provider"`
				Model    *string              `json:"model"`
				Effort   *string              `json:"effort"`
				Options  stableNativeSettings `json:"options"`
			} `json:"target"`
		}
		if json.Unmarshal(intent.Action, &action) != nil || action.Op != "reconfigure" || action.Revision != intent.Revision || action.Target.Provider == nil || *action.Target.Provider != provider {
			return errors.New("invalid runtime configuration intent")
		}
		opts := StableSessionOptions{Model: action.Target.Model, ReasoningEffort: action.Target.Effort, ContextWindow: action.Target.Options.ContextTier}
		_, matches, err := stableEffectiveActivation(provider, opts, details.Effective, intent.Revision)
		if err != nil {
			return err
		}
		if matches && stableConfigReceiptApplied(intent, row) {
			if err = resolveStableConfigActivation(ctx, conn, row, intent.CommandID, intent.Revision, provider, opts); err != nil {
				return err
			}
		}
	}
	return nil
}

// Host acceptance and effective inventory can precede the durable replay of
// the activation event. The host attributes that event's exact sequence to
// the original command; only the same owner's committed cursor proves replay.
func stableConfigReceiptApplied(intent stableConfigIntent, row StableLink) bool {
	if intent.Receipt == nil || intent.Receipt.CommandID != intent.CommandID ||
		intent.Instance != row.RuntimeInstance || intent.Session != row.RuntimeSessionID || intent.Generation != row.Generation || row.Status != "live" {
		return false
	}
	fields, err := strictFields(intent.Receipt.Disposition, "state", "outcome", "eventSequence")
	if err != nil || jsonString(fields["state"]) != "terminal" {
		return false
	}
	outcome, err := strictFields(fields["outcome"], "kind")
	var sequence *uint64
	return err == nil && jsonString(outcome["kind"]) == "completed" &&
		json.Unmarshal(fields["eventSequence"], &sequence) == nil && sequence != nil && *sequence > 0 && *sequence <= row.AppliedSeq
}

// Activation is independent host evidence that an uncertain reconfiguration
// took effect. The recorded target and owner must still match exactly.
func resolveStableConfigActivation(ctx context.Context, conn *sql.Conn, row StableLink, command string, revision uint64, provider string, opts StableSessionOptions) error {
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	if stored == nil || *stored != row {
		return errors.New("stable runtime attachment owner changed")
	}
	intents, err := listUnresolvedStableConfigs(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	applied := false
	for _, intent := range intents {
		if intent.CommandID == command && intent.Revision == revision && stableConfigReceiptApplied(intent, row) {
			applied = true
		}
	}
	if !applied {
		return errors.New("runtime configuration activation has not been replayed")
	}
	var action string
	var resolved bool
	err = conn.QueryRowContext(ctx, `SELECT action_json,resolved FROM go_stable_config_intents WHERE task_id=? AND command_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND revision=?`, row.SessionID, command, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, revision).Scan(&action, &resolved)
	if err != nil {
		return err
	}
	var recorded struct {
		Op       string `json:"op"`
		Revision uint64 `json:"revision"`
		Target   struct {
			Provider *string              `json:"provider"`
			Model    *string              `json:"model"`
			Effort   *string              `json:"effort"`
			Options  stableNativeSettings `json:"options"`
		} `json:"target"`
	}
	if json.Unmarshal([]byte(action), &recorded) != nil || recorded.Op != "reconfigure" || recorded.Revision != revision || recorded.Target.Provider == nil || *recorded.Target.Provider != provider || !sameOptionalString(recorded.Target.Model, opts.Model) || !recorded.Target.Options.matches(provider, opts.ContextWindow) || !sameOptionalString(recorded.Target.Effort, opts.ReasoningEffort) {
		return errors.New("runtime configuration intent changed")
	}
	if !resolved {
		result, err := conn.ExecContext(ctx, `UPDATE go_stable_config_intents SET resolved=1,activation_verified=1 WHERE task_id=? AND command_id=? AND resolved=0`, row.SessionID, command)
		if err != nil {
			return err
		}
		n, err := result.RowsAffected()
		if err != nil || n != 1 {
			return errors.New("runtime configuration intent changed")
		}
	}
	_, err = conn.ExecContext(ctx, "COMMIT")
	return err
}

// A repeated request may observe the old intent, but may only wait for its
// exact target and original revision; it never dispatches a replacement.
func stablePendingConfiguration(ctx context.Context, conn *sql.Conn, row StableLink, provider string, opts StableSessionOptions) (*stableConfigurationWait, error) {
	intents, err := listUnresolvedStableConfigs(ctx, conn, row.SessionID)
	if err != nil {
		return nil, err
	}
	if len(intents) == 0 {
		return nil, nil
	}
	if len(intents) != 1 {
		return nil, errors.New("earlier runtime configuration requires reconciliation")
	}
	intent := intents[0]
	command, err := wireuuid.Normalize(intent.CommandID)
	if err != nil || command != intent.CommandID || intent.Instance != row.RuntimeInstance || intent.Session != row.RuntimeSessionID || intent.Generation != row.Generation {
		return nil, errors.New("earlier runtime configuration belongs to another owner")
	}
	var action struct {
		Op       string `json:"op"`
		Revision uint64 `json:"revision"`
		Target   struct {
			Provider *string              `json:"provider"`
			Model    *string              `json:"model"`
			Effort   *string              `json:"effort"`
			Options  stableNativeSettings `json:"options"`
		} `json:"target"`
	}
	if json.Unmarshal(intent.Action, &action) != nil || action.Op != "reconfigure" || action.Revision != intent.Revision || action.Target.Provider == nil || *action.Target.Provider != provider || !sameOptionalString(action.Target.Model, opts.Model) || !action.Target.Options.matches(provider, opts.ContextWindow) || !sameOptionalString(action.Target.Effort, opts.ReasoningEffort) {
		return nil, errors.New("earlier runtime configuration requires reconciliation")
	}
	return &stableConfigurationWait{revision: intent.Revision, commandID: intent.CommandID}, nil
}
