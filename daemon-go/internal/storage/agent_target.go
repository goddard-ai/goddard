package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type agentThreadError string

func (e agentThreadError) Error() string { return string(e) }

type agentSelector struct {
	task, thread string
	provider     *string
}

func promptSelector(fields sessionFields) (agentSelector, bool) {
	var task, thread, provider *string
	for name, dst := range map[string]**string{"taskId": &task, "threadId": &thread, "provider": &provider} {
		if raw, ok := fields[name]; ok && json.Unmarshal(raw, dst) != nil {
			return agentSelector{}, false
		}
	}
	if (task == nil) == (thread == nil) {
		return agentSelector{}, false
	}
	if provider != nil {
		canonical, ok := canonicalProvider(*provider)
		if !ok {
			return agentSelector{}, false
		}
		provider = &canonical
	}
	if task != nil {
		id, err := wireuuid.Normalize(*task)
		return agentSelector{task: id}, err == nil && id == *task && id != "00000000-0000-0000-0000-000000000000"
	}
	needle := strings.TrimSpace(*thread)
	return agentSelector{thread: needle, provider: provider}, needle != ""
}

// Thread selectors are bound to an explicit target in the admission. Check
// the cursor on new writes only. Replays must survive later provider changes.
func matchesPromptTarget(fields sessionFields, target string) bool {
	sel, ok := promptSelector(fields)
	return ok && target != "" && (sel.thread != "" || sel.task == target)
}

func (sel agentSelector) matchesCursor(raw json.RawMessage) bool {
	cursor, ok := decodeProviderCursor(raw)
	if !ok || (sel.provider != nil && cursor["provider"] != *sel.provider) {
		return false
	}
	switch cursor["provider"] {
	case "codex", "amp":
		return cursor["threadId"] == sel.thread
	case "antigravity":
		return cursor["conversationId"] == sel.thread
	default:
		return cursor["sessionId"] == sel.thread
	}
}

// ResolveAgentThread hydrates stored cursors without holding the sessions
// mutex during database reads. Resolution alone grants no access.
func (s *LiveSessions) ResolveAgentThread(ctx context.Context, thread string, provider *string) (string, error) {
	sel := agentSelector{thread: strings.TrimSpace(thread), provider: provider}
	if sel.thread == "" {
		return "", agentThreadError("the thread id must not be empty")
	}
	s.mu.Lock()
	var cold []string
	for _, id := range s.order {
		if !sessionDetailLoaded(s.sessions[id]) {
			cold = append(cold, id)
		}
	}
	s.mu.Unlock()
	for _, id := range cold {
		if _, err := s.Hydrate(ctx, id); err != nil {
			return "", err
		}
	}
	// Compare a single snapshot after hydration, without copying transcripts
	// or counting a session removed during a database read.
	s.mu.Lock()
	cursors := make(map[string]json.RawMessage, len(s.order))
	for _, id := range s.order {
		cursors[id] = append(json.RawMessage(nil), s.sessions[id]["provider_cursor"]...)
	}
	s.mu.Unlock()
	var target string
	count := 0
	for id, cursor := range cursors {
		if sel.matchesCursor(cursor) {
			target = id
			count++
		}
	}
	switch count {
	case 0:
		return "", agentThreadError(fmt.Sprintf("no daemon task uses agent thread %s", sel.thread))
	case 1:
		return target, nil
	default:
		return "", agentThreadError(fmt.Sprintf("agent thread %s matches %d tasks; pass provider to disambiguate", sel.thread, count))
	}
}

func (s *LiveSessions) resolvePromptTarget(ctx context.Context, source string, request runtimeipc.ForwardedRequest, sel agentSelector, checkSender func() error) (string, error) {
	if sel.task != "" {
		return sel.task, nil
	}
	// Both queue and steer record the original subject and recipient atomically.
	// A retried wake must never follow a cursor that has moved to a new task.
	var exists bool
	if err := s.db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_prompt_admissions')`).Scan(&exists); err != nil {
		return "", err
	}
	if exists {
		var target string
		err := s.db.QueryRowContext(ctx, `SELECT target_task FROM go_stable_agent_prompt_admissions WHERE request_id=? AND source_task=? AND subject_json=?`, request.RequestID, source, string(request.Subject)).Scan(&target)
		if err == nil {
			return target, nil
		}
		if !errors.Is(err, sql.ErrNoRows) {
			return "", err
		}
	}
	if err := checkSender(); err != nil {
		return "", err
	}
	return s.ResolveAgentThread(ctx, sel.thread, sel.provider)
}
