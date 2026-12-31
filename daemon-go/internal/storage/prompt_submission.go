package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"math"
	"strings"
	"unicode"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SubmittedPrompt is a transcript submission, not authorization to contact a
// provider. Callers must serialize task lifecycle operations and implement the
// runtime's durable command identity and cancellation gate before dispatch.
type SubmittedPrompt struct {
	counselInstruction              bool // human-approved delivery can supersede a prior stop
	Message, TurnID, MessageID      string
	SentByTask                      *string
	Hidden                          bool
	ReportTrigger, ReferenceContext json.RawMessage
	Attachments                     []json.RawMessage
	Presentation                    *PromptPresentation
	counselResume                   bool // authorized private approval resume, never an employee report
	yieldToUser                     bool // Boss notifications wait for all human follow-ups
	planningSeed                    bool // the creator already committed this first turn
	agentQueue                      bool // internal drain of the oldest daemon-owned agent entry
}

type PromptPresentation struct {
	DisplayContent   *string
	Atoms            []json.RawMessage
	FromDurableQueue bool
}

// RecordPromptSubmitted records the submission before a caller publishes it.
// A durable queued prompt is removed in the same transaction as its transcript
// row. This method does not publish an event or dispatch to a provider.
func (s *LiveSessions) RecordPromptSubmitted(ctx context.Context, taskID string, prompt SubmittedPrompt, nowSeconds, nowMillis uint64) error {
	snapshot, columns, err := s.BeginSessionUpdate(ctx, taskID)
	if err != nil {
		return err
	}
	updated, candidate, err := projectPromptSubmission(columns, snapshot, prompt, nowSeconds, nowMillis)
	if err != nil {
		return err
	}
	return s.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: updated}})
}

