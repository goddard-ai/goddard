package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SubmitPromptAndNotify persists the product prompt, invokes notify while the
// lifecycle gate is held, and then sends the provider delivery. The callback
// is the daemon's ordered promptSubmitted event publication boundary. The
// prompt and its delivery intent commit in the same SQLite transaction.
// A locallyHeld disposition reports a durable local queue, not a host receipt.
func (a *ManagedStableAttachment) SubmitPromptAndNotify(ctx context.Context, prompt SubmittedPrompt, delivery StableSubmission, runtimeMode string, nowSeconds, nowMillis uint64, notify func()) (runtimeipc.CommandReceipt, error) {
	return a.SubmitPromptAndEnqueue(ctx, prompt, delivery, runtimeMode, nil, nowSeconds, nowMillis, notify, nil)
}

// SubmitPromptAndEnqueue lets the transport serialize only a nonblocking
// enqueue against Stop. The gate must invoke the enqueue synchronously at most
// once. A nil gate executes immediately. This entry point only accepts the
// saved configuration; changed settings use the configured prompt path.
func (a *ManagedStableAttachment) SubmitPromptAndEnqueue(ctx context.Context, prompt SubmittedPrompt, delivery StableSubmission, runtimeMode string, configuration json.RawMessage, nowSeconds, nowMillis uint64, notify func(), gate func(func()) error) (runtimeipc.CommandReceipt, error) {
	return a.submitPromptAndEnqueue(ctx, prompt, delivery, runtimeMode, configuration, false, false, nowSeconds, nowMillis, notify, gate, nil)
}

// SubmitConfiguredPromptAndEnqueue is used only after the same owner has
// confirmed the prompt's settings while the runtime route remains fenced.
func (a *ManagedStableAttachment) SubmitConfiguredPromptAndEnqueue(ctx context.Context, prompt SubmittedPrompt, delivery StableSubmission, runtimeMode string, configuration json.RawMessage, stopped bool, nowSeconds, nowMillis uint64, notify func(), gate func(func()) error) (runtimeipc.CommandReceipt, error) {
	return a.submitPromptAndEnqueue(ctx, prompt, delivery, runtimeMode, configuration, true, stopped, nowSeconds, nowMillis, notify, gate, nil)
}

// submitAgentQueuedPrompt atomically moves the oldest eligible agent queue
// entry into the transcript and durable delivery intent before dispatch. Its
// caller publishes the matching prompt and queue events in notify. Provider
// input is derived from the current sender state. It does not schedule drains.
func (a *ManagedStableAttachment) submitAgentQueuedPrompt(ctx context.Context, prompt SubmittedPrompt, delivery StableSubmission, runtimeMode string, nowSeconds, nowMillis uint64, notify func()) (runtimeipc.CommandReceipt, error) {
	prompt.agentQueue = true
	return a.submitPromptAndEnqueue(ctx, prompt, delivery, runtimeMode, nil, false, false, nowSeconds, nowMillis, notify, nil, nil)
}

// SubmitBossChatPrompt records a human prompt under active coordinator authority.
func (a *ManagedStableAttachment) SubmitBossChatPrompt(ctx context.Context, prompt SubmittedPrompt, delivery StableSubmission, runtimeMode string, configuration json.RawMessage, prepared, stopped bool, nowSeconds, nowMillis uint64, notify func(), gate func(func()) error, authorize func(context.Context, *sql.Conn) error) (runtimeipc.CommandReceipt, error) {
	if authorize == nil || prompt.SentByTask != nil || delivery.BossDispatch != nil {
		return runtimeipc.CommandReceipt{}, errors.New("Boss chat prompt authority is unavailable")
	}
	return a.submitPromptAndEnqueue(ctx, prompt, delivery, runtimeMode, configuration, prepared, stopped, nowSeconds, nowMillis, notify, gate, authorize)
}

