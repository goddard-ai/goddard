package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type BossModelSelection struct {
	Source, Provider, Model string
	Effort                  *string
	Restart                 bool
	NewID                   func() (string, error)
}

// UpdateBossModel applies a selection before admission. The caller
// holds the task lifecycle and saves the ticket through the same transaction.
func (s *LiveSessions) UpdateBossModel(ctx context.Context, task string, selection BossModelSelection, commit func(context.Context, *sql.Conn) error) error {
	provider, model, effort, restart := selection.Provider, selection.Model, selection.Effort, selection.Restart
	snapshot, columns, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if commit == nil || !columns.BossManaged || columns.MetadataRevision >= math.MaxInt64 {
		return errors.New("employee session is unavailable")
	}
	if columns.Provider != selection.Source {
		return errors.New("employee source provider changed")
	}
	// A queued ticket may be a revival with a saved conversation. Fence it
	// exactly like a stopped employee before touching that conversation.
	started := sessionStarted(snapshot)
	if !oneOf(columns.Status, "idle", "failed") || (!restart && !started && columns.ArchivedAt != nil) {
		return errors.New("employee model requires an inactive task shell")
	}
	var turns []struct{ Status string }
	if json.Unmarshal(snapshot["turns"], &turns) != nil || len(turns) > 0 && turns[len(turns)-1].Status == "running" {
		return errors.New("employee turn has not settled")
	}
	if err = ValidateStableProviderMode(provider, metadataString(snapshot, "runtime_mode")); err != nil {
		return err
	}
	if started && columns.Provider != provider {
		change, err := prepareBossHandoff(snapshot, columns, selection)
		if err != nil {
			return err
		}
		return s.commitProviderSwitch(ctx, task, change, commit)
	}
	candidate := cloneSession(snapshot)
	if started && metadataString(snapshot, "model") != model {
		if err = appendBossModelNotice(candidate, selection); err != nil {
			return err
		}
	}
	if restart || columns.Provider != provider || columns.Model == nil || *columns.Model != model {
		delete(candidate, "context_window")
		delete(candidate, "service_tier")
	}
	delete(candidate, "route_decision")
	candidate["auto_route"] = json.RawMessage("false")
	candidate["provider"], _ = json.Marshal(provider)
	candidate["model"], _ = json.Marshal(model)
	delete(candidate, "reasoning_effort")
	if effort != nil {
		candidate["reasoning_effort"], _ = json.Marshal(*effort)
	}
	candidate["metadata_revision"], _ = json.Marshal(columns.MetadataRevision + 1)
	updated, err := TaskMetadataColumns(columns, candidate)
	if err != nil {
		return err
	}
	change := LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: updated}
	if started {
		return s.commitProviderSwitch(ctx, task, change, commit)
	}
	return s.applySessionChanges(ctx, []LiveSessionChange{change}, nil, commit)
}

func bossHandoff(from, to string) string {
	return fmt.Sprintf("This session moved from %s to %s — the %s side holds none of the earlier conversation. This task's transcript so far is readable with `goddard-agent read`; the workspace still holds whatever work was committed or left on disk.", providers.DisplayNames[from], providers.DisplayNames[to], providers.DisplayNames[to])
}

func prepareBossHandoff(snapshot sessionFields, columns SessionColumns, selection BossModelSelection) (LiveSessionChange, error) {
	var messages, blocks []json.RawMessage
	if !columns.BossManaged || selection.NewID == nil || json.Unmarshal(snapshot["messages"], &messages) != nil || json.Unmarshal(snapshot["transcript_blocks"], &blocks) != nil {
		return LiveSessionChange{}, errors.New("invalid employee handoff")
	}
	id, err := selection.NewID()
	if err != nil {
		return LiveSessionChange{}, err
	}
	options := map[string]any{"mode": metadataString(snapshot, "runtime_mode"), "model": selection.Model}
	if selection.Effort != nil {
		options["reasoningEffort"] = *selection.Effort
	}
	config, err := json.Marshal(map[string]any{"provider": selection.Provider, "options": options})
	if err != nil {
		return LiveSessionChange{}, err
	}
	request := ProviderSwitch{
		Source: columns.Provider, Configuration: config,
		Messages: uint64(len(messages)), Blocks: uint64(len(blocks)), HistoryGeneration: columns.HistoryGeneration,
		NoticeID: id, Now: uint64(time.Now().Unix()), Handoff: bossHandoff(columns.Provider, selection.Provider),
		NoticeText: func(from, to string, _ bool) string {
			return localization.Render("transcript.provider_switched", map[string]string{"from": providers.DisplayNames[from], "to": providers.DisplayNames[to]})
		}}
	return prepareProviderSwitch(snapshot, columns, request, true)
}

// A model switch is a transcript event. Effort-only edits have no notice.
func appendBossModelNotice(session sessionFields, selection BossModelSelection) error {
	var messages []json.RawMessage
	if selection.NewID == nil || json.Unmarshal(session["messages"], &messages) != nil {
		return errors.New("invalid employee transcript")
	}
	id, err := selection.NewID()
	if err != nil {
		return err
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return err
	}
	for _, entry := range messages {
		var message struct{ ID string }
		if json.Unmarshal(entry, &message) != nil || message.ID == id {
			return errors.New("invalid or duplicate model switch notice identity")
		}
	}
	text := localization.Render("transcript.model_switched", map[string]string{"from": metadataString(session, "model"), "to": selection.Model})
	now := uint64(time.Now().Unix())
	message, err := json.Marshal(map[string]any{"id": id, "role": "system", "content": text, "notice": map[string]string{"type": "status", "kind": "modelSwitched"}, "created_at": now, "streaming": false})
	if err != nil {
		return err
	}
	session["messages"], err = json.Marshal(append(messages, message))
	if err != nil {
		return err
	}
	updated, err := metadataUint(session, "updated_at")
	if err != nil {
		return err
	}
	session["updated_at"], _ = json.Marshal(max(updated, now))
	return nil
}
