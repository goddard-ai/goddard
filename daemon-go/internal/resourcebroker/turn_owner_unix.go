//go:build darwin || linux

package resourcebroker

import (
	"errors"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// TurnOwner belongs to one authenticated agent runtime. The daemon must bind
// it to that runtime's credential and feed it committed lifecycle events.
// Revocation and turn settlement cancel exact recorded IDs, never a later turn.
type TurnOwner struct {
	mu      sync.Mutex
	broker  *Broker
	task    string
	active  bool
	open    bool
	working bool
	scope   string
	turnID  string
	ids     []string
	seen    map[string]struct{}
	anchor  *AnchorIdentity
}

func NewTurnOwner(task string, broker *Broker) (*TurnOwner, error) {
	if broker == nil {
		return nil, errors.New("resource broker is unavailable")
	}
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return nil, err
	}
	return &TurnOwner{broker: broker, task: id, active: true, seen: make(map[string]struct{})}, nil
}

// TaskID identifies the immutable credential owner of this authority.
func (o *TurnOwner) TaskID() string { return o.task }

// AcquisitionScope reports the current scope while the caller holds the
// runtime authority gate. A stopped turn cannot acquire resources.
func (o *TurnOwner) AcquisitionScope() (string, error) {
	o.mu.Lock()
	defer o.mu.Unlock()
	if !o.active {
		return "", errors.New("agent resource authority is revoked")
	}
	if o.open && o.scope == "" {
		return "", errors.New("the agent turn is stopping")
	}
	return o.scope, nil
}

