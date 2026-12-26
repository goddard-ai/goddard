package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"math"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type responseForkTurn struct {
	ID      string `json:"id"`
	Count   uint64 `json:"turn_count"`
	Started bool   `json:"provider_turn_started"`
}

func (b *StableRuntimeBackend) forkSessionResponse(ctx context.Context, request transport.Request) (json.RawMessage, error) {
	if b.Sessions == nil || b.ResolveForkBinary == nil {
		return nil, errors.New("provider response branching is unavailable")
	}
	fields, err := exactObject(request.Command, "type", "turn_count")
	if err != nil {
		return nil, err
	}
	count, err := workspaceHistoryIndex(fields["turn_count"])
	if err != nil || count == 0 {
		return nil, errors.New("invalid response turn count")
	}
	task, err := wireuuid.Normalize(request.SessionID)
	if err != nil {
		return nil, err
	}
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return nil, err
	}
	defer release()
	source, err := b.Sessions.Hydrate(ctx, task)
	if err != nil {
		return nil, err
	}
	if source == nil {
		return nil, errors.New("the source task is unavailable")
	}
	if status := forkString(source, "status"); status != "idle" && status != "failed" {
		return nil, errors.New("stop the task before forking a response")
	}
	if forkString(source, "provider") != "codex" {
		return nil, errors.New("response branching is unavailable for this provider")
	}
	var cursor struct{ Provider, ThreadID string }
	if json.Unmarshal(source["provider_cursor"], &cursor) != nil || cursor.Provider != "codex" || cursor.ThreadID == "" {
		return nil, errors.New("Codex's native thread is unavailable")
	}
	var turns []responseForkTurn
	if json.Unmarshal(source["turns"], &turns) != nil || count > uint64(len(turns)) || turns[count-1].Count != count || !turns[count-1].Started {
		return nil, errors.New("the selected response cannot be forked")
	}
	var omit uint64
	for _, turn := range turns[count:] {
		if turn.Started {
			omit++
		}
	}
	cwd, err := b.responseWorkspace(source)
	if err != nil {
		return nil, err
	}
	projectID := forkString(source, "project_id")
	_, sessions := b.Sessions.CatalogSnapshot()
	var titles []string
	for _, session := range sessions {
		if forkString(session.Projection, "project_id") == projectID {
			titles = append(titles, responseDisplayTitle(session.Projection))
		}
	}
	newID := b.NewID
	if newID == nil {
		newID = runtimeUUID
	}
	forkID, err := newID()
	if err != nil {
		return nil, err
	}
	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	candidate, err := projectResponseFork(source, count, forkID, responseForkTitle(responseDisplayTitle(source), titles), now, newID)
	if err != nil {
		return nil, err
	}
	binary, err := b.ResolveForkBinary(ctx, "codex")
	if err != nil {
		return nil, err
	}
	thread, err := forkCodexConversation(ctx, binary, cwd, cursor.ThreadID, omit)
	if err != nil {
		return nil, err
	}
	candidate["provider_cursor"], _ = json.Marshal(map[string]string{"provider": "codex", "threadId": thread})
	var warning *string
	copied, err := copyResponseCheckpointRefs(ctx, cwd, task, forkID, count)
	if err != nil {
		message := err.Error()
		warning = &message
	}
	if err := b.Sessions.CommitResponseFork(ctx, source, candidate); err != nil {
		cleanup, cancel := branchContext(context.WithoutCancel(ctx))
		defer cancel()
		if cleanupErr := deleteResponseCheckpointRefs(cleanup, cwd, forkID, copied); cleanupErr != nil {
			return nil, fmt.Errorf("could not save the forked task: %w (checkpoint cleanup failed: %v)", err, cleanupErr)
		}
		return nil, fmt.Errorf("could not save the forked task: %w", err)
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
		"type": "sessionForked", "session": candidate, "checkpoint_warning": warning,
	}})
}

