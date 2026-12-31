package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// The host echoes the provider envelope. Resolve the original prompt and
// sender from the receipt committed before delivery, including after a
// crash between provider acceptance and the second receipt write.
type employeeSteer struct {
	Report                                         string
	Rejected                                       bool
	Control                                        bool
	Prompt, Transport, Sender, SteerTurn, Delivery string
}

func loadEmployeeSteer(ctx context.Context, conn *sql.Conn, task, id, turn, message string) (employeeSteer, error) {
	var receipt employeeSteer
	var raw string
	err := conn.QueryRowContext(ctx, `SELECT j.value FROM boss_records r, json_each(r.data,'$.ticket.composerReceipts') j
	WHERE r.collection IN ('employees','retiredEmployees') AND json_extract(r.data,'$.sessionId')=?
	AND json_extract(j.value,'$.submissionId')=?`, task, id).Scan(&raw)
	if err != nil {
		return receipt, err
	}
	if err = json.Unmarshal([]byte(raw), &receipt); err != nil {
		return receipt, err
	}
	if err = receipt.validate(task, turn, message); err != nil {
		return employeeSteer{}, err
	}
	return receipt, nil
}

func (r employeeSteer) validate(task, turn, message string) error {
	if r.Rejected || r.Delivery != "steer" && r.Delivery != "interrupt" || r.Prompt == "" {
		return errors.New("invalid employee steer receipt")
	}
	// Earlier human composer receipts did not store the turn.
	if r.SteerTurn != turn && (r.SteerTurn != "" || r.Control || r.Sender != "") {
		return errors.New("employee steer turn changed")
	}
	expected := r.Prompt
	if r.Sender != "" {
		id, err := wireuuid.Normalize(r.Sender)
		if !r.Control || err != nil || id != r.Sender {
			return errors.New("invalid employee steer sender")
		}
		if id != task {
			if r.Transport == "" {
				return errors.New("employee steer envelope is missing")
			}
			expected = r.Transport
		}
	}
	if message != expected {
		return errors.New("employee steer content changed")
	}
	return nil
}
