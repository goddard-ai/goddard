package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ProviderSwitch describes an already decoded handoff. The runtime owner
// must serialize the task lifecycle, check employee ownership and supply the
// localized notice before using this storage transition.
type ProviderSwitch struct {
	Source            string
	HistoryGeneration uint64
	Messages, Blocks  uint64
	Configuration     json.RawMessage
	ResumeCursor      json.RawMessage
	Handoff           string
	NoticeID          string
	NoticeText        func(source, target string, restarted bool) string
	Now               uint64
}

// PrepareProviderSwitch validates a hydrated snapshot before the caller stops
// its provider. No live or durable state is changed. The caller must still
// confirm provider termination, retire its runtime and publish notifications.
func PrepareProviderSwitch(snapshot map[string]json.RawMessage, columns SessionColumns, request ProviderSwitch) (LiveSessionChange, error) {
	return prepareProviderSwitch(snapshot, columns, request, false)
}

func prepareProviderSwitch(snapshot sessionFields, columns SessionColumns, request ProviderSwitch, employee bool) (LiveSessionChange, error) {
	fail := func(message string) (LiveSessionChange, error) { return LiveSessionChange{}, errors.New(message) }
	if !sessionDetailLoaded(snapshot) {
		return fail("the task is unavailable")
	}
	if oneOf(metadataString(snapshot, "status"), "connecting", "working", "waiting", "background") {
		return fail("the task is busy")
	}
	if !employee && metadataPresent(snapshot, "archived_at") {
		return fail("the task is archived")
	}
	var messages, blocks, turns []json.RawMessage
	if json.Unmarshal(snapshot["messages"], &messages) != nil || json.Unmarshal(snapshot["transcript_blocks"], &blocks) != nil || json.Unmarshal(snapshot["turns"], &turns) != nil || messages == nil || blocks == nil || turns == nil {
		return fail("invalid task transcript")
	}
	source, ok := canonicalProvider(request.Source)
	if !ok {
		return fail("invalid source provider")
	}
	generation, err := metadataUint(snapshot, "history_generation")
	if err != nil || generation != request.HistoryGeneration || metadataString(snapshot, "provider") != source || uint64(len(messages)) != request.Messages || uint64(len(blocks)) != request.Blocks {
		return fail("the task changed while the provider handoff was prepared")
	}
	config, ok := decodePromptConfiguration(request.Configuration)
	if !ok {
		return fail("invalid provider configuration")
	}
	target := config["provider"].(string)
	if target == source {
		return fail("the task already uses this provider")
	}
	var current, resume map[string]any
	if saveNonNull(snapshot["provider_cursor"]) {
		current, ok = decodeProviderCursor(snapshot["provider_cursor"])
		if !ok {
			return fail("invalid provider cursor")
		}
	}
	if saveNonNull(request.ResumeCursor) {
		resume, ok = decodeProviderCursor(request.ResumeCursor)
		if !ok {
			return fail("invalid resume cursor")
		}
	}
	var suspended []map[string]any
	if raw := snapshot["suspended_provider_sessions"]; len(raw) != 0 {
		suspended, ok = decodeArray(string(raw), decodeSuspendedProvider)
		if !ok {
			return fail("invalid suspended provider sessions")
		}
	}
	if employee {
		for _, entry := range suspended {
			if entry["provider"] == target {
				resume, ok = entry["cursor"].(map[string]any)
				if !ok || resume["provider"] != target {
					return fail("invalid suspended employee cursor")
				}
				break
			}
		}
	}
	acp := metadataBool(snapshot, "antigravity_acp")
	boundary := map[string]any{"messages": request.Messages, "blocks": request.Blocks}
	resume, suspended, restarted, err := switchProviderCursors(target, current, suspended, resume, acp, boundary)
	if err != nil {
		return LiveSessionChange{}, err
	}
	noticeID, err := wireuuid.Normalize(request.NoticeID)
	if err != nil {
		return fail("invalid provider switch notice identity")
	}
	if request.NoticeText == nil {
		return fail("provider switch notice localization is unavailable")
	}
	for _, raw := range messages {
		var item map[string]json.RawMessage
		if json.Unmarshal(raw, &item) != nil || jsonString(item["id"]) == noticeID {
			return fail("invalid or duplicate provider switch notice identity")
		}
	}
	revision, err := metadataUint(snapshot, "metadata_revision")
	if err != nil || revision >= math.MaxInt64 {
		return fail("task metadata revision exhausted")
	}
	candidate := cloneSession(snapshot)
	preserveTitle := metadataString(candidate, "title") == "New task" && metadataPresent(candidate, "auto_title")
	if preserveTitle {
		candidate["title"] = candidate["auto_title"]
		delete(candidate, "auto_title")
		delete(candidate, "auto_title_is_prompt")
	}
	editRaw, _ := json.Marshal(map[string]any{"type": "configuration", "configuration": config, "auto_route": false, "route_decision": nil})
	edit, err := DecodeTaskMetadataEdit(editRaw)
	if err != nil {
		return LiveSessionChange{}, err
	}
	candidate, err = ApplyTaskMetadataEdit(candidate, edit)
	if err != nil {
		return LiveSessionChange{}, err
	}
	if acp || target == "antigravity" {
		candidate["antigravity_acp"] = json.RawMessage("true")
	}
	candidate["provider_cursor"], _ = json.Marshal(resume)
	candidate["suspended_provider_sessions"], _ = json.Marshal(suspended)
	if len(suspended) == 0 {
		delete(candidate, "suspended_provider_sessions")
	}
	for _, key := range []string{"provider_session_id", "pending_model_switch", "agent_preset", "available_commands", "context_usage", "runtime_event_cursor"} {
		delete(candidate, key)
	}
	if employee {
		delete(candidate, "thread_goal")
	}
	candidate["pending_provider_context"], _ = json.Marshal(request.Handoff)
	if raw := candidate["queued_messages"]; len(raw) > 0 {
		queue, valid := decodeArray(string(raw), decodeQueuedMessage)
		if !valid {
			return fail("invalid prompt queue")
		}
		for _, message := range queue {
			if _, agent := message["source"]; !agent {
				delete(message, "configuration")
			}
		}
		candidate["queued_messages"], _ = json.Marshal(queue)
	}
	var turn any
	if len(turns) > 0 {
		var last map[string]json.RawMessage
		if json.Unmarshal(turns[len(turns)-1], &last) != nil {
			return fail("invalid task turn")
		}
		if jsonString(last["status"]) == "running" {
			turn = jsonString(last["id"])
		}
	}
	notice := map[string]any{"type": "providerSwitched", "from": source, "to": target}
	if restarted {
		notice["restarted"] = true
	}
	message, _ := json.Marshal(map[string]any{"id": noticeID, "role": "system", "content": request.NoticeText(source, target, restarted), "turn_id": turn, "created_at": request.Now, "streaming": false, "notice": notice})
	messages = append(messages, message)
	candidate["messages"], _ = json.Marshal(messages)
	updated, err := metadataUint(snapshot, "updated_at")
	if err != nil {
		return LiveSessionChange{}, err
	}
	if preserveTitle || request.Now > updated {
		updated = request.Now
	}
	candidate["updated_at"], _ = json.Marshal(updated)
	candidate["metadata_revision"], _ = json.Marshal(revision + 1)
	updatedColumns, err := TaskMetadataColumns(columns, candidate)
	if err != nil {
		return LiveSessionChange{}, err
	}
	updatedColumns.AutoTitle, err = saveStringPointer(candidate, "auto_title")
	if err != nil {
		return LiveSessionChange{}, err
	}
	updatedColumns.RuntimeEventCursor = nil
	return LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: updatedColumns}, nil
}

