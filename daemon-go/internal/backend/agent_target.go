package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// resolveAgentTarget resolves a task or provider thread without granting access.
// Callers must authorize the sender and target again at the action boundary.
func resolveAgentTarget(ctx context.Context, sessions *storage.LiveSessions, task, thread, provider *string, fallback string) (string, error) {
	if sessions == nil {
		return "", errors.New("task state coordination unavailable")
	}
	caller := fallback
	var err error
	if task != nil && thread != nil {
		return "", errors.New("exactly one of task_id and thread_id is required")
	}
	target := ""
	switch {
	case task != nil:
		target, err = wireuuid.Normalize(*task)
		if err != nil {
			return "", err
		}
	case thread != nil:
		needle := strings.TrimSpace(*thread)
		if needle == "" {
			return "", errors.New("the thread id must not be empty")
		}
		_, rows := sessions.MetadataSnapshot()
		var matches []string
		for _, session := range rows {
			var id string
			if json.Unmarshal(session["id"], &id) != nil {
				return "", errors.New("invalid task identity")
			}
			full, err := sessions.Hydrate(ctx, id)
			if err != nil {
				return "", err
			}
			if full == nil {
				continue
			}
			var cursor map[string]json.RawMessage
			if json.Unmarshal(full["provider_cursor"], &cursor) != nil {
				continue
			}
			var kind string
			_ = json.Unmarshal(cursor["provider"], &kind)
			if kind == "openCode2" {
				kind = "openCode"
			}
			if provider != nil && kind != *provider {
				continue
			}
			key := "sessionId"
			if kind == "codex" || kind == "amp" {
				key = "threadId"
			} else if kind == "antigravity" {
				key = "conversationId"
			}
			var native string
			_ = json.Unmarshal(cursor[key], &native)
			if native == needle {
				matches = append(matches, id)
			}
		}
		if len(matches) == 0 {
			return "", fmt.Errorf("no daemon task uses agent thread %s", needle)
		}
		if len(matches) > 1 {
			return "", fmt.Errorf("agent thread %s matches %d tasks; pass provider to disambiguate", needle, len(matches))
		}
		target = matches[0]
	default:
		if caller == "" {
			return "", errors.New("exactly one of task_id and thread_id is required")
		}
		target = caller
	}
	return target, nil
}