func projectPromptSubmission(columns SessionColumns, session map[string]json.RawMessage, p SubmittedPrompt, now, millis uint64) (SessionColumns, map[string]json.RawMessage, error) {
	columns = cloneColumns(columns)
	candidate := cloneSession(session)
	fail := func(message string) (SessionColumns, map[string]json.RawMessage, error) {
		return columns, nil, errors.New(message)
	}
	if !sessionDetailLoaded(candidate) || columns.ArchivedAt != nil {
		return fail("prompt requires a loaded, unarchived task")
	}
	turnID, err := wireuuid.Normalize(p.TurnID)
	if err != nil {
		return fail("invalid prompt turn identity")
	}
	messageID, err := wireuuid.Normalize(p.MessageID)
	if err != nil {
		return fail("invalid prompt message identity")
	}
	var sender any
	if p.SentByTask != nil {
		id, e := wireuuid.Normalize(*p.SentByTask)
		if e != nil {
			return fail("invalid prompt sender")
		}
		sender = id
	}
	var report map[string]any
	if len(p.ReportTrigger) != 0 && !bytes.Equal(bytes.TrimSpace(p.ReportTrigger), []byte("null")) {
		var ok bool
		report, ok = decodeReportTrigger(p.ReportTrigger)
		if !ok {
			return fail("invalid prompt report trigger")
		}
	}
	var reference any
	if len(p.ReferenceContext) != 0 && !bytes.Equal(bytes.TrimSpace(p.ReferenceContext), []byte("null")) {
		var ok bool
		reference, ok = decodeReferenceContext(p.ReferenceContext)
		if !ok {
			return fail("invalid prompt reference context")
		}
	}
	attachments := make([]map[string]any, 0, len(p.Attachments))
	for _, raw := range p.Attachments {
		item, ok := decodeAttachment(raw)
		if !ok {
			return fail("invalid prompt attachment")
		}
		attachments = append(attachments, item)
	}
	var atomsRaw []json.RawMessage
	if p.Presentation != nil {
		atomsRaw = p.Presentation.Atoms
	}
	atoms := make([]map[string]any, 0, len(atomsRaw))
	for _, raw := range atomsRaw {
		item, ok := decodeAtom(raw)
		if !ok {
			return fail("invalid prompt atom")
		}
		atoms = append(atoms, item)
	}
	var turns, messages, queue []map[string]json.RawMessage
	if json.Unmarshal(candidate["turns"], &turns) != nil || json.Unmarshal(candidate["messages"], &messages) != nil {
		return fail("invalid task transcript")
	}
	if raw := candidate["queued_messages"]; len(raw) != 0 && json.Unmarshal(raw, &queue) != nil {
		return fail("invalid prompt queue")
	}
	active := ""
	if len(turns) > 0 && jsonString(turns[len(turns)-1]["status"]) == "running" {
		active = jsonString(turns[len(turns)-1]["id"])
	}
	if p.agentQueue {
		if err := validateAgentQueueSubmission(p, queue, turns, active); err != nil {
			return columns, nil, err
		}
	}
	foundDurable := false
	remaining := make([]map[string]json.RawMessage, 0, len(queue))
	for _, q := range queue {
		if jsonString(q["id"]) == messageID {
			var durable bool
			_ = json.Unmarshal(q["durable"], &durable)
			foundDurable = foundDurable || durable
			continue
		}
		remaining = append(remaining, q)
	}
	if p.Presentation != nil && p.Presentation.FromDurableQueue && (!foundDurable || active != "") {
		return fail("saved follow-up is no longer ready to send")
	}
	candidate["queued_messages"], _ = json.Marshal(remaining)
	hasPrompt := false
	for _, m := range messages {
		if active != "" && jsonString(m["turn_id"]) == active && jsonString(m["role"]) == "user" {
			hasPrompt = true
		}
	}
	appendPrompt := !hasPrompt
	if hasPrompt && report != nil {
		appendPrompt = true
		for _, m := range messages {
			var held map[string]any
			_ = json.Unmarshal(m["report_trigger"], &held)
			if jsonString(m["id"]) == messageID || (held != nil && held["eventId"] == report["eventId"]) {
				appendPrompt = false
				break
			}
		}
	}
	if appendPrompt {
		if active == "" {
			for _, turn := range turns {
				if jsonString(turn["id"]) == turnID {
					return fail("duplicate prompt turn identity")
				}
			}
			if !p.Hidden && len(messages) <= 1 && columns.Title == "New task" && columns.AutoTitle == nil {
				title := promptTitle(p.Message)
				if title != "" {
					columns.AutoTitle = &title
					candidate["auto_title"], _ = json.Marshal(title)
					candidate["auto_title_is_prompt"] = json.RawMessage("true")
				}
			}
			turns = append(turns, newProductTurn(turnID, len(turns)+1, now))
			active = turnID
			columns.Status = "connecting"
			candidate["status"], _ = json.Marshal(columns.Status)
			columns.LastReplyAt = clonePtr(&now)
			candidate["last_reply_at"], _ = json.Marshal(now)
			activity := map[string]any{"at": millis, "landed": false}
			if raw := candidate["work_activity"]; len(raw) > 0 && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
				var prior struct {
					At           uint64 `json:"at"`
					LandConflict string `json:"land_conflict"`
				}
				if json.Unmarshal(raw, &prior) != nil {
					return fail("invalid work activity")
				}
				next := prior.At
				if next < math.MaxUint64 {
					next++
				}
				if next > millis {
					activity["at"] = next
				}
				if prior.LandConflict == "pending" {
					activity["land_conflict"] = "resolving"
				}
			}
			candidate["work_activity"], _ = json.Marshal(activity)
			value := string(candidate["work_activity"])
			columns.WorkActivity = &value
		} else if report != nil {
			report["boundary"] = "steer"
		}
		for _, m := range messages {
			if jsonString(m["id"]) == messageID {
				return fail("duplicate prompt message identity")
			}
		}
		message := map[string]any{"id": messageID, "turn_id": active, "role": "user", "content": p.Message, "created_at": now, "streaming": false}
		if sender != nil {
			message["sent_by_task"] = sender
		}
		if p.Hidden {
			message["hidden"] = true
		}
		if report != nil {
			message["report_trigger"] = report
		}
		if reference != nil {
			message["reference_context"] = reference
		}
		if strings.HasPrefix(p.Message, "<goddard-provider-context>\n") {
			if _, tail, ok := strings.Cut(strings.TrimPrefix(p.Message, "<goddard-provider-context>\n"), "\n</goddard-provider-context>\n\n"); ok {
				message["display_content"] = tail
			}
		}
		if p.Presentation != nil {
			if p.Presentation.DisplayContent == nil {
				delete(message, "display_content")
			} else {
				message["display_content"] = *p.Presentation.DisplayContent
			}
		}
		if len(atoms) > 0 {
			message["atoms"] = atoms
		}
		if len(attachments) > 0 {
			message["attachments"] = attachments
			body := promptAttachmentBody(p.Message, attachments)
			if _, exists := message["display_content"]; !exists && body != p.Message {
				message["display_content"] = body
			}
		}
		encoded, _ := json.Marshal(message)
		var item map[string]json.RawMessage
		_ = json.Unmarshal(encoded, &item)
		messages = append(messages, item)
		if !p.Hidden {
			columns.LastReplyAt = clonePtr(&now)
			candidate["last_reply_at"], _ = json.Marshal(now)
		}
	}
	// Rust applies presentation and attachment updates to an existing matching
	// message even when adoption suppressed the submission as an echo.
	if !appendPrompt {
		for _, message := range messages {
			if jsonString(message["id"]) != messageID {
				continue
			}
			if reference == nil {
				delete(message, "reference_context")
			} else {
				message["reference_context"], _ = json.Marshal(reference)
			}
			if p.Presentation != nil {
				if p.Presentation.DisplayContent == nil {
					delete(message, "display_content")
				} else {
					message["display_content"], _ = json.Marshal(*p.Presentation.DisplayContent)
				}
				if len(atoms) == 0 {
					delete(message, "atoms")
				} else {
					message["atoms"], _ = json.Marshal(atoms)
				}
			}
			if len(attachments) > 0 {
				message["attachments"], _ = json.Marshal(attachments)
				body := promptAttachmentBody(p.Message, attachments)
				if len(message["display_content"]) == 0 && body != p.Message {
					message["display_content"], _ = json.Marshal(body)
				}
			}
			break
		}
	}
	candidate["turns"], _ = json.Marshal(turns)
	candidate["messages"], _ = json.Marshal(messages)
	columns.UpdatedAt = now
	candidate["updated_at"], _ = json.Marshal(now)
	return columns, candidate, nil
}