func projectResponseFork(source map[string]json.RawMessage, count uint64, forkID, title string, now uint64, newID func() (string, error)) (map[string]json.RawMessage, error) {
	candidate := maps.Clone(source)
	var turns []map[string]json.RawMessage
	if json.Unmarshal(source["turns"], &turns) != nil || count > uint64(len(turns)) {
		return nil, errors.New("invalid source turns")
	}
	turns = turns[:count]
	remapped := make(map[string]string, len(turns))
	for _, turn := range turns {
		old, err := wireuuid.Normalize(forkString(turn, "id"))
		if err != nil {
			return nil, err
		}
		next, err := newID()
		if err != nil {
			return nil, err
		}
		remapped[old] = next
		turn["id"], _ = json.Marshal(next)
		var checkpoint map[string]json.RawMessage
		if json.Unmarshal(turn["checkpoint"], &checkpoint) == nil && checkpoint != nil {
			var turnCount uint64
			if err := json.Unmarshal(checkpoint["turn_count"], &turnCount); err != nil {
				return nil, err
			}
			checkpoint["git_ref"], _ = json.Marshal(workspaceTurnRefPrefix(forkID) + strconv.FormatUint(turnCount, 10))
			turn["checkpoint"], _ = json.Marshal(checkpoint)
		}
	}
	messages, err := responseForkRows(source["messages"], remapped)
	if err != nil {
		return nil, err
	}
	for _, row := range messages {
		id, err := newID()
		if err != nil {
			return nil, err
		}
		row["id"], _ = json.Marshal(id)
		row["streaming"] = json.RawMessage("false")
	}
	blocks, err := responseForkRows(source["transcript_blocks"], remapped)
	if err != nil {
		return nil, err
	}
	for _, row := range blocks {
		var after int
		if json.Unmarshal(row["after_message"], &after) == nil && after > len(messages) {
			row["after_message"], _ = json.Marshal(len(messages))
		}
	}
	for key, value := range map[string]any{
		"id": forkID, "title": "New task", "auto_title": title, "auto_title_is_prompt": false,
		"agent_rename_allowed": false, "boss_managed": false, "spawn_group_root": nil,
		"work_activity": nil, "status": "idle", "created_at": now, "updated_at": now,
		"provider_session_id": nil, "runtime_event_cursor": nil, "queued_messages": []any{},
		"turns": turns, "messages": messages, "transcript_blocks": blocks,
	} {
		candidate[key], _ = json.Marshal(value)
	}
	clearManagedResponseGoal(candidate)
	if forkString(source, "phase") != "" {
		candidate["phase"], _ = json.Marshal(responseForkPhase(blocks))
	}
	return candidate, nil
}

func (b *StableRuntimeBackend) responseWorkspace(source map[string]json.RawMessage) (string, error) {
	projectID := forkString(source, "project_id")
	projects, _ := b.Sessions.CatalogSnapshot()
	for _, project := range projects {
		if project.ID != projectID {
			continue
		}
		var workspace struct{ Kind, Path string }
		if json.Unmarshal(source["workspace"], &workspace) == nil && workspace.Kind == "worktree" && workspace.Path != "" {
			return workspace.Path, nil
		}
		if project.Path != "" {
			return project.Path, nil
		}
		break
	}
	return "", errors.New("the task project is unavailable")
}

func clearManagedResponseGoal(candidate map[string]json.RawMessage) {
	var goal struct {
		ManagedID *string `json:"managedId"`
	}
	if json.Unmarshal(candidate["thread_goal"], &goal) == nil && goal.ManagedID != nil {
		delete(candidate, "thread_goal")
	}
}

func responseForkRows(raw json.RawMessage, remapped map[string]string) ([]map[string]json.RawMessage, error) {
	var rows []map[string]json.RawMessage
	if raw != nil {
		if err := json.Unmarshal(raw, &rows); err != nil {
			return nil, err
		}
	}
	kept := make([]map[string]json.RawMessage, 0, len(rows))
	for _, row := range rows {
		if id := forkString(row, "turn_id"); id != "" {
			normalized, err := wireuuid.Normalize(id)
			if err != nil {
				return nil, err
			}
			next, ok := remapped[normalized]
			if !ok {
				continue
			}
			row["turn_id"], _ = json.Marshal(next)
		}
		kept = append(kept, row)
	}
	return kept, nil
}

