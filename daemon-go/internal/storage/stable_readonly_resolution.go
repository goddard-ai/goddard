package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// Read-only agent commands always prefer a single use grant. Droid, Fx and Antigravity
// native review modes still send escalations to the user. Only explicit
// full access mode may automatically answer other tool approvals.
func automaticApproval(provider, mode string, opening json.RawMessage) (string, json.RawMessage, bool) {
	env, err := strictFields(opening, "event")
	if err != nil {
		return "", nil, false
	}
	event, err := strictFields(env["event"], "kind", "class", "requestId", "subject")
	if err != nil || jsonString(event["kind"]) != "requestOpened" || jsonString(event["class"]) != "approval" {
		return "", nil, false
	}
	var id *string
	if json.Unmarshal(event["requestId"], &id) != nil || id == nil {
		return "", nil, false
	}
	var subject map[string]json.RawMessage
	if json.Unmarshal(event["subject"], &subject) != nil {
		return "", nil, false
	}
	var input any
	switch {
	case provider == "codex":
		if jsonString(subject["method"]) != "item/commandExecution/requestApproval" || json.Unmarshal(subject["params"], &input) != nil || !stableReadonlyAgentInput(input) {
			return "", nil, false
		}
		return *id, json.RawMessage(`{"decision":"accept"}`), true
	case stableACPProvider(provider):
		var tool map[string]json.RawMessage
		if json.Unmarshal(subject["toolCall"], &tool) != nil || tool == nil {
			return "", nil, false
		}
		readonly := jsonString(tool["kind"]) == "execute" && json.Unmarshal(tool["rawInput"], &input) == nil && stableReadonlyAgentInput(input)
		// Claude enforces bypassPermissions itself. Any remaining request
		// is an explicit escalation, even in Full Access.
		full := oneOf(provider, "droid", "fx", "antigravity") && mode == "fullAccess"
		if !readonly && !full {
			return "", nil, false
		}
		var options []map[string]json.RawMessage
		if json.Unmarshal(subject["options"], &options) != nil {
			return "", nil, false
		}
		kinds := []string{"allow_once"}
		if full {
			if readonly {
				kinds = append(kinds, "allow_always")
			} else {
				kinds = []string{"allow_always", "allow_once"}
			}
		}
		for _, kind := range kinds {
			for _, option := range options {
				if jsonString(option["kind"]) != kind {
					continue
				}
				value := jsonString(option["optionId"])
				if value == "" {
					return "", nil, false
				}
				resolution, _ := json.Marshal(map[string]string{"optionId": value})
				return *id, resolution, true
			}
		}

	}
	return "", nil, false
}

type automaticOpening struct {
	raw        json.RawMessage
	resolution json.RawMessage
}

// A key suppresses the approval card. Its value is an optional host warning.
type autoApprovalResults map[string]error

