package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"math"
	"reflect"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func (b *StableRuntimeBackend) rewindSessionResponse(parent context.Context, request transport.Request) (json.RawMessage, error) {
	if b.Sessions == nil || b.ResolveForkBinary == nil || b.CheckpointWorkspace == nil {
		return nil, errors.New("provider response rewind is unavailable")
	}
	fields, err := exactObject(request.Command, "type", "turn_count")
	if err != nil {
		return nil, err
	}
	count, err := workspaceHistoryIndex(fields["turn_count"])
	if err != nil || count == 0 {
		return nil, errors.New("invalid rewind turn count")
	}
	task, err := wireuuid.Normalize(request.SessionID)
	if err != nil {
		return nil, err
	}
	runtime, err := wireuuid.Normalize(request.RuntimeID)
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithCancel(parent)
	defer cancel()
	cancellation := transport.CancellationFromContext(ctx)
	canSettle := true
	if cancellation != nil {
		if err := cancellation.BindRuntime(runtime, cancel); err != nil {
			return nil, err
		}
		defer func() {
			if canSettle {
				cancellation.SettleOperation()
			}
		}()
	}
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return nil, err
	}
	defer release()
	b.mu.Lock()
	route := b.routes[task]
	stale := route != nil && runtime != nilTask && runtime != route.runtime
	b.mu.Unlock()
	if stale {
		return nil, errors.New("rewind belongs to a stale runtime")
	}
	source, err := b.Sessions.Hydrate(ctx, task)
	if err != nil {
		return nil, err
	}
	if source == nil {
		return nil, errors.New("the task is unavailable")
	}
	if status := forkString(source, "status"); status != "idle" && status != "failed" {
		return nil, errors.New("stop the task before editing a prior message")
	}
	if forkString(source, "provider") != "codex" {
		return nil, errors.New("response rewind is unavailable for this provider")
	}
	var generation uint64
	if raw := source["history_generation"]; raw != nil && json.Unmarshal(raw, &generation) != nil {
		return nil, errors.New("invalid task history generation")
	}
	if generation >= math.MaxInt64 {
		return nil, errors.New("task history generation exhausted")
	}
	retained := count - 1
	candidate, previous, omit, err := projectResponseRewind(source, retained, generation+1)
	if err != nil {
		return nil, err
	}
	var cursor struct{ Provider, ThreadID string }
	if omit != 0 && (json.Unmarshal(source["provider_cursor"], &cursor) != nil || cursor.Provider != "codex" || cursor.ThreadID == "") {
		return nil, errors.New("Codex's native thread is unavailable")
	}
	binary, err := b.ResolveForkBinary(ctx, "codex")
	if err != nil {
		return nil, err
	}
	cwd, err := b.responseWorkspace(source)
	if err != nil {
		return nil, err
	}
	work, end := context.WithTimeout(ctx, 90*time.Second)
	defer end()
	cwd, unlock, err := b.CheckpointWorkspace.checkpointCaptures.acquire(work, cwd, true, len(request.Command))
	if err != nil {
		return nil, err
	}
	defer unlock()
	prefix := workspaceTurnRefPrefix(task)
	restore := fmt.Sprintf("%sstart-%d", prefix, count)
	if ref, err := resolveHistoryCommit(work, cwd, restore); err != nil {
		return nil, err
	} else if ref == nil {
		restore = fmt.Sprintf("%s%d", prefix, retained)
	}
	if ref, err := resolveHistoryCommit(work, cwd, restore); err != nil {
		return nil, err
	} else if ref == nil {
		return nil, errors.New("the checkpoint before this message is unavailable")
	}
	newID := b.NewID
	if newID == nil {
		newID = runtimeUUID
	}
	command, err := newID()
	if err != nil {
		return nil, err
	}
	safety := "refs/waku/revert-backup-" + task + "-" + command

	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	candidate["updated_at"], _ = json.Marshal(now)
	if retained == 0 {
		receipt, err := newID()
		if err != nil {
			return nil, err
		}
		var messages []map[string]json.RawMessage
		if err := json.Unmarshal(candidate["messages"], &messages); err != nil {
			return nil, err
		}
		raw, _ := json.Marshal(map[string]any{
			"id": receipt, "role": "system", "content": localization.Translate("transcript.rewind_completed"),
			"created_at": now, "streaming": false,
		})
		var message map[string]json.RawMessage
		_ = json.Unmarshal(raw, &message)
		candidate["messages"], _ = json.Marshal(append(messages, message))
	}
	current, err := b.Sessions.Get(task)
	if err != nil {
		return nil, err
	}
	if !reflect.DeepEqual(source, current) {
		return nil, errors.New("the task changed before restoring its checkpoint")
	}
	if err := captureWorkspaceSnapshot(work, cwd, safety, false); err != nil {
		return nil, fmt.Errorf("could not create a rewind safety snapshot: %w", err)
	}
	canSettle = false
	recoverWorkspace := func(cause error) error {
		recovery, stop := branchContext(context.WithoutCancel(parent))
		defer stop()
		if err := restoreWorkspaceSnapshot(recovery, cwd, safety); err != nil {
			return fmt.Errorf("%w; restoring the safety snapshot failed: %v; snapshot: %s", cause, err, safety)
		}
		canSettle = true
		_ = deleteWorkspaceSnapshot(recovery, cwd, safety)
		return fmt.Errorf("%w; the original worktree was restored", cause)
	}
	if err := restoreWorkspaceSnapshot(work, cwd, restore); err != nil {
		return nil, recoverWorkspace(fmt.Errorf("could not restore the selected checkpoint: %w", err))
	}
	if omit != 0 && retained == 0 {
		candidate["provider_cursor"] = json.RawMessage("null")
		candidate["provider_session_id"] = json.RawMessage("null")
	} else if omit != 0 {
		thread, err := forkCodexConversation(work, binary, cwd, cursor.ThreadID, omit)
		if err != nil {
			return nil, recoverWorkspace(fmt.Errorf("could not complete the provider rewind: %w", err))
		}
		candidate["provider_cursor"], _ = json.Marshal(map[string]string{"provider": "codex", "threadId": thread})
	}
	if err := work.Err(); err != nil {
		return nil, recoverWorkspace(err)
	}

	commitCtx, cancelCommit := branchContext(context.WithoutCancel(parent))
	defer cancelCommit()
	stopped := false
	err = b.WithProviderSwitch(commitCtx, task, command, func(stop func() error) error {
		actual, err := b.Sessions.Get(task)
		if err != nil {
			return err
		}
		if !reflect.DeepEqual(source, actual) {
			return errors.New("the task changed while the rewind was being prepared")
		}
		if err := work.Err(); err != nil {
			return err
		}
		if err := stop(); err != nil {
			return err
		}
		stopped = true
		return b.Sessions.CommitResponseRewind(commitCtx, source, candidate)
	})
	if err != nil {
		if stopped {
			_ = b.retireRuntimeSet([]string{task}, func() error { return nil }, true)
		}
		return nil, recoverWorkspace(fmt.Errorf("could not save the rewound task: %w", err))
	}
	canSettle = true
	cleanup, stopCleanup := branchContext(context.WithoutCancel(parent))
	defer stopCleanup()
	_ = deleteWorkspaceSnapshot(cleanup, cwd, safety)
	var cleanupWarning *string
	if err := pruneResponseCheckpoints(cleanup, cwd, task, retained, previous); err != nil {
		warning := err.Error()
		cleanupWarning = &warning
	}
	if cancellation != nil && cancellation.IsCancelled() {
		b.Hub.BroadcastTaskStateChanged(nil)
		return nil, errors.New("rewind completed before Stop; task history and files reflect the rewind")
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
		"type": "sessionRewound", "session": candidate, "cleanup_warning": cleanupWarning,
	}})
}