// SubmitBossDispatchPrompt records and delivers a daemon-owned employee
// dispatch. authorize must validate the current ticket and launch authority
// using the supplied transaction. The caller holds the Boss and employee
// lifecycle gates until it reconciles or confirms provider acceptance.
func (a *ManagedStableAttachment) SubmitBossDispatchPrompt(ctx context.Context, prompt SubmittedPrompt, delivery StableSubmission, nowSeconds, nowMillis uint64, notify func(), authorize func(context.Context, *sql.Conn) error) (runtimeipc.CommandReceipt, error) {
	if authorize == nil || prompt.SentByTask == nil || delivery.BossDispatch == nil {
		return runtimeipc.CommandReceipt{}, errors.New("Boss dispatch prompt authority is unavailable")
	}
	return a.submitPromptAndEnqueue(ctx, prompt, delivery, "", nil, false, false, nowSeconds, nowMillis, notify, nil, authorize)
}

func (a *ManagedStableAttachment) submitPromptAndEnqueue(ctx context.Context, prompt SubmittedPrompt, delivery StableSubmission, runtimeMode string, configuration json.RawMessage, prepared, stopped bool, nowSeconds, nowMillis uint64, notify func(), gate func(func()) error, bossAuthorize func(context.Context, *sql.Conn) error) (runtimeipc.CommandReceipt, error) {
	var empty runtimeipc.CommandReceipt
	if delivery.BossDispatch != nil && bossAuthorize == nil {
		return empty, errors.New("Boss dispatch submission identity is unavailable")
	}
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
	userStopped := a.manager.agentUserStops[a.taskID]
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
	// A held submission needs fresh coordinator authority when it is released.
	// Until that path is wired, wait for the cancellation gate before recording.
	if bossAuthorize != nil && !prompt.agentQueue && delivery.BossDispatch == nil && !stopped &&
		(len(attachment.gate.inherited) != 0 || len(attachment.gate.cancelling) != 0) {
		attachment.mu.Unlock()
		return empty, errors.New("Boss chat is still stopping its previous turn")
	}
	busy := attachment.needsAck || attachment.gate.active != "" || len(attachment.gate.inherited) != 0 || len(attachment.gate.cancelling) != 0 || attachment.gate.releasePending || a.localHold || a.switchStopConfirmed
	if delivery.Compact && (bossAuthorize != nil || prompt.agentQueue || busy) {
		attachment.mu.Unlock()
		return empty, errors.New("compaction requires an compatible idle runtime")
	}
	if (prompt.agentQueue || prompt.planningSeed) && (userStopped || busy) {
		attachment.mu.Unlock()
		return empty, errAgentPromptNotReady
	}
	row := attachment.row
	attachment.mu.Unlock()
	if !prompt.agentQueue && !delivery.Compact && !stopped {
		a.manager.mu.Lock()
		delete(a.manager.agentUserStops, a.taskID)
		a.manager.mu.Unlock()
	}
	live := attachment.live
	snapshot, columns, err := live.BeginSessionUpdate(ctx, a.taskID)
	if err != nil {
		return empty, err
	}
	if runtimeMode != "" && runtimeMode != jsonString(snapshot["runtime_mode"]) {
		return empty, errors.New("runtime permission mode changed")
	}
	if len(configuration) > 0 {
		if err = matchStablePromptConfiguration(snapshot, configuration, prepared); err != nil {
			return empty, err
		}
	}
	delivery.RuntimeMode = jsonString(snapshot["runtime_mode"])
	if bossAuthorize == nil && metadataBool(snapshot, "boss_managed") {
		return empty, errors.New("Boss prompt coordination is not yet supported")
	}
	if bossAuthorize != nil && (!columns.BossManaged || columns.ArchivedAt != nil || metadataBool(snapshot, "incognito")) {
		return empty, errors.New("Boss dispatch requires an active persistent managed session")
	}
	if prompt.planningSeed && !matchesPlanningSeed(columns, snapshot, prompt) {
		return empty, errors.New("planning seed changed before submission")
	}
	var senderEvidence *agentPromptSenderEvidence
	if prompt.agentQueue {
		prefix := delivery.Input
		delivery.Input = prefix + prompt.Message
		if prompt.SentByTask != nil && *prompt.SentByTask != a.taskID {
			evidence := live.agentPromptSender(*prompt.SentByTask)
			senderEvidence = &evidence
			delivery.Input = prefix + agentPromptEnvelope(a.taskID, evidence, prompt.Message)
		}
	}
	var updated SessionColumns
	var candidate sessionFields
	if delivery.Compact {
		input, ok := a.compactInput(snapshot)
		if !ok || columns.ArchivedAt != nil || delivery.Input != "" {
			return empty, errors.New("compaction requires a supported live session")
		}
		delivery.Input = input
		// Compaction is a provider turn without a user message. Only the
		// durable command intent and provider activity belong in its history.
		var turns []sessionFields
		if json.Unmarshal(snapshot["turns"], &turns) != nil || (len(turns) > 0 && jsonString(turns[len(turns)-1]["status"]) == "running") {
			return empty, errors.New("compaction requires an idle transcript")
		}
		for _, turn := range turns {
			if jsonString(turn["id"]) == productTurn {
				return empty, errors.New("duplicate compaction turn")
			}
		}
		updated, candidate = cloneColumns(columns), cloneSession(snapshot)
		updated.Status, updated.UpdatedAt = "connecting", nowSeconds
		candidate["status"], _ = json.Marshal(updated.Status)
		candidate["updated_at"], _ = json.Marshal(nowSeconds)
		turns = append(turns, newProductTurn(productTurn, len(turns)+1, nowSeconds))
		candidate["turns"], _ = json.Marshal(turns)
	} else {
		delivery.Input, err = providerSwitchInput(snapshot, delivery.Input)
		if err != nil {
			return empty, err
		}
		// Refuse a suppressed echo before emitting an event or sending input. The
		// full active-turn/agent queue path has additional coordination to port.
		updated, candidate, err = projectPromptSubmission(columns, snapshot, prompt, nowSeconds, nowMillis)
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
	}
	change := LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: updated, certifyRoute: &row, agentPromptSender: senderEvidence}
	if owner, ok := a.owner.(interface {
		Grant() runtimeipc.ControlGrant
	}); ok {
		change.certifyEpoch = owner.Grant().Epoch
	}
	err = live.applySessionChanges(ctx, []LiveSessionChange{change}, nil, func(ctx context.Context, conn *sql.Conn) error {
		stored, err := LoadStableLink(ctx, conn, a.taskID)
		if err != nil {
			return err
		}
		if stored == nil || *stored != row {
			return errors.New("stable runtime attachment owner changed")
		}
		if bossAuthorize != nil {
			if err = validateBossRuntimeWrite(ctx, conn, bossAuthorize); err != nil {
				return err
			}
		}
		if stopped {
			return nil
		}
		if err = ensureNoAmbiguousStableIntents(ctx, conn, a.taskID, &row); err != nil {
			return err
		}
		if delivery.BossDispatch != nil {
			prior, err := FindBossDispatchSubmission(ctx, conn, a.taskID, *delivery.BossDispatch)
			if err != nil {
				return err
			}
			if prior != nil {
				return errors.New("Boss dispatch already has a recorded submission")
			}
		}
		return insertStableSubmissionIntentPhase(ctx, conn, row, delivery, "prepared")
	})
	if err != nil {
		return empty, err
	}
	notify()
	if stopped {
		return empty, nil
	}
	if gate == nil {
		return a.submitSavedPromptLocked(ctx, delivery, true, true, bossAuthorize != nil)
	}
	type result struct {
		receipt runtimeipc.CommandReceipt
		err     error
	}
	done := make(chan result, 1)
	var enqueueMu sync.Mutex
	accepting, started := true, false
	err = gate(func() {
		enqueueMu.Lock()
		defer enqueueMu.Unlock()
		if !accepting || started {
			return
		}
		started = true
		go func() {
			receipt, err := a.submitSavedPromptLocked(ctx, delivery, true, true, bossAuthorize != nil)
			done <- result{receipt, err}
		}()
	})
	enqueueMu.Lock()
	accepting, didStart := false, started
	enqueueMu.Unlock()
	if !didStart {
		if err != nil {
			return empty, err
		}
		return empty, errors.New("runtime prompt was not enqueued")
	}
	outcome := <-done
	if err != nil {
		return outcome.receipt, errors.Join(err, outcome.err)
	}
	return outcome.receipt, outcome.err
}