// resolveAutomaticApprovals runs under the managed attachment and attachment
// gates. The host's original opening and pending disposition are reconciled
// before each automatic reply. Unknown outcomes stop the caller for recovery.
func (a *ManagedStableAttachment) resolveAutomaticApprovals(ctx context.Context, openings []json.RawMessage, newID func() (string, error)) (autoApprovalResults, error) {
	if len(openings) == 0 {
		return nil, nil
	}
	live := a.attachment.live
	live.mu.Lock()
	track := live.updates[a.taskID]
	provider := ""
	mode := jsonString(live.sessions[a.taskID]["runtime_mode"])
	if track != nil {
		provider = track.columns.Provider
	}
	live.mu.Unlock()
	if provider == "" {
		return nil, errors.New("stable runtime task is unavailable")
	}
	candidates := make(map[string]automaticOpening)
	var order []string
	settled := make(map[string]bool, len(a.attachment.state.SettledRuntimeTurns))
	for turn := range a.attachment.state.SettledRuntimeTurns {
		settled[turn] = true
	}
	for _, raw := range openings {
		var envelope struct {
			Event struct {
				Kind string `json:"kind"`
				Turn string `json:"turnId"`
			} `json:"event"`
		}
		if json.Unmarshal(raw, &envelope) != nil {
			return nil, errors.New("invalid runtime event")
		}
		if envelope.Event.Kind == "turnCompleted" || envelope.Event.Kind == "turnCancelled" {
			turn, err := wireuuid.Normalize(envelope.Event.Turn)
			if err != nil {
				return nil, errors.New("invalid runtime terminal turn identity")
			}
			settled[turn] = true
		}
		ignored, err := a.ignoredManagedRequest(raw)
		if err != nil {
			return nil, err
		}
		if !ignored {
			ignored, err = ignoredStableRequest(raw, settled)
			if err != nil {
				return nil, err
			}
		}
		if ignored {
			continue
		}
		id, resolution, ok := automaticApproval(provider, mode, raw)
		if !ok {
			continue
		}
		if _, duplicate := candidates[id]; duplicate {
			return nil, errors.New("duplicate automatic approval request")
		}
		candidates[id] = automaticOpening{raw: raw, resolution: resolution}
		order = append(order, id)
	}
	if len(candidates) == 0 {
		return nil, nil
	}
	if a.owner == nil || a.stream == nil || newID == nil {
		return nil, errors.New("automatic approval owner is unavailable")
	}
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	stored, err := LoadStableLink(ctx, conn, a.taskID)
	_ = conn.Close()
	if err != nil {
		return nil, err
	}
	if stored == nil || *stored != a.attachment.row {
		return nil, errors.New("stable runtime attachment owner changed")
	}
	inventory, err := a.stream.Reconcile(ctx, a.attachment.epoch)
	if err != nil {
		return nil, err
	}
	var details stableInventoryRequests
	if err = reconcileStableInventory(inventory, a.attachment.epoch, a.attachment.row, provider, nil, nil, true, &details, a.attachment.agentEvidence); err != nil {
		return nil, err
	}
	if oneOf(provider, "droid", "fx", "antigravity", "claude") {
		// Recheck both authorities under the write gate before releasing a reply.
		live.mu.Lock()
		savedMode := jsonString(live.sessions[a.taskID]["runtime_mode"])
		live.mu.Unlock()
		if savedMode != mode {
			return nil, errors.New("ACP access mode changed during approval")
		}
		if err := validateStableLaunch(inventory, a.attachment.row, provider, mode, false); err != nil {
			return nil, err
		}
	}
	pending, err := ReconcileStablePendingRequests(ctx, a.stream, a.attachment.epoch, a.attachment.row, details.HighWater, details.OpenTurns, details.RequestIDs)
	if err != nil {
		return nil, err
	}
	a.attachment.state.noteUnsettledAnswers(pending)
	suppressed := make(autoApprovalResults, len(candidates))
	for _, id := range order {
		candidate := candidates[id]
		var envelope struct {
			Sequence *uint64 `json:"sequence"`
		}
		if json.Unmarshal(candidate.raw, &envelope) != nil || envelope.Sequence == nil || *envelope.Sequence > details.HighWater {
			return nil, errors.New("automatic approval is ahead of runtime inventory")
		}
		original, exists := pending.Openings[id]
		if !exists {
			suppressed[id] = nil
			continue
		}
		if !sameApprovalOpening(candidate.raw, original) {
			return nil, errors.New("automatic approval opening changed")
		}
		commandID, err := newID()
		if err != nil {
			return nil, err
		}
		action, err := json.Marshal(map[string]any{"op": "resolveRequest", "requestId": id, "resolution": candidate.resolution})
		if err != nil {
			return nil, err
		}
		ref := &runtimeipc.SessionRef{SessionID: a.attachment.row.RuntimeSessionID, Generation: a.attachment.row.Generation}
		receipt, err := a.owner.Execute(ctx, commandID, ref, action)
		if err != nil {
			return nil, errors.New("automatic approval outcome requires reconciliation")
		}
		warning, valid := answerDisposition(receipt.Disposition)
		if !valid {
			return nil, errors.New("automatic approval outcome requires reconciliation")
		}
		a.attachment.state.noteUnsettledAnswer(id, details.HighWater)
		suppressed[id] = warning
	}
	return suppressed, nil
}
func sameApprovalOpening(left, right json.RawMessage) bool {
	decode := func(raw json.RawMessage) (any, bool) {
		var value any
		decoder := json.NewDecoder(bytes.NewReader(raw))
		decoder.UseNumber()
		if decoder.Decode(&value) != nil {
			return nil, false
		}
		return value, true
	}
	a, ok := decode(left)
	if !ok {
		return false
	}
	b, ok := decode(right)
	return ok && reflect.DeepEqual(a, b)
}