func projectResponseRewind(source map[string]json.RawMessage, retained, generation uint64) (map[string]json.RawMessage, uint64, uint64, error) {
	var turns []map[string]json.RawMessage
	if err := json.Unmarshal(source["turns"], &turns); err != nil || retained >= uint64(len(turns)) {
		return nil, 0, 0, errors.New("the selected message is unavailable")
	}
	var selectedCount uint64
	if err := json.Unmarshal(turns[retained]["turn_count"], &selectedCount); err != nil || selectedCount != retained+1 {
		return nil, 0, 0, errors.New("the selected message is unavailable")
	}
	selected := forkString(turns[retained], "id")
	var messages []map[string]json.RawMessage
	if err := json.Unmarshal(source["messages"], &messages); err != nil {
		return nil, 0, 0, err
	}
	found := false
	for _, message := range messages {
		if forkString(message, "role") == "user" && selected != "" && forkString(message, "turn_id") == selected {
			found = true
			break
		}
	}
	if !found {
		return nil, 0, 0, errors.New("the selected user message is unavailable")
	}
	kept := make(map[string]string, retained)
	var omit uint64
	for i, turn := range turns {
		if uint64(i) < retained {
			id, err := wireuuid.Normalize(forkString(turn, "id"))
			if err != nil {
				return nil, 0, 0, err
			}
			kept[id] = id
		} else if string(turn["provider_turn_started"]) == "true" {
			omit++
		}
	}
	messages, err := responseForkRows(source["messages"], kept)
	if err != nil {
		return nil, 0, 0, err
	}
	blocks, err := responseForkRows(source["transcript_blocks"], kept)
	if err != nil {
		return nil, 0, 0, err
	}
	for _, block := range blocks {
		var after uint64
		if json.Unmarshal(block["after_message"], &after) == nil && after > uint64(len(messages)) {
			block["after_message"], _ = json.Marshal(len(messages))
		}
	}
	candidate := maps.Clone(source)
	for key, value := range map[string]any{
		"status": "idle", "history_generation": generation, "runtime_event_cursor": nil,
		"turns": turns[:retained], "messages": messages, "transcript_blocks": blocks,
	} {
		candidate[key], _ = json.Marshal(value)
	}
	clearManagedResponseGoal(candidate)
	if forkString(source, "phase") != "" {
		candidate["phase"], _ = json.Marshal(responseForkPhase(blocks))
	}
	return candidate, uint64(len(turns)), omit, nil
}

func pruneResponseCheckpoints(ctx context.Context, cwd, session string, retain, through uint64) error {
	refs, err := listWorkspaceCheckpointRefs(ctx, cwd, session)
	if err != nil {
		return err
	}
	prune := refs[:0]
	for _, ref := range refs {
		if ref.count > retain && ref.count <= through {
			prune = append(prune, ref)
		}
	}
	return deleteResponseCheckpointRefs(ctx, cwd, session, prune)
}
