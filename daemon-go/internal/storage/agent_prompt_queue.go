package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// AgentQueuedMessages returns the daemon-owned portion of the current queue.
func (s *LiveSessions) AgentQueuedMessages(task string) ([]json.RawMessage, error) {
	if s == nil {
		return nil, errors.New("agent prompt queue is unavailable")
	}
	snapshot, err := s.Get(task)
	if err != nil {
		return nil, err
	}
	if snapshot == nil || !sessionDetailLoaded(snapshot) {
		return nil, errors.New("agent prompt queue is unavailable")
	}
	return agentQueueEntries(snapshot)
}

func agentQueueEntries(snapshot sessionFields) ([]json.RawMessage, error) {
	items, err := savedQueue(snapshot)
	if err != nil {
		return nil, err
	}
	queue := make([]json.RawMessage, 0, len(items))
	for _, item := range items {
		value, ok := decodeQueuedMessage(item.raw)
		if !ok {
			return nil, errors.New("invalid queued agent prompt")
		}
		if value["source"] != nil {
			queue = append(queue, item.raw)
		}
	}
	return queue, nil
}

// EnqueueAgentPrompt persists a daemon-owned queue entry. The caller must own
// the target delivery gate and supply an authorization check that revalidates
// the sender and ingress identity inside the same transaction as the write.
// This alone does not start a runtime, drain the queue, or report acceptance.
func (s *LiveSessions) EnqueueAgentPrompt(ctx context.Context, task, id, sender, content string, now uint64, authorize func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	return s.enqueueAgentPrompt(ctx, task, id, sender, content, now, authorize, nil, agentSelector{})
}

func (s *LiveSessions) enqueueAgentPrompt(ctx context.Context, task, id, sender, content string, now uint64, authorize func(context.Context, *sql.Conn) error, cert *agentPromptRouteCertification, selector agentSelector) ([]json.RawMessage, error) {
	if s == nil || authorize == nil {
		return nil, errors.New("agent prompt authority is unavailable")
	}
	var err error
	if task, err = wireuuid.Normalize(task); err != nil || task == "00000000-0000-0000-0000-000000000000" {
		return nil, errors.New("invalid prompt target")
	}
	if id, err = wireuuid.Normalize(id); err != nil || id == "00000000-0000-0000-0000-000000000000" {
		return nil, errors.New("invalid queued prompt identity")
	}
	if sender, err = wireuuid.Normalize(sender); err != nil || sender == "00000000-0000-0000-0000-000000000000" {
		return nil, errors.New("invalid prompt sender")
	}
	if strings.TrimSpace(content) == "" {
		return nil, errors.New("agent prompts require a prompt")
	}
	snapshot, columns, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return nil, err
	}
	if !sessionDetailLoaded(snapshot) || columns.ArchivedAt != nil || metadataBool(snapshot, "boss_managed") || metadataBool(snapshot, "incognito") || metadataBool(snapshot, "quarantined") {
		return nil, errors.New("agent prompt target requires reconciliation")
	}
	if selector.thread != "" && !selector.matchesCursor(snapshot["provider_cursor"]) {
		return nil, errAgentPromptIngressUncertain
	}
	candidate, agent, err := appendAgentMessage(snapshot, id, &sender, content, now)
	if err != nil {
		return nil, err
	}
	columns.UpdatedAt = now
	if err = s.applySessionChanges(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: columns, agentQueueOnly: true, agentQueueCert: cert}}, nil, authorize); err != nil {
		return nil, err
	}
	return agent, nil
}

func appendAgentMessage(snapshot map[string]json.RawMessage, id string, sender *string, content string, now uint64) (map[string]json.RawMessage, []json.RawMessage, error) {
	return appendQueuedAgentMessage(snapshot, id, sender, content, now, nil)
}
func appendQueuedAgentMessage(snapshot sessionFields, id string, sender *string, content string, now uint64, trigger json.RawMessage) (sessionFields, []json.RawMessage, error) {
	queue, err := savedQueue(snapshot)
	if err != nil {
		return nil, nil, err
	}
	items := make([]json.RawMessage, 0, len(queue)+1)
	agent := make([]json.RawMessage, 0, len(queue)+1)
	for _, item := range queue {
		if item.id == id {
			return nil, nil, errors.New("queued prompt identity already exists")
		}
		value, ok := decodeQueuedMessage(item.raw)
		if !ok {
			return nil, nil, errors.New("invalid queued message")
		}
		items = append(items, item.raw)
		if _, ok := value["source"]; ok {
			agent = append(agent, item.raw)
		}
	}
	var messages []map[string]json.RawMessage
	if raw := snapshot["messages"]; len(raw) != 0 && (json.Unmarshal(raw, &messages) != nil || messages == nil) {
		return nil, nil, errors.New("invalid messages")
	}
	for _, message := range messages {
		if jsonString(message["id"]) == id {
			return nil, nil, errors.New("queued prompt identity was already delivered")
		}
	}
	fields := map[string]any{"id": id, "content": content, "created_at": now, "source": map[string]any{"agent": map[string]any{"sentBy": sender}}}
	if len(trigger) > 0 {
		report, ok := decodeReportTrigger(trigger)
		if !ok || sender == nil || report["eventId"] != id || report["employee"] != *sender || report["boundary"] != "opening" {
			return nil, nil, errors.New("invalid Boss report")
		}
		fields["hidden"] = true
		fields["report_trigger"] = report
	}
	entry, err := json.Marshal(fields)
	if err != nil {
		return nil, nil, err
	}
	items = append(items, entry)
	agent = append(agent, entry)
	candidate := cloneSession(snapshot)
	candidate["queued_messages"], err = json.Marshal(items)
	if err != nil {
		return nil, nil, err
	}
	candidate["updated_at"], _ = json.Marshal(now)
	return candidate, agent, nil
}

