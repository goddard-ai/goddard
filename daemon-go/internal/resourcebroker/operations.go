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
	operationAttach
	operationFinish
	operationAcquire
	operationAdmission
)

type brokerOperation struct {
	clearLock        bool
	kind             operationKind
	task             string
	id               string // Empty only for unscoped status.
	ownerPID         uint32
	workloadPID      uint32
	holderPID        uint32
	turnID           string
	resources        resourceSet
	purpose          string
	parent           string
	waitSeconds      uint32
	outcome          *acquireOutcome
	claim            admissionOwner
	admissionOutcome *admissionOutcome
}

// applyOperation runs after liveness reconciliation and before scheduling.
// It is internal until the remaining broker operations and wire routing exist.
func applyOperation(rows []reservation, op brokerOperation, processes processState) error {
	if op.kind > operationFinish {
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
	turn := ""
	if op.turnID != "" {
		turn, err = wireuuid.Normalize(op.turnID)
		if err != nil {
			return err
		}
	}
	if op.kind == operationStatus && op.clearLock {
		return clearAttachedLock(rows, id, processes)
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
	case operationAttach:
		if owned.Cancelled || owned.Released || owned.GrantedAt == nil || owned.WorkloadPID != nil || (owned.TurnID != nil && (*owned.TurnID != turn || owned.HolderPID == owned.DaemonPID)) {
			return errors.New("reservation is not available to attach a workload")
		}
		if op.workloadPID <= 1 || op.workloadPID > math.MaxInt32 || !processes.groupAlive(op.workloadPID) {
			return errors.New("workload process group is not alive")
		}
		pid := op.workloadPID
		owned.WorkloadPID = &pid
		if stamp, ok := processes.startTime(pid); ok {
			owned.WorkloadStarted = &stamp
		} else {
			owned.WorkloadStarted = nil
		}
	case operationFinish:
		if turn == "" || owned.TurnID == nil || *owned.TurnID != turn || owned.HolderPID != op.holderPID || owned.GrantedAt == nil || owned.Cancelled || owned.Released {
			return errors.New("reservation is no longer held by this turn and caller")
		}
		if owned.WorkloadPID != nil && processes.groupAlive(*owned.WorkloadPID) {
			return errors.New("reservation still has a live workload")
		}
		owned.WorkloadPID = nil
		owned.WorkloadStarted = nil
		owned.HolderPID = owned.DaemonPID
	}
	return nil
}

// The runner stops its own process group. Capacity stays reserved until
// liveness reconciliation observes the group's exit.
func clearAttachedLock(rows []reservation, id string, processes processState) error {
	for i := range rows {
		row := &rows[i]
		if row.ID != id {
			continue
		}
		if row.GrantedAt == nil || row.Admission != nil || emptyResources(row.Resources) {
			return errors.New("this reservation cannot be cleared as an attached workload")
		}
		if row.WorkloadPID == nil {
			return errors.New("this lock has no attached workload to stop")
		}
		pid := *row.WorkloadPID
		if processes.groupAlive(pid) {
			stamp, ok := processes.startTime(pid)
			if !ok || row.WorkloadStarted == nil || stamp != *row.WorkloadStarted {
				return errors.New("the attached workload identity could not be verified")
			}
		}
		row.Cancelled, row.Released = true, true
		break
	}
	return nil
}
