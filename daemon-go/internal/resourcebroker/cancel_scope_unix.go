//go:build darwin || linux

package resourcebroker

import (
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// CancelScope reconciles and cancels every still-live reservation belonging to
// one task and turn. It is retryable after a crash: already cancelled or
// removed rows need no further action. The caller must fence new acquisitions
// for the scope before calling and until its lifecycle event is acknowledged.
// Cancelled rows with a live workload or device remain held by the broker.
func (b *Broker) CancelScope(task, scope string) error {
	if b == nil || b.root == "" {
		return errors.New("broker is not initialized")
	}
	task, err := wireuuid.Normalize(task)
	if err != nil {
		return err
	}
	scope, err = wireuuid.Normalize(scope)
	if err != nil {
		return err
	}
	ledger, err := openLedger(b.root)
	if err != nil {
		return err
	}
	defer ledger.close()
	now := uint64(time.Now().Unix())
	rows, err := reconcileLedger(ledger, unprobedObservation(), now, hostProcesses{})
	if err != nil {
		return err
	}
	for {
		id := ""
		for _, row := range rows {
			if row.Task == task && row.TurnID != nil && *row.TurnID == scope && !row.Cancelled && !row.Released {
				id = row.ID
				break
			}
		}
		if id == "" {
			return nil
		}
		matches := 0
		for _, row := range rows {
			if row.Task == task && row.ID == id {
				matches++
			}
		}
		if matches != 1 {
			return errors.New("ambiguous reservation identity")
		}
		rows, err = reconcileLedgerOperation(ledger, unprobedObservation(), uint64(time.Now().Unix()), hostProcesses{}, brokerOperation{kind: operationCancel, task: task, id: id})
		if err != nil {
			return err
		}
	}
}
