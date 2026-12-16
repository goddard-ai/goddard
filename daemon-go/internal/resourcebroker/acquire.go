package resourcebroker

import (
	"crypto/rand"
	"errors"
	"fmt"
	"math"
	"os"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type acquireOutcome struct {
	ID       string
	Borrowed bool
}

func resourceSubset(a, b resourceSet) bool {
	for _, key := range a.Exclusive {
		if !contains(b.Exclusive, key) {
			return false
		}
	}
	return a.ResidentDevices <= b.ResidentDevices && a.NativeBuilds <= b.NativeBuilds && a.DesktopInput <= b.DesktopInput
}
func emptyResources(r resourceSet) bool {
	return len(r.Exclusive) == 0 && r.ResidentDevices == 0 && r.NativeBuilds == 0 && r.DesktopInput == 0
}
func sameTurn(row *string, turn string) bool {
	return row == nil && turn == "" || row != nil && *row == turn
}

func newReservationID() (string, error) {
	var b [16]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", err
	}
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16]), nil
}

// NewReservationID prepares a broker acquisition identity for durable intent
// recording. It is not a reservation until the broker commits an acquisition.
func NewReservationID() (string, error) { return newReservationID() }

func applyAcquire(rows []reservation, op brokerOperation, policy resourcePolicy, now uint64, processes processState) ([]reservation, acquireOutcome, error) {
	var outcome acquireOutcome
	task, err := wireuuid.Normalize(op.task)
	if err != nil {
		return nil, outcome, err
	}
	turn := ""
	if op.turnID != "" {
		turn, err = wireuuid.Normalize(op.turnID)
		if err != nil {
			return nil, outcome, err
		}
	}
	id := op.id
	if id != "" {
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, outcome, err
		}
		for _, row := range rows {
			if row.ID == id {
				return nil, outcome, errors.New("reservation identity is already in use")
			}
		}
	}
	resources, err := validateResources(op.resources, policy, false)
	if err != nil {
		return nil, outcome, err
	}
	if strings.TrimSpace(op.purpose) == "" || len(op.purpose) > 512 {
		return nil, outcome, errors.New("purpose must contain 1–512 bytes")
	}
	if op.holderPID <= 1 || op.holderPID > math.MaxInt32 || !processes.alive(op.holderPID) {
		return nil, outcome, errors.New("reservation holder is not alive")
	}
	if op.waitSeconds > 86400 {
		return nil, outcome, errors.New("wait_seconds must be at most 86400")
	}
	borrowID := ""
	if op.parent != "" {
		parentID, e := wireuuid.Normalize(op.parent)
		if e != nil {
			return nil, outcome, e
		}
		var parent *reservation
		for i := range rows {
			r := &rows[i]
			if r.ID == parentID && r.Task == task && (r.TurnID == nil || sameTurn(r.TurnID, turn)) {
				parent = r
				break
			}
		}
		if parent == nil {
			return nil, outcome, errors.New("parent reservation is not owned by this task")
		}
		if parent.Cancelled || parent.Released || parent.GrantedAt == nil || (!emptyResources(parent.Resources) && !resourceSubset(resources, parent.Resources)) {
			return nil, outcome, errors.New("nested reservation must use an active parent's resource subset; acquire the full set at the outermost command")
		}
		if !emptyResources(parent.Resources) {
			borrowID = parentID
		}
	}
	for i := range rows {
		r := &rows[i]
		if turn != "" && sameTurn(r.TurnID, turn) && r.Task == task && r.GrantedAt != nil && !r.Cancelled && !r.Released && r.HolderPID == r.DaemonPID && (borrowID == "" || borrowID == r.ID) && resourceSubset(resources, r.Resources) {
			r.HolderPID = op.holderPID
			r.Purpose = op.purpose
			return rows, acquireOutcome{ID: r.ID}, nil
		}
	}
	if borrowID != "" {
		return rows, acquireOutcome{ID: borrowID, Borrowed: true}, nil
	}
	for _, r := range rows {
		if r.Task == task && (r.TurnID == nil || sameTurn(r.TurnID, turn)) && (r.GrantedAt != nil || r.TurnID != nil) && !r.Released && !r.Cancelled && !emptyResources(r.Resources) {
			return nil, outcome, errors.New("task already holds resources; pass parent for subset reuse or release before acquiring a new set")
		}
	}
	if id == "" {
		id, err = newReservationID()
		if err != nil {
			return nil, outcome, err
		}
	}
	var turnID *string
	if turn != "" {
		turnID = &turn
	}
	rows = append(rows, reservation{origin: -1, ID: id, Task: task, Purpose: op.purpose, Resources: resources, HolderPID: op.holderPID, DaemonPID: uint32(os.Getpid()), TurnID: turnID, RequestedAt: now, Deadline: now + uint64(op.waitSeconds)})
	return rows, acquireOutcome{ID: id}, nil
}
