package backend

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"sort"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func (b *WorkspaceFileBackend) StartLandingQueue(ctx context.Context, hub *transport.Hub) (func(), error) {
	q, err := newLandingQueue(ctx, hub, func(ctx context.Context, entry *landingEntry) (json.RawMessage, error) {
		request := entry.request
		if request.submission {
			return b.executeAgentSubmission(ctx, entry)
		}
		fields := map[string]any{"type": "land", "cwd": request.cwd, "strategy": request.strategy}
		if request.hasBase {
			fields["base"] = request.base
		}
		op, _ := json.Marshal(fields)
		task := request.task
		if task == "" {
			task = "00000000-0000-0000-0000-000000000000"
		}
		raw, err := b.workspaceLandOperation(ctx, task, op, entry)
		if err != nil {
			return nil, err
		}
		var outcome struct {
			Payload struct{ Result json.RawMessage }
		}
		if err := json.Unmarshal(raw, &outcome); err != nil {
			return nil, err
		}
		return outcome.Payload.Result, nil
	})
	if err != nil {
		return nil, err
	}
	b.landingQueue = q
	return q.close, nil
}

func (b *WorkspaceFileBackend) handleLandingQueue(ctx context.Context, action, task string, raw json.RawMessage) (json.RawMessage, error) {
	q := b.landingQueue
	sub := transport.SubscriptionFromContext(ctx)
	switch action {
	case "land", "startLanding":
		keys := []string{"type", "cwd", "base", "strategy"}
		if action == "startLanding" {
			keys = append(keys, "id")
		}
		fields, err := exactObject(raw, keys...)
		if err != nil {
			return nil, err
		}
		var request landingRequest
		request.task = task
		if task == "00000000-0000-0000-0000-000000000000" {
			request.task = ""
		}
		if err := requiredWorkspaceString(fields, "cwd", &request.cwd); err != nil {
			return nil, err
		}
		if err := requiredWorkspaceString(fields, "strategy", &request.strategy); err != nil || (request.strategy != "merge" && request.strategy != "rebase") {
			return nil, errors.New("invalid integration strategy")
		}
		var base *string
		if value, exists := fields["base"]; exists && json.Unmarshal(value, &base) != nil {
			return nil, errors.New("invalid landing base")
		}
		if base != nil {
			request.hasBase, request.base = true, *base
		}
		var id string
		if action == "land" {
			id, err = runtimeUUID()
			sub = nil
		} else {
			id, err = landingUUID(fields["id"])
		}
		if err != nil {
			return nil, err
		}
		repository, err := gitCommonDir(ctx, request.cwd)
		if err != nil {
			return nil, err
		}
		if repository == nil {
			return nil, errors.New("workspace is not a Git repository")
		}
		request.repository = *repository
		root, err := branchRequired(ctx, request.cwd, "rev-parse", "--show-toplevel")
		if err != nil {
			return nil, err
		}
		request.cwd, err = filepath.EvalSymlinks(root)
		if err != nil {
			return nil, err
		}
		source, err := readWorkspaceLandingSource(ctx, request.cwd)
		if err != nil {
			return nil, err
		}
		job, entry, err := q.enqueue(id, request, source, sub)
		if err != nil {
			return nil, err
		}
		if action == "startLanding" {
			return workspaceResult(map[string]any{"type": "landingJob", "job": job})
		}
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-q.ctx.Done():
			return nil, q.ctx.Err()
		case <-entry.done:
		}
		q.mu.Lock()
		defer q.mu.Unlock()
		if entry.job.State == "canceled" {
			return nil, errors.New("landing was canceled")
		}
		var result map[string]json.RawMessage
		if err := json.Unmarshal(entry.job.Result, &result); err != nil {
			return nil, err
		}
		if string(result["type"]) == `"failed"` {
			var message string
			_ = json.Unmarshal(result["message"], &message)
			return nil, errors.New(message)
		}
		return workspaceResult(map[string]any{"type": "land", "outcome": result["outcome"]})

	case "landingJob", "cancelQueuedLanding":
		fields, err := exactObject(raw, "type", "id")
		if err != nil {
			return nil, err
		}
		id, err := landingUUID(fields["id"])
		if err != nil {
			return nil, err
		}
		if action == "cancelQueuedLanding" {
			return workspaceResult(map[string]any{"type": "landingCanceled", "outcome": q.cancelJob(id)})
		}
		q.mu.Lock()
		defer q.mu.Unlock()
		q.prune()
		job := q.job(q.entry(id), true)
		if job != nil {
			q.observe(job.QueueID, sub)
		}
		return workspaceResult(map[string]any{"type": "landingJob", "job": job})

	case "landingQueue":
		fields, err := exactObject(raw, "type", "cwd")
		if err != nil {
			return nil, err
		}
		var cwd string
		if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
			return nil, err
		}
		repo, err := gitCommonDir(ctx, cwd)
		if err != nil {
			return nil, err
		}
		if repo == nil {
			return nil, errors.New("workspace is not a Git repository")
		}
		q.mu.Lock()
		defer q.mu.Unlock()
		q.prune()
		id, err := q.queueForRepository(*repo)
		if err != nil {
			return nil, err
		}
		return q.snapshot(id, sub)

	case "landingSnapshot":
		fields, err := exactObject(raw, "type", "queue_id")
		if err != nil {
			return nil, err
		}
		id, err := landingUUID(fields["queue_id"])
		if err != nil {
			return nil, err
		}
		q.mu.Lock()
		defer q.mu.Unlock()
		q.prune()
		for _, queue := range q.repos {
			if queue == id {
				return q.snapshot(id, sub)
			}
		}
		return nil, errors.New("landing queue is unavailable; refresh its repository")
	}
	return nil, errors.New("invalid landing queue operation")
}

func landingUUID(raw json.RawMessage) (string, error) {
	var id string
	if json.Unmarshal(raw, &id) != nil {
		return "", errors.New("invalid landing identity")
	}
	return wireuuid.Normalize(id)
}

func readWorkspaceLandingSource(ctx context.Context, cwd string) (landingSource, error) {
	head, err := branchRequired(ctx, cwd, "rev-parse", "--verify", "HEAD")
	if err != nil {
		return landingSource{}, err
	}
	branch, err := gitPanelOptional(ctx, cwd, "symbolic-ref", "--quiet", "HEAD")
	if err != nil {
		return landingSource{}, err
	}
	source := landingSource{head: head}
	if branch != nil {
		source.branch = *branch
	}
	return source, nil
}

func (q *landingQueue) snapshot(id string, sub *transport.Subscription) (json.RawMessage, error) {
	q.observe(id, sub)
	jobs := make([]*landingJob, 0)
	for _, entry := range q.entries {
		if entry.job.QueueID == id {
			jobs = append(jobs, q.job(entry, false))
		}
	}
	order := func(state string) int {
		switch state {
		case "running":
			return 0
		case "queued":
			return 1
		default:
			return 2
		}
	}
	sort.Slice(jobs, func(i, j int) bool {
		a, b := jobs[i], jobs[j]
		if order(a.State) != order(b.State) {
			return order(a.State) < order(b.State)
		}
		if a.Position != nil && b.Position != nil {
			return *a.Position < *b.Position
		}
		return a.ID < b.ID
	})
	return workspaceResult(map[string]any{"type": "landingQueue", "snapshot": map[string]any{
		"epoch": q.epoch, "queueId": id, "revision": q.revision, "jobs": jobs,
	}})
}
