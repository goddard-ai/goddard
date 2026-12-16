//go:build darwin || linux

package resourcebroker

import (
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// CancelPrepared cancels a previously prepared acquisition identity. Absence
// is success because the broker may not have committed it, or may already have
// retired it. Callers must durably record the identity before acquisition and
// fence new uses of it while cleanup is in progress.
func (b *Broker) CancelPrepared(task, id string) error {
	if b == nil || b.root == "" {
		return errors.New("broker is not initialized")
	}
	task, err := wireuuid.Normalize(task)
	if err != nil {
		return err
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return err
	}
	ledger, err := openLedger(b.root)
	if err != nil {
		return err
	}
	defer ledger.close()
	rows, err := reconcileLedger(ledger, unprobedObservation(), uint64(time.Now().Unix()), hostProcesses{})
	if err != nil {
		return err
	}
	var found *reservation
	for i := range rows {
		if rows[i].ID != id {
			continue
		}
		if found != nil || rows[i].Task != task {
			return errors.New("reservation identity is not uniquely owned by this task")
		}
		found = &rows[i]
	}
	if found == nil || found.Cancelled || found.Released {
		return nil
	}
	_, err = reconcileLedgerOperation(ledger, unprobedObservation(), uint64(time.Now().Unix()), hostProcesses{}, brokerOperation{kind: operationCancel, task: task, id: id})
	return err
}
