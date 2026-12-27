package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

var errAgentPromptNotReady = errors.New("agent queued prompt is waiting for runtime settlement")

// ErrAgentQueueRetry means a concurrent edit invalidated an uncommitted drain.
var ErrAgentQueueRetry = errors.New("agent prompt queue changed before dispatch")

// DrainAgentQueueOnce selects one agent-owned entry and attempts its durable
// submission. notify runs after the queue, transcript and delivery intent have
// committed, before host contact. A false result means nothing was committed;
// ErrAgentQueueRetry requests a fresh selection. A true result with an error
// means delivery requires reconciliation. The lifecycle gate revalidates
// eligibility and queue identity before the write.
func (a *ManagedStableAttachment) DrainAgentQueueOnce(ctx context.Context, nowSeconds, nowMillis uint64, newID func() (string, error), notify func(SubmittedPrompt)) (bool, error) {
	return a.drainQueue(ctx, nowSeconds, nowMillis, newID, notify, nil)
}

// ComposerAuthority verifies that a persisted human receipt still matches the
// active employee and the exact queued message inside the submission transaction.
type ComposerAuthority func(context.Context, *sql.Conn, string, string, string) (bool, error)

func (a *ManagedStableAttachment) DrainComposerQueueOnce(ctx context.Context, nowSeconds, nowMillis uint64, newID func() (string, error), notify func(SubmittedPrompt), authorize ComposerAuthority) (bool, error) {
	if authorize == nil {
		return false, errors.New("employee prompt authority is unavailable")
	}
	return a.drainQueue(ctx, nowSeconds, nowMillis, newID, notify, authorize)
}

func (a *ManagedStableAttachment) drainQueue(ctx context.Context, nowSeconds, nowMillis uint64, newID func() (string, error), notify func(SubmittedPrompt), authorize ComposerAuthority) (bool, error) {
	if a == nil || ctx == nil || newID == nil || notify == nil {
		return false, errors.New("agent queue drain is unavailable")
	}
	a.mu.Lock()
	if a.closed || a.manager == nil || a.attachment == nil || a.attachment.live == nil || a.owner == nil {
		a.mu.Unlock()
		return false, errors.New("stable runtime attachment is closed")
	}
	snapshot, _, err := a.attachment.live.BeginSessionUpdate(ctx, a.taskID)
	a.mu.Unlock()
	if errors.Is(err, ErrSessionWriteConflict) {
		return false, ErrAgentQueueRetry
	}
	if err != nil {
		return false, err
	}
	queue, err := savedQueue(snapshot)
	if err != nil {
		return false, err
	}
	var prompt SubmittedPrompt
	for _, item := range queue {
		value, ok := decodeQueuedMessage(item.raw)
		if !ok {
			return false, errors.New("invalid queued agent prompt")
		}
		source, ok := value["source"].(map[string]any)
		if !ok {
			continue
		}
		agent, ok := source["agent"].(map[string]any)
		if !ok {
			return false, errors.New("invalid queued agent source")
		}
		prompt.MessageID, prompt.Message = item.id, value["content"].(string)
		if sender, ok := agent["sentBy"].(string); ok {
			prompt.SentByTask = &sender
		}
		break
	}
	if prompt.MessageID == "" || (authorize != nil && prompt.SentByTask != nil) {
		return false, nil
	}
	delivery := StableSubmission{MessageID: prompt.MessageID}
	ids := []*string{&prompt.TurnID, &delivery.DeliveryID, &delivery.RuntimeTurnID, &delivery.PermitCommandID, &delivery.SubmitCommandID}
	seen := map[string]bool{prompt.MessageID: true}
	for _, dest := range ids {
		id, err := newID()
		if err != nil {
			return false, err
		}
		normal, err := wireuuid.Normalize(id)
		if err != nil || normal != id || id == "00000000-0000-0000-0000-000000000000" || seen[id] {
			return false, errors.New("invalid agent queue delivery identity")
		}
		seen[id] = true
		*dest = id
	}
	delivery.ProductTurnID = prompt.TurnID
	committed := false
	publish := func() {
		committed = true
		notify(prompt)
	}
	if authorize == nil {
		_, err = a.submitAgentQueuedPrompt(ctx, prompt, delivery, "", nowSeconds, nowMillis, publish)
	} else {
		check := func(ctx context.Context, conn *sql.Conn) error {
			allowed, err := authorize(ctx, conn, a.taskID, prompt.MessageID, prompt.Message)
			if err != nil {
				return err
			}
			if !allowed {
				return errAgentPromptNotReady
			}
			return nil
		}
		prompt.agentQueue = true
		_, err = a.submitPromptAndEnqueue(ctx, prompt, delivery, "", nil, false, false, nowSeconds, nowMillis, publish, nil, check)
	}
	if !committed && errors.Is(err, errAgentPromptNotReady) {
		return false, nil
	}
	if !committed && (errors.Is(err, ErrAgentQueueRetry) || errors.Is(err, ErrSessionWriteConflict)) {
		return false, ErrAgentQueueRetry
	}
	return committed, err
}

// validateAgentQueueSubmission prevents a stale or out-of-order drainer from
// removing a queue entry without recording that exact message and sender.
// The caller uses the same snapshot for the ensuing compare-and-swap write.
func validateAgentQueueSubmission(prompt SubmittedPrompt, queue, turns []map[string]json.RawMessage, active string) error {
	invalid := errors.New("agent queued prompt is no longer ready to send")
	if active != "" {
		return errAgentPromptNotReady
	}
	if prompt.Hidden || prompt.Presentation != nil || len(prompt.Attachments) != 0 || len(prompt.ReportTrigger) != 0 || len(prompt.ReferenceContext) != 0 {
		return invalid
	}
	if len(turns) > 0 && jsonString(turns[len(turns)-1]["status"]) == "interrupted" && jsonString(turns[len(turns)-1]["interruption"]) == "you" {
		return errAgentPromptNotReady
	}
	var first map[string]any
	duplicates := 0
	for _, entry := range queue {
		raw, err := json.Marshal(entry)
		if err != nil {
			return invalid
		}
		decoded, ok := decodeQueuedMessage(raw)
		if !ok {
			return invalid
		}
		if decoded["id"] == prompt.MessageID {
			duplicates++
		}
		if first == nil && decoded["source"] != nil {
			first = decoded
		}
	}
	if duplicates != 1 || first == nil || first["id"] != prompt.MessageID || first["content"] != prompt.Message {
		return ErrAgentQueueRetry
	}
	// Other queued variants require their own projection and transport logic.
	for _, field := range []string{"configuration", "display_content", "attachments", "atoms", "hidden", "report_trigger", "outcome_reminder", "durable"} {
		if _, exists := first[field]; exists {
			return invalid
		}
	}
	source, ok := first["source"].(map[string]any)
	if !ok {
		return invalid
	}
	agent, ok := source["agent"].(map[string]any)
	if !ok {
		return invalid
	}
	sender := agent["sentBy"]
	if prompt.SentByTask == nil {
		if sender != nil {
			return ErrAgentQueueRetry
		}
	} else if sender != *prompt.SentByTask {
		return ErrAgentQueueRetry
	}
	return nil
}
