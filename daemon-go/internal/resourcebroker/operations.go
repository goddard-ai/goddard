package resourcebroker

import (
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type operationKind uint8

const (
	operationStatus operationKind = iota
	operationLeaseStatus
	operationReanchor
	operationRelease
	operationCancel
)

type brokerOperation struct {
	kind     operationKind
	task     string
	id       string // Empty only for unscoped status.
	ownerPID uint32
}

// applyOperation runs after liveness reconciliation and before scheduling.
// It is internal until the remaining broker operations and wire routing exist.
func applyOperation(rows []reservation, op brokerOperation, processes processState) error {
	if op.kind > operationCancel {
		return errors.New("unsupported broker operation")
	}
	if op.kind == operationStatus && op.id == "" {
		return nil
	}
	task, err := wireuuid.Normalize(op.task)
	if err != nil {
		return err
	}
	id, err := wireuuid.Normalize(op.id)
	if err != nil {
		return err
	}
	if op.kind == operationStatus {
		for _, row := range rows {
			if row.ID == id {
				if row.Task != task {
					return errors.New("reservation is not owned by this task")
				}
				break
			}
		}
		return nil
	}
	var owned *reservation
	for i := range rows {
		if rows[i].ID == id && rows[i].Task == task {
			owned = &rows[i]
			break
		}
	}
	if owned == nil {
		return errors.New("reservation is not owned by this task")
	}
	switch op.kind {
	case operationLeaseStatus:
		return nil
	case operationReanchor:
		if owned.Cancelled || owned.Released || owned.TurnID != nil {
			return errors.New("reservation is not live")
		}
		if op.ownerPID <= 1 || op.ownerPID > math.MaxInt32 || !processes.alive(op.ownerPID) {
			return errors.New("reservation anchor is not alive")
		}
		owner := op.ownerPID
		owned.OwnerPID = &owner
	case operationRelease, operationCancel:
		owned.Cancelled = true
		owned.Released = true
	}
	return nil
}