// ApplyCommittedState synchronizes a gated owner after durable lifecycle
// cleanup. The caller must have completed all cleanup for retired scopes and
// must exclude concurrent operations for this runtime while applying it.
func (o *TurnOwner) ApplyCommittedState(phase, turn string) error {
	if phase == "open" || phase == "interrupted" {
		id, err := wireuuid.Normalize(turn)
		if err != nil || id != turn {
			return errors.New("invalid committed resource turn")
		}
	} else if (phase != "idle" && phase != "terminated") || turn != "" {
		return errors.New("invalid committed resource state")
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	if !o.active {
		return errors.New("agent resource authority is revoked")
	}
	if phase == "open" && o.open && o.scope == "" && o.turnID == turn {
		return errors.New("stopped resource turn cannot reopen")
	}
	retired := phase == "terminated" || phase == "interrupted" || (o.open && (phase == "idle" || o.turnID != turn))
	if retired {
		o.takeIDs()
	}
	switch phase {
	case "idle":
		o.open, o.working, o.scope, o.turnID = false, false, "", ""
	case "open":
		o.open, o.working, o.scope, o.turnID = true, true, turn, turn
	case "interrupted":
		o.open, o.working, o.scope, o.turnID = true, false, "", turn
	case "terminated":
		o.active, o.open, o.working, o.scope, o.turnID = false, false, false, "", ""
	}
	return nil
}

// BindAnchor captures the runtime process identity when ownership is bound.
// The caller is responsible for authenticating the runtime peer itself.
func (o *TurnOwner) BindAnchor(pid uint32) error {
	if pid == 0 {
		return nil
	}
	anchor, err := CaptureAnchorIdentity(pid)
	if err != nil {
		return err
	}
	return o.BindAnchorIdentity(anchor)
}

// BindAnchorIdentity retains an identity already tied to the authenticated
// runtime peer. It refuses a process that changed while being verified.
func (o *TurnOwner) BindAnchorIdentity(anchor AnchorIdentity) error {
	if err := verifyAnchorIdentity(hostProcesses{}, anchor); err != nil {
		return err
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	if !o.active {
		return errors.New("agent resource authority is revoked")
	}
	if o.anchor != nil {
		return errors.New("resource anchor is already bound")
	}
	o.anchor = &anchor
	return nil
}

// AnchorGranted best-effort transfers a granted unscoped lease to the
// surviving runtime host. The returned status still describes the original
// operation, matching the Rust daemon's re-anchoring behavior.
func (o *TurnOwner) AnchorGranted(status Status, anchor uint32) {
	if anchor == 0 || status.RequestID == nil {
		return
	}
	o.mu.Lock()
	var identity AnchorIdentity
	bound := o.active && o.anchor != nil && o.anchor.PID == anchor
	if bound {
		identity = *o.anchor
	}
	o.mu.Unlock()
	if !bound {
		return
	}
	for _, row := range status.Reservations {
		if row.ID == *status.RequestID && row.GrantedAt != nil && !row.Cancelled && !row.Released && row.TurnID == nil && (row.OwnerPID == nil || *row.OwnerPID != anchor) {
			_ = o.broker.reanchorClaimVerified(o.task, row.ID, identity, hostProcesses{})
			return
		}
	}
}

// Start starts a resource scope only for a newly opened provider turn. A
// cancelled but still open turn remains fenced until it finishes.
func (o *TurnOwner) Start() error {
	o.mu.Lock()
	defer o.mu.Unlock()
	if !o.active {
		return errors.New("agent resource authority is revoked")
	}
	if !o.open {
		id, err := newReservationID()
		if err != nil {
			return err
		}
		o.scope = id
		o.turnID = id
	}
	o.open = true
	o.working = true
	return nil
}

// StartScope restores or opens a scope derived from committed runtime turn
// evidence. Replaying the same start is idempotent; a different open turn
// requires reconciliation and a cancelled turn remains fenced.
func (o *TurnOwner) StartScope(turnID string) error {
	id, err := wireuuid.Normalize(turnID)
	if err != nil {
		return err
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	if !o.active {
		return errors.New("agent resource authority is revoked")
	}
	if o.open && o.turnID != id {
		return errors.New("overlapping resource turns require reconciliation")
	}
	if !o.open {
		o.scope = id
		o.turnID = id
	}
	o.open = true
	o.working = true
	return nil
}
func (o *TurnOwner) Park() {
	o.mu.Lock()
	defer o.mu.Unlock()
	if o.open {
		o.working = false
	}
}

// Operate rejects daemon-only operations. Acquisition is tracked after its
// ledger commit; if settlement or revocation won the race, its new reservation
// is cancelled rather than returned as authority for a dead turn.
func (o *TurnOwner) Operate(operation Operation) (Status, error) {
	o.mu.Lock()
	if !o.active {
		o.mu.Unlock()
		return Status{}, errors.New("agent resource authority is revoked")
	}
	if operation.Action == "admission" || operation.Action == "reanchor" {
		o.mu.Unlock()
		return Status{}, errors.New("admission reservations are daemon-internal")
	}
	scope := ""
	if operation.Action == "acquire" || operation.Action == "attach" || operation.Action == "finish" {
		if o.open && o.scope == "" {
			o.mu.Unlock()
			return Status{}, errors.New("the agent turn is stopping")
		}
		scope = o.scope
	}
	o.mu.Unlock()
	status, err := o.broker.Operate(o.task, scope, operation)
	if err != nil {
		return Status{}, err
	}
	if operation.Action != "acquire" || status.Borrowed || status.RequestID == nil {
		return status, nil
	}
	id := *status.RequestID
	o.mu.Lock()
	if o.active && o.scope == scope {
		if _, exists := o.seen[id]; !exists {
			o.seen[id] = struct{}{}
			o.ids = append(o.ids, id)
		}
		o.mu.Unlock()
		return status, nil
	}
	o.mu.Unlock()
	_, cancelErr := o.broker.Operate(o.task, "", Operation{Action: "cancel", ID: id})
	if cancelErr != nil {
		return Status{}, errors.Join(errors.New("the agent turn ended during resource acquisition"), cancelErr)
	}
	return Status{}, errors.New("the agent turn ended during resource acquisition")
}

// Settle retires the scope before cancelling its captured IDs. When closeTurn
// is false, the open turn remains fenced until a later completion or exit.
// The returned channel closes after the background cancellation attempts.
func (o *TurnOwner) Settle(closeTurn bool) <-chan error {
	o.mu.Lock()
	if closeTurn {
		o.open = false
		o.working = false
		o.turnID = ""
	}
	o.scope = ""
	ids := o.takeIDs()
	o.mu.Unlock()
	return o.cancelIDs(ids)
}

// Revoke fences new operations and retires all captured reservations.
func (o *TurnOwner) Revoke() <-chan error {
	o.mu.Lock()
	o.active = false
	o.scope = ""
	ids := o.takeIDs()
	o.mu.Unlock()
	return o.cancelIDs(ids)
}

// takeIDs requires o.mu; asynchronous cancellation only receives this snapshot.
func (o *TurnOwner) takeIDs() []string {
	ids := o.ids
	o.ids = nil
	clear(o.seen)
	return ids
}
func (o *TurnOwner) cancelIDs(ids []string) <-chan error {
	done := make(chan error, 1)
	go func() {
		var result error
		for _, id := range ids {
			_, err := o.broker.Operate(o.task, "", Operation{Action: "cancel", ID: id})
			if err != nil {
				result = errors.Join(result, err)
			}
		}
		done <- result
		close(done)
	}()
	return done
}
