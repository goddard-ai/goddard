package backend

import (
	"context"
	"errors"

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
		return sessions.ResolveAgentThread(ctx, *thread, provider)
	default:
		if caller == "" {
			return "", errors.New("exactly one of task_id and thread_id is required")
		}
		target = caller
	}
	return target, nil
}