func responseForkPhase(blocks []map[string]json.RawMessage) *string {
	var phase *string
	for _, block := range blocks {
		var content struct {
			Kind string
			Data []struct {
				Kind          string
				Failed        bool
				DisplayTarget string                  `json:"display_target"`
				FileChanges   []struct{ Path string } `json:"file_changes"`
			}
		}
		if json.Unmarshal(block["content"], &content) != nil || content.Kind != "activities" {
			continue
		}
		for _, activity := range content.Data {
			planning := "planning"
			phase = &planning
			if activity.Failed || activity.Kind != "fileChange" {
				continue
			}
			if len(activity.FileChanges) == 0 && !responsePlanDocument(activity.DisplayTarget) {
				executing := "executing"
				return &executing
			}
			for _, change := range activity.FileChanges {
				if !responsePlanDocument(change.Path) {
					executing := "executing"
					return &executing
				}
			}
		}
	}
	return phase
}

func responsePlanDocument(path string) bool {
	name := strings.ToLower(filepath.Base(path))
	switch filepath.Ext(name) {
	case ".md", ".markdown", ".mdx", ".txt", ".rst":
		return true
	}
	stem, _, _ := strings.Cut(name, ".")
	for _, prefix := range []string{"plan", "plans", "spec", "design", "rfc", "proposal"} {
		if rest, ok := strings.CutPrefix(stem, prefix); ok && (rest == "" || strings.HasPrefix(rest, "-") || strings.HasPrefix(rest, "_")) {
			return true
		}
	}
	return false
}

func forkString(row map[string]json.RawMessage, key string) string {
	var value string
	_ = json.Unmarshal(row[key], &value)
	return value
}

func responseDisplayTitle(row map[string]json.RawMessage) string {
	if title := forkString(row, "title"); title != "New task" && strings.TrimSpace(title) != "" {
		return title
	}
	if title := forkString(row, "auto_title"); strings.TrimSpace(title) != "" {
		return title
	}
	return "New task"
}

func responseForkTitle(title string, titles []string) string {
	suffix := func(s string) (string, uint64) {
		at := strings.LastIndex(s, " (")
		if at <= 0 || !strings.HasSuffix(s, ")") {
			return "", 0
		}
		n, _ := strconv.ParseUint(s[at+2:len(s)-1], 10, 64)
		if n < 2 {
			return "", 0
		}
		return s[:at], n
	}
	base := title
	if candidate, n := suffix(title); n > 0 {
		for _, other := range titles {
			if other == candidate {
				base = candidate
				break
			}
		}
	}
	highest := uint64(1)
	for _, other := range titles {
		if name, n := suffix(other); name == base {
			highest = max(highest, n)
		}
	}
	if highest < math.MaxUint64 {
		highest++
	}
	return fmt.Sprintf("%s (%d)", base, highest)
}

func copyResponseCheckpointRefs(ctx context.Context, cwd, from, to string, count uint64) ([]workspaceCheckpointRef, error) {
	refs, err := listWorkspaceCheckpointRefs(ctx, cwd, from)
	if err != nil {
		return nil, err
	}
	var copied []workspaceCheckpointRef
	var commands strings.Builder
	for _, ref := range refs {
		if ref.count <= count && (ref.count != 0 || ref.kind == "") {
			fmt.Fprintf(&commands, "option no-deref\ncreate %s %s\n", ref.name(to), ref.sha)
			copied = append(copied, ref)
		}
	}
	if commands.Len() != 0 {
		if err := updateWorkspaceCheckpointRefs(ctx, cwd, commands.String()); err != nil {
			return nil, err
		}
	}
	return copied, nil
}

func deleteResponseCheckpointRefs(ctx context.Context, cwd, id string, refs []workspaceCheckpointRef) error {
	var commands strings.Builder
	for _, ref := range refs {
		fmt.Fprintf(&commands, "option no-deref\ndelete %s %s\n", ref.name(id), ref.sha)
	}
	if commands.Len() == 0 {
		return nil
	}
	return updateWorkspaceCheckpointRefs(ctx, cwd, commands.String())
}
