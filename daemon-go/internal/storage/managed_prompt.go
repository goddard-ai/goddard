package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SubmitPromptAndNotify persists the product prompt, invokes notify while the
// lifecycle gate is held, and then sends the provider delivery. The callback
// is the daemon's ordered promptSubmitted event publication boundary. The
// prompt and its delivery intent commit in the same SQLite transaction.
func (a *ManagedStableAttachment) SubmitPromptAndNotify(ctx context.Context, prompt SubmittedPrompt, delivery StableSubmission, runtimeMode string, nowSeconds, nowMillis uint64, notify func()) (runtimeipc.CommandReceipt, error) {
	var empty runtimeipc.CommandReceipt
	if notify == nil {
		return empty, errors.New("prompt notification is unavailable")
	}
	productTurn, err := wireuuid.Normalize(prompt.TurnID)
	if err != nil {
		return empty, err
	}
	message, err := wireuuid.Normalize(prompt.MessageID)
	if err != nil {
		return empty, err
	}
	deliveryTurn, err := wireuuid.Normalize(delivery.ProductTurnID)
	if err != nil {
		return empty, err
	}
	deliveryMessage, err := wireuuid.Normalize(delivery.MessageID)
	if err != nil {
		return empty, err
	}
	if productTurn != deliveryTurn || message != deliveryMessage {
		return empty, errors.New("prompt and delivery identities differ")
	}
	delivery.ProductTurnID, delivery.MessageID = deliveryTurn, deliveryMessage
	// Normalize the exact payload before it is persisted as recovery evidence.
	for _, id := range []*string{&delivery.DeliveryID, &delivery.RuntimeTurnID, &delivery.PermitCommandID, &delivery.SubmitCommandID} {
		*id, err = wireuuid.Normalize(*id)
		if err != nil {
			return empty, err
		}
	}
	if delivery.PermitCommandID == delivery.SubmitCommandID {
		return empty, errors.New("runtime command identities must differ")
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil || a.owner == nil {
		return empty, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return empty, errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	if attachment.stopped || attachment.gate.terminated {
		attachment.mu.Unlock()
		return empty, errors.New("stable runtime attachment is stopped")
	}
	row := attachment.row
	attachment.mu.Unlock()
	live := attachment.live
	snapshot, columns, err := live.BeginSessionUpdate(ctx, a.taskID)
	if err != nil {
		return empty, err
	}
	if runtimeMode != "" && runtimeMode != jsonString(snapshot["runtime_mode"]) {
		return empty, errors.New("runtime permission mode changed")
	}
	if metadataBool(snapshot, "boss_managed") {
		return empty, errors.New("Boss prompt coordination is not yet supported")
	}
	// Refuse a suppressed echo before emitting an event or sending input. The
	// full active-turn/agent queue path has additional coordination to port.
	updated, candidate, err := projectPromptSubmission(columns, snapshot, prompt, nowSeconds, nowMillis)
	if err != nil {
		return empty, err
	}
	var messages []map[string]json.RawMessage
	if json.Unmarshal(candidate["messages"], &messages) != nil {
		return empty, errors.New("invalid submitted prompt")
	}
	found := false
	for _, item := range messages {
		if jsonString(item["id"]) == message && jsonString(item["turn_id"]) == productTurn && jsonString(item["role"]) == "user" {
			found = true
			break
		}
	}
	if !found {
		return empty, errors.New("prompt could not be assigned to the requested turn")
	}
	change := LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: updated}
	err = live.applySessionChanges(ctx, []LiveSessionChange{change}, nil, func(ctx context.Context, conn *sql.Conn) error {
		stored, err := LoadStableLink(ctx, conn, a.taskID)
		if err != nil {
			return err
		}
		if stored == nil || *stored != row {
			return errors.New("stable runtime attachment owner changed")
		}
		if err = ensureNoAmbiguousStableIntents(ctx, conn, a.taskID, &row); err != nil {
			return err
		}
		return insertStableSubmissionIntent(ctx, conn, row, delivery)
	})
	if err != nil {
		return empty, err
	}
	notify()
	return a.submitSavedPromptLocked(ctx, delivery, true)
}
