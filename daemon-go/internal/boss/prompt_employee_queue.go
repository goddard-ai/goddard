package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// AppendQueuedEmployeePromptInTransaction appends a prompt only to an active
// queued employee's ticket. Durable supervisor/Boss control and coordinator
// availability are checked here. The trusted authorize callback must still
// validate the complete Boss state, settings, host request and runtime
// lifecycle/interruption evidence without retaining the connection or lease.
// The caller owns an immediate FULL-synchronous transaction, must atomically
// write its bound host receipt, and must roll back on any error. A false result
// makes no change and requires the caller to select the correct lifecycle path.
func (l *PromptAuthorityLease) AppendQueuedEmployeePromptInTransaction(ctx context.Context, conn *sql.Conn, source, target, prompt string, authorize func(context.Context, *sql.Conn, PromptRoute) error) (bool, error) {
	if l == nil || authorize == nil || strings.TrimSpace(prompt) == "" {
		return false, errors.New("queued employee prompt authority is unavailable")
	}
	if !l.mu.TryRLock() {
		return false, storage.ErrAgentPromptAuthorityBusy
	}
	defer l.mu.RUnlock()
	if l.closed {
		return false, errors.New("Boss authority lease is closed")
	}
	if err := l.owner.ValidateBossConnection(ctx, conn); err != nil {
		return false, err
	}
	source, err := wireuuid.Normalize(source)
	if err != nil {
		return false, err
	}
	target, err = wireuuid.Normalize(target)
	if err != nil {
		return false, err
	}
	route, err := ResolvePromptRouteInTransaction(ctx, conn, l.journal, source, target)
	if err != nil {
		return false, err
	}
	if route.Kind != PromptRouteControl || route.Target != target || !route.ResolvedTarget.Employee {
		return false, errors.New("queued employee prompt route changed")
	}
	if route.Sender.BossPrincipal() {
		if err := EnsurePromptCoordinatorAvailableInTransaction(ctx, conn, l.journal, l.continuity, source); err != nil {
			return false, err
		}
	}
	raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil || len(raw) == 0 {
		if err != nil {
			return false, err
		}
		return false, errors.New("Boss state is unavailable")
	}
	state, err := continuityObject(raw)
	if err != nil {
		return false, err
	}
	stateRevision, err := continuityRequired[uint64](state, "revision")
	if err != nil {
		return false, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil || employees == nil {
		return false, errors.New("Boss employee roster is unavailable")
	}
	selected := -1
	var employee map[string]json.RawMessage
	for i, value := range employees {
		entry, err := continuityObject(value)
		if err != nil {
			return false, err
		}
		id, err := continuityUUID(entry, "sessionId")
		if err != nil {
			return false, err
		}
		if id == target {
			if selected >= 0 {
				return false, errors.New("duplicate Boss employee identity")
			}
			selected, employee = i, entry
		}
	}
	if selected < 0 {
		return false, errors.New("queued employee prompt target changed")
	}
	supervisor, err := continuityUUID(employee, "supervisorId")
	if err != nil {
		return false, err
	}
	if !route.Sender.BossPrincipal() && supervisor != source {
		return false, errors.New("only the Boss or this employee's supervisor can control it")
	}
	cancelled, err := bossBoolDefault(employee, "cancelled")
	if err != nil {
		return false, err
	}
	if cancelled {
		return false, errors.New("Boss employee's ticket was cancelled")
	}
	if err := authorize(ctx, conn, route); err != nil {
		return false, err
	}
	stateName := "working"
	if _, ok := employee["state"]; ok {
		stateName, err = continuityRequired[string](employee, "state")
		if err != nil {
			return false, err
		}
	}
	if stateName != "queued" && stateName != "dispatching" && stateName != "working" && stateName != "finishing" && stateName != "expired" {
		return false, errors.New("invalid Boss employee lifecycle")
	}
	expired := false
	if _, ok := employee["expired"]; ok {
		expired, err = continuityRequired[bool](employee, "expired")
		if err != nil {
			return false, err
		}
	}
	if expired || stateName != "queued" || !continuityPresent(employee["ticket"]) {
		return false, nil
	}
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return false, err
	}
	pending, err := continuityArray(ticket, "pendingPrompts")
	if err != nil {
		return false, err
	}
	for _, item := range pending {
		var text *string
		if json.Unmarshal(item, &text) != nil || text == nil {
			return false, errors.New("invalid queued employee prompt")
		}
	}
	encodedPrompt, err := json.Marshal(prompt)
	if err != nil {
		return false, err
	}
	pending = append(pending, encodedPrompt)
	if ticket["pendingPrompts"], err = json.Marshal(pending); err != nil {
		return false, err
	}
	if employee["ticket"], err = json.Marshal(ticket); err != nil {
		return false, err
	}
	if employees[selected], err = json.Marshal(employee); err != nil {
		return false, err
	}
	if state["employees"], err = json.Marshal(employees); err != nil {
		return false, err
	}
	now := time.Now().Unix()
	if now < 0 {
		now = 0
	}
	if err = reconcileInstructionPins(state, uint64(now)); err != nil {
		return false, err
	}
	if stateRevision < math.MaxUint64 {
		stateRevision++
	}
	state["revision"] = json.RawMessage(strconv.FormatUint(stateRevision, 10))
	updated, err := json.Marshal(state)
	if err != nil {
		return false, err
	}
	if _, err = l.saveSnapshotInTransaction(ctx, conn, &revision, updated); err != nil {
		return false, err
	}
	return true, nil
}