func matchStablePromptConfiguration(snapshot map[string]json.RawMessage, raw json.RawMessage, prepared bool) error {
	configuration, ok := decodePromptConfiguration(raw)
	if !ok {
		return errors.New("invalid prompt configuration")
	}
	if configuration["provider"] != jsonString(snapshot["provider"]) {
		return errors.New("prompt provider changed")
	}
	options := configuration["options"].(map[string]any)
	if options["mode"] != jsonString(snapshot["runtime_mode"]) {
		return errors.New("runtime permission mode changed")
	}
	if prepared {
		return nil
	}
	for wire, field := range map[string]string{"model": "model", "reasoningEffort": "reasoning_effort", "serviceTier": "service_tier", "contextWindow": "context_window"} {
		var current any
		if raw := bytes.TrimSpace(snapshot[field]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
			var value string
			if json.Unmarshal(raw, &value) != nil {
				return errors.New("invalid saved prompt configuration")
			}
			current = value
		}
		if options[wire] != current {
			return errors.New("runtime prompt configuration changed")
		}
	}
	return nil
}

// ResumePreparedPrompt republishes a saved prompt event and dispatches its
// exact prepared intent. Prepared means no host command was attempted; once
// dispatch starts, a missing receipt is ambiguous and this method refuses it.
// A repeated event is safe only for clients that deduplicate message identity.
func (a *ManagedStableAttachment) ResumePreparedPrompt(ctx context.Context, commandID string, notify func(SubmittedPrompt)) (runtimeipc.CommandReceipt, error) {
	var empty runtimeipc.CommandReceipt
	command, err := wireuuid.Normalize(commandID)
	if err != nil {
		return empty, err
	}
	if notify == nil {
		return empty, errors.New("prompt notification is unavailable")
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
	if a.localHold {
		return empty, errors.New("locally held prompt awaits runtime settlement")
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
	snapshot, _, err := live.BeginSessionUpdate(ctx, a.taskID)
	if err != nil {
		return empty, err
	}
	live.mu.Lock()
	track := live.updates[a.taskID]
	clean := track != nil && !track.dirty && !track.reserved && !track.cold && !track.missingDetail && !track.ephemeral
	live.mu.Unlock()
	if !clean {
		return empty, ErrSessionWriteConflict
	}
	live.writeMu.Lock()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		live.writeMu.Unlock()
		return empty, err
	}
	stored, err := LoadStableLink(ctx, conn, a.taskID)
	if err == nil && (stored == nil || *stored != row) {
		err = errors.New("stable runtime attachment owner changed")
	}
	var intent *StableSubmissionIntent
	if err == nil {
		intent, err = LoadStableSubmissionIntent(ctx, conn, a.taskID, command)
	}
	if err == nil && (intent == nil || intent.Phase != "prepared" || intent.Receipt != nil || intent.RuntimeInstance != row.RuntimeInstance || intent.RuntimeSessionID != row.RuntimeSessionID || intent.Generation != row.Generation) {
		err = errors.New("prepared runtime submission is unavailable")
	}
	if err == nil {
		err = ensureNoAmbiguousStableIntentsExcept(ctx, conn, a.taskID, &row, command)
	}
	_ = conn.Close()
	live.writeMu.Unlock()
	if err != nil {
		return empty, err
	}
	if intent.Submission.RuntimeMode == "" || intent.Submission.RuntimeMode != jsonString(snapshot["runtime_mode"]) {
		return empty, errors.New("runtime permission mode changed")
	}
	if metadataBool(snapshot, "boss_managed") {
		return empty, errors.New("Boss prompt coordination is not yet supported")
	}
	var turns, messages []map[string]json.RawMessage
	if json.Unmarshal(snapshot["turns"], &turns) != nil || json.Unmarshal(snapshot["messages"], &messages) != nil {
		return empty, errors.New("invalid saved prompt transcript")
	}
	if len(turns) == 0 || jsonString(turns[len(turns)-1]["id"]) != intent.Submission.ProductTurnID || jsonString(turns[len(turns)-1]["status"]) != "running" {
		return empty, errors.New("prepared prompt turn is no longer active")
	}
	if intent.Submission.Compact {
		// The turn has no corresponding user event to republish.
		return a.submitSavedPromptLocked(ctx, intent.Submission, true, true, false)
	}
	var submitted *SubmittedPrompt
	for _, message := range messages {
		if jsonString(message["id"]) != intent.Submission.MessageID || jsonString(message["turn_id"]) != intent.Submission.ProductTurnID || jsonString(message["role"]) != "user" {
			continue
		}
		value := SubmittedPrompt{Message: jsonString(message["content"]), TurnID: intent.Submission.ProductTurnID, MessageID: intent.Submission.MessageID, ReportTrigger: append(json.RawMessage(nil), message["report_trigger"]...), ReferenceContext: append(json.RawMessage(nil), message["reference_context"]...)}
		if raw := message["hidden"]; len(raw) > 0 && json.Unmarshal(raw, &value.Hidden) != nil {
			return empty, errors.New("invalid saved prompt visibility")
		}
		if sender := jsonString(message["sent_by_task"]); sender != "" {
			id, err := wireuuid.Normalize(sender)
			if err != nil {
				return empty, err
			}
			value.SentByTask = &id
		}
		submitted = &value
		break
	}
	if submitted == nil {
		return empty, errors.New("prepared prompt transcript is unavailable")
	}
	notify(*submitted)
	return a.submitSavedPromptLocked(ctx, intent.Submission, true, true, false)
}

func validateBossRuntimeWrite(ctx context.Context, conn *sql.Conn, authorize func(context.Context, *sql.Conn) error) error {
	var synchronous int
	if err := conn.QueryRowContext(ctx, `PRAGMA synchronous`).Scan(&synchronous); err != nil {
		return err
	}
	if synchronous < 2 {
		return errors.New("Boss dispatch requires FULL synchronous durability")
	}
	var before, after, schema, afterSchema int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&before, &schema); err != nil {
		return err
	}
	if err := authorize(ctx, conn); err != nil {
		return err
	}
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&after, &afterSchema); err != nil || before != after || schema != afterSchema {
		return errors.New("Boss dispatch validation changed storage")
	}
	return nil
}

