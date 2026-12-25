//go:build darwin || linux

package resourcebroker

import (
	"errors"
	"fmt"
	"math"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// AnchorIdentity binds a PID to the host process observed during handoff. It
// is transient evidence; the Rust-compatible ledger still stores only a PID.
type AnchorIdentity struct {
	PID     uint32
	Started uint64
}

// CaptureAnchorIdentity fails closed when the operating system cannot verify
// the process birth stamp. Callers must also verify the authenticated peer.
func CaptureAnchorIdentity(pid uint32) (AnchorIdentity, error) {
	processes := hostProcesses{}
	if pid <= 1 || pid > math.MaxInt32 || !processes.alive(pid) {
		return AnchorIdentity{}, errors.New("reservation anchor is not alive")
	}
	started, ok := processes.startTime(pid)
	if !ok || !processes.alive(pid) {
		return AnchorIdentity{}, errors.New("reservation anchor identity is unavailable")
	}
	return AnchorIdentity{PID: pid, Started: started}, nil
}

func verifyAnchorIdentity(processes processState, anchor AnchorIdentity) error {
	if anchor.PID <= 1 || anchor.PID > math.MaxInt32 || !processes.alive(anchor.PID) {
		return errors.New("reservation anchor is not alive")
	}
	started, ok := processes.startTime(anchor.PID)
	if !ok || started != anchor.Started || !processes.alive(anchor.PID) {
		return errors.New("reservation anchor process identity changed")
	}
	return nil
}

// ReanchorTaskClaims moves the task's live unscoped reservations to the
// surviving runtime host. An error can follow successful changes; callers must
// reconcile before retry. Callers with peer evidence should capture and pass
// that same identity to ReanchorTaskClaimsVerified.
func (b *Broker) ReanchorTaskClaims(task string, pid uint32) ([]string, error) {
	anchor, err := CaptureAnchorIdentity(pid)
	if err != nil {
		return nil, err
	}
	return b.ReanchorTaskClaimsVerified(task, anchor)
}

// ReanchorTaskClaimsVerified checks the observed process identity under the
// authority lock before and after each ledger mutation. A post-write mismatch
// returns the changed IDs with an error; they are not evidence of a live owner.
func (b *Broker) ReanchorTaskClaimsVerified(task string, anchor AnchorIdentity) ([]string, error) {
	return b.reanchorTaskClaims(task, anchor, hostProcesses{})
}

func (b *Broker) reanchorTaskClaims(task string, anchor AnchorIdentity, processes processState) ([]string, error) {
	if b == nil || b.root == "" {
		return nil, errors.New("broker is not initialized")
	}
	task, err := wireuuid.Normalize(task)
	if err != nil {
		return nil, err
	}
	if err = verifyAnchorIdentity(processes, anchor); err != nil {
		return nil, err
	}
	ledger, err := openLedger(b.root)
	if err != nil {
		return nil, err
	}
	defer ledger.close()
	if err = verifyAnchorIdentity(processes, anchor); err != nil {
		return nil, err
	}
	rows, err := reconcileLedger(ledger, unprobedObservation(), uint64(time.Now().Unix()), processes)
	if err != nil {
		return nil, err
	}
	if err = verifyAnchorIdentity(processes, anchor); err != nil {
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
		if err = verifyAnchorIdentity(processes, anchor); err != nil {
			return anchored, errors.Join(failures, err)
		}
		if row.OwnerPID == nil || *row.OwnerPID != anchor.PID {
			_, err = reconcileLedgerOperation(ledger, unprobedObservation(), uint64(time.Now().Unix()), processes, brokerOperation{kind: operationReanchor, task: task, id: row.ID, ownerPID: anchor.PID})
			if err != nil {
				failures = errors.Join(failures, fmt.Errorf("anchor reservation %s: %w", row.ID, err))
				continue
			}
		}
		anchored = append(anchored, row.ID)
		if err = verifyAnchorIdentity(processes, anchor); err != nil {
			return anchored, errors.Join(failures, err)
		}
	}
	if err = verifyAnchorIdentity(processes, anchor); err != nil {
		return anchored, errors.Join(failures, err)
	}
	return anchored, failures
}

// reanchorClaimVerified changes only one granted claim and reports uncertainty
// if its owner identity changes after the ledger transaction.
func (b *Broker) reanchorClaimVerified(task, id string, anchor AnchorIdentity, processes processState) error {
	if b == nil || b.root == "" {
		return errors.New("broker is not initialized")
	}
	var err error
	task, err = wireuuid.Normalize(task)
	if err != nil {
		return err
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return err
	}
	if err = verifyAnchorIdentity(processes, anchor); err != nil {
		return err
	}
	ledger, err := openLedger(b.root)
	if err != nil {
		return err
	}
	defer ledger.close()
	if err = verifyAnchorIdentity(processes, anchor); err != nil {
		return err
	}
	_, err = reconcileLedgerOperation(ledger, unprobedObservation(), uint64(time.Now().Unix()), processes, brokerOperation{kind: operationReanchor, task: task, id: id, ownerPID: anchor.PID})
	if err != nil {
		return err
	}
	return verifyAnchorIdentity(processes, anchor)
}

// ReanchorClaimVerified preserves the exact granted task reservation across a
// daemon restart, using a caller-verified surviving runtime process identity.
func (b *Broker) ReanchorClaimVerified(task, id string, anchor AnchorIdentity) error {
	return b.reanchorClaimVerified(task, id, anchor, hostProcesses{})
}
