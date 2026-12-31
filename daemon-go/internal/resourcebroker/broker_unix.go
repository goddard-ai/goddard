//go:build darwin || linux

package resourcebroker

import (
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// Broker coordinates transactions at an explicitly supplied host authority
// root. The caller owns task authentication, turn settlement and runtime-host
// reanchoring; this package does not infer those authorities from a request.
type Broker struct {
	root    string
	observe func() observation
}

type ResourceSet = resourceSet
type ResourcePolicy = resourcePolicy
type Reservation = reservation
type AdmissionClaim = admissionOwner
type AdmissionBlocker = admissionBlocker

type Operation struct {
	Action      string
	ID          string // For acquire, an optional daemon-prepared identity, never agent wire input.
	Resources   ResourceSet
	Purpose     string
	HolderPID   uint32
	WorkloadPID uint32
	OwnerPID    uint32
	WaitSeconds uint32
	Parent      string
	Claim       AdmissionClaim
}

type Status struct {
	Policy               ResourcePolicy     `json:"policy"`
	Reservations         []Reservation      `json:"reservations"`
	ExternalDevices      []string           `json:"external_devices"`
	ObservationErrors    []string           `json:"observation_errors"`
	RequestID            *string            `json:"request_id"`
	Borrowed             bool               `json:"borrowed"`
	LeaseStatusSupported bool               `json:"lease_status_supported,omitempty"`
	AdmissionBlockers    []AdmissionBlocker `json:"admission_blockers,omitempty"`
}

var sharedObservationCache observationCache

func New(root string) (*Broker, error) {
	if root == "" {
		return nil, errors.New("broker root is required")
	}
	return &Broker{root: root, observe: hostObservation}, nil
}

// Operate performs a single Rust-compatible ledger transaction. The operation
// identity and optional turn ID must come from the authenticated daemon owner.
// An acquire with a prepared ID is not retryable as a new operation; after an
// uncertain outcome the owner must reconcile or cancel that exact identity.
func (b *Broker) Operate(task, turnID string, operation Operation) (Status, error) {
	return b.operate(task, turnID, operation, false)
}

// ClearLock is exclusively for authenticated human requests. Keep this
// authority separate from the operation vocabulary accepted from agents.
func (b *Broker) ClearLock(id string) (Status, error) {
	if id == "" {
		return Status{}, errors.New("reservation ID is required")
	}
	return b.operate("00000000-0000-0000-0000-000000000000", "", Operation{Action: "status", ID: id}, true)
}

func (b *Broker) operate(task, turnID string, operation Operation, clearLock bool) (Status, error) {
	var result Status
	if b == nil || b.root == "" || b.observe == nil {
		return result, errors.New("broker is not initialized")
	}
	task, err := wireuuid.Normalize(task)
	if err != nil {
		return result, err
	}
	if turnID != "" {
		turnID, err = wireuuid.Normalize(turnID)
		if err != nil {
			return result, err
		}
	}
	kinds := map[string]operationKind{"status": operationStatus, "lease_status": operationLeaseStatus, "reanchor": operationReanchor, "release": operationRelease, "cancel": operationCancel, "attach": operationAttach, "finish": operationFinish, "acquire": operationAcquire, "admission": operationAdmission}
	kind, ok := kinds[operation.Action]
	if !ok {
		return result, errors.New("unsupported broker operation")
	}
	id := operation.ID
	if id != "" {
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return result, err
		}
	}
	if kind != operationStatus && kind != operationAcquire && id == "" {
		return result, errors.New("reservation ID is required")
	}
	if operation.Parent != "" {
		operation.Parent, err = wireuuid.Normalize(operation.Parent)
		if err != nil {
			return result, err
		}
	}
	acquired := acquireOutcome{}
	admitted := admissionOutcome{}
	op := brokerOperation{clearLock: clearLock, kind: kind, task: task, id: id, turnID: turnID, ownerPID: operation.OwnerPID, holderPID: operation.HolderPID, workloadPID: operation.WorkloadPID, resources: operation.Resources, purpose: operation.Purpose, parent: operation.Parent, waitSeconds: operation.WaitSeconds, claim: operation.Claim, outcome: &acquired, admissionOutcome: &admitted}
	apply := func(ledger *lockedLedger, obs observation) error {
		rows, e := reconcileLedgerOperation(ledger, obs, uint64(time.Now().Unix()), hostProcesses{}, op)
		if e != nil {
			return e
		}
		for i := range rows {
			if rows[i].Resources.Exclusive == nil {
				rows[i].Resources.Exclusive = []string{}
			}
		}
		if rows == nil {
			rows = []reservation{}
		}
		external := externalDevices(rows, obs)
		if external == nil {
			external = []string{}
		}
		errors := append([]string{}, obs.Errors...)
		result = Status{Policy: ledger.policy, Reservations: rows, ExternalDevices: external, ObservationErrors: errors, LeaseStatusSupported: true}
		switch kind {
		case operationAcquire:
			result.RequestID = &acquired.ID
			result.Borrowed = acquired.Borrowed
		case operationAdmission:
			result.RequestID = &admitted.ID
			result.AdmissionBlockers = admitted.Blockers
		default:
			if id != "" {
				result.RequestID = &id
			}
		}
		return nil
	}
	fresh := (kind == operationAcquire || kind == operationAdmission) && (len(operation.Resources.Exclusive) > 0 || operation.Resources.ResidentDevices > 0)
	if fresh {
		err = withFreshInventory(b.root, b.observe, apply)
	} else {
		obs := unprobedObservation()
		if clearLock {
			obs = sharedObservationCache.ready()
		} else if kind == operationStatus {
			obs = sharedObservationCache.cached(b.observe)
		}
		var ledger *lockedLedger
		ledger, err = openLedger(b.root)
		if err == nil {
			err = apply(ledger, obs)
			_ = ledger.close()
		}
	}
	if err != nil {
		return Status{}, err
	}
	return result, nil
}