// LocalPromptIdle is a preflight only. Admission separately proves that no
// durable host link exists and checks both task roles in the write transaction.
func (s *LiveSessions) LocalPromptIdle(task string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	row := s.sessions[task]
	return row != nil && metadataString(row, "status") == "idle" &&
		(len(row["archived_at"]) == 0 || string(row["archived_at"]) == "null") &&
		metadataString(row, "friend_peer_id") == "" && !metadataBool(row, "boss_managed") &&
		!metadataBool(row, "incognito") && !metadataBool(row, "quarantined")
}

// HasLocalPrompt prevents a delayed wake from launching a provider for a
// canceled prompt or an unrelated queued message.
func HasLocalPrompt(row map[string]json.RawMessage, source, id string) bool {
	items, err := savedQueue(row)
	if err != nil {
		return false
	}
	for _, item := range items {
		if item.id != id {
			continue
		}
		value, ok := decodeQueuedMessage(item.raw)
		if !ok {
			return false
		}
		origin, _ := value["source"].(map[string]any)
		agent, _ := origin["agent"].(map[string]any)
		return agent != nil && ((source == "" && agent["sentBy"] == nil) || agent["sentBy"] == source)
	}
	return false
}

// readyBossReport only considers the oldest daemon prompt. Never launch for
// a later report behind a held message, a running turn or an explicit Stop.
func readyBossReport(row sessionFields) (string, string) {
	if !metadataBool(row, "boss_managed") || metadataBool(row, "incognito") || metadataBool(row, "quarantined") {
		return "", ""
	}
	var turns []sessionFields
	if json.Unmarshal(row["turns"], &turns) != nil {
		return "", ""
	}
	if n := len(turns); n > 0 {
		last := turns[n-1]
		status := jsonString(last["status"])
		if status == "running" || status == "interrupted" && jsonString(last["interruption"]) == "you" {
			return "", ""
		}
	}
	items, err := savedQueue(row)
	if err != nil {
		return "", ""
	}
	var sender, kind string
	userWaiting := false
	for _, item := range items {
		entry, ok := decodeQueuedMessage(item.raw)
		if !ok {
			return "", ""
		}
		if entry["source"] == nil {
			userWaiting = true
			continue
		}
		// Later daemon entries cannot overtake the first. Keep scanning
		// for user follow-ups anywhere in the durable queue.
		if sender != "" {
			continue
		}
		origin, _ := entry["source"].(map[string]any)
		agent, _ := origin["agent"].(map[string]any)
		trigger, _ := entry["report_trigger"].(map[string]any)
		sender, _ = agent["sentBy"].(string)
		kind, _ = trigger["kind"].(string)
		if entry["hidden"] != true || sender == "" || trigger["employee"] != sender || trigger["eventId"] != item.id || trigger["boundary"] != "opening" {
			return "", ""
		}
	}
	if userWaiting && kind != "planFinalized" {
		return "", ""
	}
	return sender, kind
}

// Check before launching an offline recipient. The attached queue also
// checks in the transaction that starts the supervisor turn.
func (s *LiveSessions) BossReportReady(ctx context.Context, row sessionFields) (bool, error) {
	sender, kind := readyBossReport(row)
	if sender == "" {
		return false, nil
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return false, err
	}
	defer conn.Close()
	return ReportSenderSettled(ctx, conn, sender, kind)
}

// The supervisor must be able to read the complete employee transcript.
// Finalized plans hand off immediately, even during the author's turn.
func ReportSenderSettled(ctx context.Context, conn *sql.Conn, sender, kind string) (bool, error) {
	if kind == "planFinalized" {
		return true, nil
	}
	var running bool
	err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sessions s JOIN session_details d ON d.session_id=s.id
	WHERE s.id=? AND s.boss_managed=1 AND json_extract(d.data,'$.turns[#-1].status')='running')`, sender).Scan(&running)
	return !running, err
}

// Check the managed chat's queue without cloning a resident transcript.
// Cold sessions have no queue in memory until the first hydration.
func (s *LiveSessions) HasBossQueue(ctx context.Context, task string) (bool, error) {
	s.mu.Lock()
	row := s.sessions[task]
	if !metadataBool(row, "boss_managed") || metadataString(row, "status") != "idle" || metadataString(row, "friend_peer_id") != "" || saveNonNull(row["archived_at"]) {
		s.mu.Unlock()
		return false, nil
	}
	if sessionDetailLoaded(row) {
		raw := row["queued_messages"]
		queued := len(raw) > 2 && string(raw) != "null"
		s.mu.Unlock()
		return queued, nil
	}
	s.mu.Unlock()
	var queued bool
	err := s.db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM session_details WHERE session_id=? AND json_array_length(data,'$.queued_messages')>0)`, task).Scan(&queued)
	return queued, err
}
