package storage

import (
	"bytes"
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
	return a.drainQueue(ctx, nowSeconds, nowMillis, newID, notify, nil, nil, nil, nil)
}

// ComposerAuthority verifies that a persisted employee prompt receipt still matches the
// active employee and the exact queued message inside the submission transaction.
type ComposerAuthority func(context.Context, *sql.Conn, string, string, string, *string) (bool, error)

func (a *ManagedStableAttachment) DrainComposerQueueOnce(ctx context.Context, nowSeconds, nowMillis uint64, newID func() (string, error), notify func(SubmittedPrompt), authorize ComposerAuthority) (bool, error) {
	if authorize == nil {
		return false, errors.New("employee prompt authority is unavailable")
	}
	return a.drainQueue(ctx, nowSeconds, nowMillis, newID, notify, authorize, nil, nil, nil)
}

// ReportAuthority checks the managed recipient under the same transaction
// as the transcript and submission intent. The lease pins rotation state.
type ReportAuthority func(ctx context.Context, task string, prompt SubmittedPrompt) (*ReportAuthorization, func(), error)

type ReportAuthorization struct {
	Check func(context.Context, *sql.Conn) error
	Steer ComposerSteerReceipt
}

// An earlier provider attempt owns the mirrored queue entry until replay.
var ErrReportSteerPending = errors.New("employee report is awaiting steer confirmation")

type CounselQueueAuthority func(context.Context, *sql.Conn, string, SubmittedPrompt) (bool, error)

// BossQueueContext captures provider-only instructions and a revision check
// that runs in the transaction consuming the queue entry.
type BossQueueContext func(context.Context, string) (string, func(context.Context, *sql.Conn) error, error)

func (a *ManagedStableAttachment) DrainBossQueueOnce(ctx context.Context, nowSeconds, nowMillis uint64, newID func() (string, error), notify func(SubmittedPrompt), composer ComposerAuthority, report ReportAuthority, contextualize BossQueueContext, counsel CounselQueueAuthority) (bool, error) {
	if report == nil {
		return false, errors.New("Boss report authority is unavailable")
	}
	return a.drainQueue(ctx, nowSeconds, nowMillis, newID, notify, composer, report, contextualize, counsel)
}

