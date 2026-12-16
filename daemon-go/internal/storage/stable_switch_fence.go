package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
)

// The Rust rollback fence consults the live link for terminal submission
// event sequences. Once that link is deleted even an applied sequence can no
// longer be proved there, so refuse to retire it until a durable cross-owner
// settlement record exists. Never delete or rewrite the original receipts.
func ensureSwitchCanRetireIntents(ctx context.Context, conn *sql.Conn, task string) error {
	unsettled := errors.New("runtime work requires reconciliation before switching providers")
	intents, err := ListStableSubmissionIntents(ctx, conn, task)
	if err != nil {
		return err
	}
	for _, intent := range intents {
		if intent.Phase == "cancelled" && intent.State == "attempting" && intent.Receipt == nil {
			continue
		}
		if intent.Phase != "attempting" || intent.State != "recorded" || intent.Receipt == nil {
			return unsettled
		}
		fields, err := strictFields(intent.Receipt.Disposition, "state", "outcome", "code", "detail", "eventSequence")
		if err != nil {
			return unsettled
		}
		switch jsonString(fields["state"]) {
		case "rejected":
			var code, detail string
			if json.Unmarshal(fields["code"], &code) != nil || code == "" || !saveNonNull(fields["detail"]) || json.Unmarshal(fields["detail"], &detail) != nil {
				return unsettled
			}
		case "terminal":
			outcome, err := strictFields(fields["outcome"], "kind")
			if err != nil || !oneOf(jsonString(outcome["kind"]), "completed", "cancelled", "interrupted", "refused") || saveNonNull(fields["eventSequence"]) {
				return unsettled
			}
		default:
			return unsettled
		}
	}
	var exists bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_config_intents')`).Scan(&exists); err != nil || !exists {
		return err
	}
	columns, err := conn.QueryContext(ctx, `PRAGMA table_info(go_stable_config_intents)`)
	if err != nil {
		return err
	}
	verified := false
	for columns.Next() {
		var cid, notnull, pk int
		var name, kind string
		var defaultValue sql.NullString
		if err = columns.Scan(&cid, &name, &kind, &notnull, &defaultValue, &pk); err != nil {
			columns.Close()
			return err
		}
		verified = verified || name == "activation_verified"
	}
	err = columns.Err()
	_ = columns.Close()
	if err != nil {
		return err
	}
	verification := "0"
	if verified {
		verification = "activation_verified"
	}
	rows, err := conn.QueryContext(ctx, `SELECT command_id,resolved,receipt_json,`+verification+` FROM go_stable_config_intents WHERE task_id=?`, task)
	if err != nil {
		return err
	}
	defer rows.Close()
	for rows.Next() {
		var command string
		var resolved, activated int
		var receipt sql.NullString
		if err = rows.Scan(&command, &resolved, &receipt, &activated); err != nil {
			return err
		}
		if resolved != 1 || !receipt.Valid {
			return unsettled
		}
		fields, err := strictFields([]byte(receipt.String), "commandId", "disposition")
		if err != nil || jsonString(fields["commandId"]) != command {
			return unsettled
		}
		disposition, err := strictFields(fields["disposition"], "state", "outcome", "code", "detail", "eventSequence")
		if err != nil {
			return unsettled
		}
		switch jsonString(disposition["state"]) {
		case "rejected":
			var code, detail string
			if json.Unmarshal(disposition["code"], &code) != nil || code == "" || !saveNonNull(disposition["detail"]) || json.Unmarshal(disposition["detail"], &detail) != nil {
				return unsettled
			}
		case "terminal":
			outcome, err := strictFields(disposition["outcome"], "kind")
			if err != nil {
				return unsettled
			}
			kind := jsonString(outcome["kind"])
			if kind == "completed" {
				var seq uint64
				if activated != 1 || json.Unmarshal(disposition["eventSequence"], &seq) != nil || seq == 0 {
					return unsettled
				}
			} else if !oneOf(kind, "cancelled", "interrupted", "refused") {
				return unsettled
			}
		default:
			return unsettled
		}
	}
	return rows.Err()
}