// CommitProviderSwitch writes all switch effects together, only if no stable
// host link remains and the captured live and database snapshots still match.
// Callers must own the lifecycle gate through preparation, stop and commit.
func (s *LiveSessions) CommitProviderSwitch(ctx context.Context, change LiveSessionChange) error {
	id, err := sessionID(change.Expected)
	if err != nil {
		return err
	}
	return s.commitProviderSwitch(ctx, id, change, nil)
}

func (s *LiveSessions) commitProviderSwitch(ctx context.Context, id string, change LiveSessionChange, commit func(context.Context, *sql.Conn) error) error {
	return s.applySessionChanges(ctx, []LiveSessionChange{change}, nil, func(ctx context.Context, conn *sql.Conn) error {
		if err := RequireRetiredRuntime(ctx, conn, id); err != nil {
			return err
		}
		if commit != nil {
			return commit(ctx, conn)
		}
		return nil
	})
}

// RequireRetiredRuntime checks for a surviving link or unfinished provider
// work inside the transaction that transfers a task to another runtime.
func RequireRetiredRuntime(ctx context.Context, conn *sql.Conn, id string) error {
	link, err := LoadStableLink(ctx, conn, id)
	if err != nil {
		return err
	}
	if link != nil {
		return errors.New("the provider runtime did not confirm it stopped")
	}
	if err = ensureNoPendingSwitchStop(ctx, conn, id); err != nil {
		return err
	}
	return ensureSwitchCanRetireIntents(ctx, conn, id, nil)
}