// The two native RPCs use a typed host input. Other transports deliver
// the provider builtin verbatim, without prepending any prompt context.
func (a *ManagedStableAttachment) compactInput(snapshot sessionFields) (string, bool) {
	if a.stream == nil || jsonString(snapshot["environment"]) == "cloud" {
		return "", false
	}
	switch jsonString(snapshot["provider"]) {
	case "codex":
		return "", a.stream.SupportsCapability("codex-compact-v1")
	case "openCode", "openCode2":
		return "", a.stream.SupportsCapability("opencode-compact-v1")
	case "claude", "pi", "ohMyPi", "amp":
		// The desktop also discovers builtins through the provider catalog.
		return "/compact", true
	}
	var commands []struct{ Name string }
	if json.Unmarshal(snapshot["available_commands"], &commands) == nil {
		for _, command := range commands {
			if command.Name == "compact" {
				return "/compact", true
			}
		}
	}
	return "", false
}

// SubmitPlanningSeed certifies the adopted task, sender and first turn before
// committing a runtime intent. The persona only accompanies provider input.
func (a *ManagedStableAttachment) SubmitPlanningSeed(ctx context.Context, prompt SubmittedPrompt, delivery StableSubmission, now, millis uint64, notify func(), authorize func(context.Context, *sql.Conn) error) error {
	if authorize == nil || delivery.BossDispatch != nil {
		return errors.New("planning authority is unavailable")
	}
	prompt.planningSeed = true
	delivery.Input += prompt.Message
	_, err := a.submitPromptAndEnqueue(ctx, prompt, delivery, "", nil, false, false, now, millis, notify, nil, authorize)
	return err
}