func (a *ManagedStableAttachment) drainQueue(ctx context.Context, nowSeconds, nowMillis uint64, newID func() (string, error), notify func(SubmittedPrompt), authorize ComposerAuthority, report ReportAuthority, contextualize BossQueueContext, counsel CounselQueueAuthority) (bool, error) {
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
	var reportKind string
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
		if counsel != nil && value["report_trigger"] == nil && value["hidden"] == true && prompt.SentByTask == nil {
			prompt.Hidden = true
			prompt.counselResume = true
		}
		if report != nil && value["report_trigger"] != nil {
			trigger, _ := value["report_trigger"].(map[string]any)
			reportKind, _ = trigger["kind"].(string)
			prompt.Hidden, _ = value["hidden"].(bool)
			prompt.ReportTrigger, err = json.Marshal(value["report_trigger"])
			if err != nil {
				return false, err
			}
		}
		break
	}
	if prompt.MessageID == "" {
		return false, nil
	}
	// Ordinary managed input needs a receipt bound to its sender. The report path
	// must never authorize unrelated agent messages on a managed task.
	counselMessage := counsel != nil && authorize == nil && len(prompt.ReportTrigger) == 0 && (prompt.counselResume || prompt.SentByTask != nil)
	if len(prompt.ReportTrigger) == 0 && report != nil && authorize == nil && !counselMessage {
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
	var check func(context.Context, *sql.Conn) error
	if len(prompt.ReportTrigger) > 0 {
		var release func()
		var permission *ReportAuthorization
		permission, release, err = report(ctx, a.taskID, prompt)
		if err != nil {
			return false, err
		}
		if release != nil {
			defer release()
		}
		if permission == nil || permission.Check == nil {
			return false, errors.New("Boss report authority is unavailable")
		}
		if prompt.SentByTask == nil {
			return false, errors.New("employee report has no sender")
		}
		prompt.yieldToUser = authorize == nil && !metadataPresent(snapshot, "planning") && reportKind != "planFinalized"
		if authorize != nil && permission.Steer != nil && oneOf(reportKind, "blocker", "interrupted", "planFinalized") {
			handled, err := a.submitUserSteer(ctx, prompt, permission.Steer)
			if errors.Is(err, ErrReportSteerPending) {
				return false, nil
			}
			if errors.Is(err, ErrSessionWriteConflict) {
				return false, ErrAgentQueueRetry
			}
			if handled || err != nil {
				return false, err
			}
		}
		authorizeReport := permission.Check
		check = func(ctx context.Context, conn *sql.Conn) error {
			if err := authorizeReport(ctx, conn); err != nil {
				return err
			}
			settled, err := ReportSenderSettled(ctx, conn, *prompt.SentByTask, reportKind)
			if err != nil {
				return err
			}
			if !settled {
				return ErrAgentQueueRetry
			}
			return nil
		}
	} else if counselMessage {
		prompt.counselInstruction = prompt.SentByTask != nil
		check = func(ctx context.Context, conn *sql.Conn) error {
			ok, err := counsel(ctx, conn, a.taskID, prompt)
			if err != nil {
				return err
			}
			if !ok {
				return errAgentPromptNotReady
			}
			return nil
		}
	} else if authorize != nil {
		check = func(ctx context.Context, conn *sql.Conn) error {
			allowed, err := authorize(ctx, conn, a.taskID, prompt.MessageID, prompt.Message, prompt.SentByTask)
			if err != nil {
				return err
			}
			if !allowed {
				return errAgentPromptNotReady
			}
			return nil
		}
	}
	if check == nil {
		_, err = a.submitAgentQueuedPrompt(ctx, prompt, delivery, "", nowSeconds, nowMillis, publish)
	} else {
		if contextualize != nil {
			prefix, validate, e := contextualize(ctx, a.taskID)
			if e != nil {
				return false, e
			}
			delivery.Input = prefix
			original := check
			check = func(ctx context.Context, conn *sql.Conn) error {
				if err := original(ctx, conn); err != nil {
					return err
				}
				return validate(ctx, conn)
			}
		}
		prompt.agentQueue = true
		_, err = a.submitPromptAndEnqueue(ctx, prompt, delivery, "", nil, false, false, nowSeconds, nowMillis, publish, nil, check)
	}
	if !committed && (errors.Is(err, errAgentPromptNotReady) || errors.Is(err, ErrReportSteerPending)) {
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
	if prompt.Presentation != nil || len(prompt.Attachments) != 0 || len(prompt.ReferenceContext) != 0 {
		return invalid
	}
	if !prompt.counselInstruction && len(turns) > 0 && jsonString(turns[len(turns)-1]["status"]) == "interrupted" && jsonString(turns[len(turns)-1]["interruption"]) == "you" {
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
		if prompt.yieldToUser && decoded["source"] == nil {
			// Removing a follow-up need not produce a runtime event.
			return ErrAgentQueueRetry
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
	for _, field := range []string{"configuration", "display_content", "attachments", "atoms", "outcome_reminder", "durable"} {
		if _, exists := first[field]; exists {
			return invalid
		}
	}
	if prompt.counselResume {
		if !prompt.Hidden || prompt.SentByTask != nil || first["hidden"] != true || first["report_trigger"] != nil || len(prompt.ReportTrigger) != 0 {
			return invalid
		}
	} else if prompt.Hidden || len(prompt.ReportTrigger) != 0 || first["hidden"] != nil || first["report_trigger"] != nil {
		trigger, ok := first["report_trigger"].(map[string]any)
		if !ok || !prompt.Hidden || first["hidden"] != true || prompt.SentByTask == nil || trigger["employee"] != *prompt.SentByTask || trigger["eventId"] != prompt.MessageID || trigger["boundary"] != "opening" {
			return invalid
		}
		raw, err := json.Marshal(trigger)
		if err != nil || !bytes.Equal(raw, prompt.ReportTrigger) {
			return ErrAgentQueueRetry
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