func newProductTurn(turnID string, count int, now uint64) sessionFields {
	encoded, _ := json.Marshal(map[string]any{"id": turnID, "turn_count": count, "status": "running", "provider_turn_started": false, "started_at": now, "completed_at": nil, "checkpoint": nil})
	var turn map[string]json.RawMessage
	_ = json.Unmarshal(encoded, &turn)
	return turn
}

func promptTitle(input string) string {
	cleaned := stripInjectedPromptBlocks(input)
	words := strings.Fields(cleaned)
	if len(words) > 7 {
		words = words[:7]
	}
	title := strings.Join(words, " ")
	runes := []rune(title)
	if len(runes) > 54 {
		title = string(runes[:53]) + "…"
	}
	return title
}

func stripInjectedPromptBlocks(input string) string {
	cleaned := input
	for {
		before := len(cleaned)
		for _, tag := range []string{"project-map", "project-memory", "goddard-agent", "boss-persona", "goddard-counsel", "goddard-counsel-recent-sessions"} {
			open, close := "<"+tag+">", "</"+tag+">"
			for {
				start := strings.Index(cleaned, open)
				if start < 0 {
					break
				}
				end := strings.Index(cleaned[start:], close)
				if end < 0 {
					if strings.TrimSpace(cleaned[:start]) == "" {
						cleaned = cleaned[:start]
					}
					break
				}
				cleaned = cleaned[:start] + cleaned[start+end+len(close):]
			}
		}
		if len(cleaned) == before {
			break
		}
	}
	return strings.TrimSpace(cleaned)
}

func promptAttachmentBody(body string, attachments []map[string]any) string {
	for i := len(attachments) - 1; i >= 0; i-- {
		prefix, ok := strings.CutSuffix(body, "@"+attachments[i]["mention"].(string))
		if !ok {
			break
		}
		if prefix != "" {
			runes := []rune(prefix)
			if !unicode.IsSpace(runes[len(runes)-1]) {
				break
			}
		}
		body = strings.TrimRightFunc(prefix, unicode.IsSpace)
	}
	return body
}

// AdoptPlanningSeed records the initial visible turn before provider startup.
// A launch failure leaves a normal transcript that the client can retry.
func AdoptPlanningSeed(cols SessionColumns, row sessionFields, seed SubmittedPrompt, now uint64) (SessionColumns, sessionFields, error) {
	if !cols.BossManaged || cols.Planning == nil || cols.Status != "idle" || sessionStarted(row) {
		return cols, nil, errors.New("planning seed requires a new managed task")
	}
	return projectPromptSubmission(cols, row, seed, now, now*1000)
}

func matchesPlanningSeed(cols SessionColumns, row sessionFields, p SubmittedPrompt) bool {
	if !cols.BossManaged || cols.Planning == nil || cols.Status != "connecting" {
		return false
	}
	var messages, turns []sessionFields
	if json.Unmarshal(row["messages"], &messages) != nil || len(messages) != 1 || json.Unmarshal(row["turns"], &turns) != nil || len(turns) != 1 {
		return false
	}
	m, t := messages[0], turns[0]
	sender := ""
	if p.SentByTask != nil {
		sender = *p.SentByTask
	}
	return jsonString(t["id"]) == p.TurnID && jsonString(t["status"]) == "running" && !metadataBool(t, "provider_turn_started") &&
		jsonString(m["id"]) == p.MessageID && jsonString(m["turn_id"]) == p.TurnID && jsonString(m["role"]) == "user" &&
		!metadataBool(m, "hidden") && jsonString(m["content"]) == p.Message && jsonString(m["sent_by_task"]) == sender
}
