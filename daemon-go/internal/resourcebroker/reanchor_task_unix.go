//go:build darwin || linux

package resourcebroker

import (
	"errors"
	"fmt"
	"math"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ReanchorTaskClaims moves the task's live unscoped reservations to the
// surviving runtime host. It returns only identities confirmed anchored.
// Scoped, cancelled, released, and other tasks' reservations are untouched.
// An error can follow successful changes; callers must reconcile before retry.
func (b *Broker) ReanchorTaskClaims(task string, anchor uint32) ([]string, error) {
	if b == nil || b.root == "" {
		return nil, errors.New("broker is not initialized")
	}
	task, err := wireuuid.Normalize(task)
	if err != nil {
		return nil, err
	}
	processes := hostProcesses{}
	if anchor <= 1 || anchor > math.MaxInt32 || !processes.alive(anchor) {
		return nil, errors.New("reservation anchor is not alive")
	}
	ledger, err := openLedger(b.root)
	if err != nil {
		return nil, err
	}
	defer ledger.close()
	rows, err := reconcileLedger(ledger, unprobedObservation(), uint64(time.Now().Unix()), processes)
	if err != nil {
		return nil, err
	}
	seen := make(map[string]bool, len(rows))
	for _, row := range rows {
		if seen[row.ID] {
			return nil, errors.New("ambiguous reservation identity")
		}
		seen[row.ID] = true
	}
	anchored := make([]string, 0)
	var failures error
	for _, row := range rows {
		if row.Task != task || row.TurnID != nil || row.Cancelled || row.Released {
			continue
		}
		if row.OwnerPID == nil || *row.OwnerPID != anchor {
			_, err = reconcileLedgerOperation(ledger, unprobedObservation(), uint64(time.Now().Unix()), processes, brokerOperation{kind: operationReanchor, task: task, id: row.ID, ownerPID: anchor})
			if err != nil {
				failures = errors.Join(failures, fmt.Errorf("anchor reservation %s: %w", row.ID, err))
				continue
			}
		}
		anchored = append(anchored, row.ID)
	}
	return anchored, failures
}
