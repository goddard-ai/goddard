package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"slices"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// FixtureMetadataBackend serves metadata edits only in the marked, non-shipping
// fixture. It has no terminals, Boss state, or automatic prompts. A production
// host must implement those effects and coordinate all state owners.
type FixtureMetadataBackend struct {
	ArchiveAuthority   func(context.Context, string) (bool, error)
	runtime            *StableRuntimeBackend
	SidebarPath        string
	SidebarBoss        *SidebarBoss
	receipts           *sidebarReceipts
	Sessions           *storage.LiveSessions
	AllowBossResidents bool
	Fallback           transport.RequestBackend
	Retire             func([]string, func() error) error
	Now                func() uint64
	Hub                *transport.Hub
	Projectless        *storage.ProjectlessStore
	Blobs              *storage.BlobStore
	SaveGate           func(func(map[string]string, func([]string, func() error) error) error) error
	SwitchGate         func(context.Context, string, string, func(func() error) error) error
	RenameApproval     func(context.Context, transport.Request, string, string, string) (bool, error)
	mu                 sync.Mutex
}

// BindRuntime connects metadata mutations and approval requests to the same
// runtime owner before either backend starts serving requests.
func (b *FixtureMetadataBackend) BindRuntime(runtime *StableRuntimeBackend) {
	b.runtime = runtime
	b.Retire = runtime.RetireRuntimeSet
	b.SaveGate = runtime.WithTaskStateSave
	b.SwitchGate = runtime.WithProviderSwitch
	b.RenameApproval = runtime.RequestAgentRenameApproval
}

func (b *FixtureMetadataBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind == "applySidebarIntent" && b.SidebarPath != "" {
		if agent != "" {
			return nil, errors.New("sidebar edits require user authority")
		}
		return b.applySidebar(ctx, request.Command)
	}
	if kind == "agentProposeArchive" {
		return b.proposeArchive(ctx, request, agent)
	}
	if kind == "agentRenameSelf" {
		return b.agentRenameSelf(ctx, request, agent)
	}
	if kind == "cancelQueuedPrompt" {
		return b.cancelQueuedPrompt(ctx, request, agent)
	}
	if kind == "setDesktopQueuedPrompt" {
		return b.setDesktopQueuedPrompt(ctx, request, agent)
	}
	if kind == "saveTaskState" {
		return b.saveTaskState(ctx, request, agent)
	}
	if kind == "switchSessionProvider" {
		return b.switchSessionProvider(ctx, request, agent)
	}
	if kind != "updateTaskMetadata" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	command, err := exactObject(request.Command, "type", "updates")
	if err != nil {
		return nil, err
	}
	raw := bytes.TrimSpace(command["updates"])
	if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
		return nil, errors.New("invalid task metadata updates")
	}
	var entries []json.RawMessage
	if json.Unmarshal(raw, &entries) != nil {
		return nil, errors.New("invalid task metadata updates")
	}
	updates := make([]storage.TaskMetadataUpdate, 0, len(entries))
	for _, entry := range entries {
		fields, err := exactObject(entry, "session_id", "edit")
		if err != nil {
			return nil, err
		}
		var id string
		if json.Unmarshal(fields["session_id"], &id) != nil {
			return nil, errors.New("invalid task identity")
		}
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, err
		}
		edit, err := storage.DecodeTaskMetadataEdit(fields["edit"])
		if err != nil {
			return nil, err
		}
		updates = append(updates, storage.TaskMetadataUpdate{SessionID: id, Edit: edit})
	}
	if b.Sessions == nil {
		return nil, errors.New("task metadata backend is unavailable")
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.updateMetadataLocked(ctx, updates, nil, b.Sessions.ApplyTaskMetadataChanges)
}

func (b *FixtureMetadataBackend) updateMetadataLocked(ctx context.Context, updates []storage.TaskMetadataUpdate, verify func(map[string]json.RawMessage) error, save func(context.Context, []storage.LiveSessionChange, []map[string]json.RawMessage) error) (json.RawMessage, error) {
	projects, sessions := b.Sessions.MetadataSnapshot()
	paths := map[string]string{}
	for _, p := range projects {
		paths[p.ID] = p.Path
	}
	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	planContext := storage.TaskMetadataContext{Sessions: sessions, ProjectPaths: paths, Now: func() uint64 { return now }}
	plan, err := storage.PlanTaskMetadataBatch(planContext, updates)
	if err != nil {
		return nil, err
	}
	// Unrelated Boss residents must not prevent edits to ordinary tasks.
	// Keep managed targets and archive cascades under the Boss owner.
	for _, session := range sessions {
		var managed bool
		_ = json.Unmarshal(session["boss_managed"], &managed)
		if managed {
			var id string
			if b.AllowBossResidents && json.Unmarshal(session["id"], &id) == nil && !slices.Contains(plan.SavedIDs, id) && !slices.Contains(plan.CascadedIDs, id) {
				continue
			}
			return nil, errors.New("fixture daemon does not support Boss-managed tasks")
		}
	}
	ids := map[string]bool{}
	needsDetail := map[string]bool{}
	for _, update := range updates {
		if update.Edit.Kind() == "workspace" {
			needsDetail[update.SessionID] = true
		}
	}
	for _, id := range plan.SavedIDs {
		ids[id] = true
	}
	for _, id := range plan.CascadedIDs {
		ids[id] = true
	}
	originals := map[string]map[string]json.RawMessage{}
	columns := map[string]storage.SessionColumns{}
	initial := map[string]map[string]json.RawMessage{}
	for _, session := range sessions {
		var id string
		if json.Unmarshal(session["id"], &id) == nil {
			initial[id] = session
		}
	}
	for id := range ids {
		var loaded bool = true
		if raw, exists := initial[id]["detail_loaded"]; exists {
			_ = json.Unmarshal(raw, &loaded)
		}
		var session map[string]json.RawMessage
		var col storage.SessionColumns
		var err error
		if !loaded && !needsDetail[id] {
			session, col, err = b.Sessions.BeginColdSessionUpdate(ctx, id)
		} else {
			session, col, err = b.Sessions.BeginSessionUpdate(ctx, id)
		}
		if err != nil {
			return nil, err
		}
		if verify != nil && id == updates[0].SessionID {
			if err := verify(session); err != nil {
				return nil, err
			}
		}
		originals[id], columns[id] = session, col
	}
	// Replan against the admitted live state; the fixture serializes its only
	// metadata mutation path under mu and has no runtime mutation commands.
	_, sessions = b.Sessions.MetadataSnapshot()
	planContext.Sessions = sessions
	plan, err = storage.PlanTaskMetadataBatch(planContext, updates)
	if err != nil {
		return nil, err
	}
	removed := map[string]bool{}
	removals := make([]map[string]json.RawMessage, 0, len(plan.CascadedIDs))
	for _, id := range plan.CascadedIDs {
		snapshot, ok := originals[id]
		if !ok {
			return nil, storage.ErrSessionWriteConflict
		}
		removed[id] = true
		removals = append(removals, snapshot)
	}
	candidates := map[string]map[string]json.RawMessage{}
	for _, session := range plan.Sessions {
		var id string
		if json.Unmarshal(session["id"], &id) != nil {
			return nil, errors.New("invalid task identity")
		}
		candidates[id] = session
	}
	seen := map[string]bool{}
	changes := make([]storage.LiveSessionChange, 0, len(plan.SavedIDs))
	for _, id := range plan.SavedIDs {
		if seen[id] || removed[id] {
			continue
		}
		seen[id] = true
		original, ok := originals[id]
		if !ok {
			return nil, storage.ErrSessionWriteConflict
		}
		candidate, ok := candidates[id]
		if !ok {
			return nil, storage.ErrSessionWriteConflict
		}
		col, err := storage.TaskMetadataColumns(columns[id], candidate)
		if err != nil {
			return nil, err
		}
		changes = append(changes, storage.LiveSessionChange{Expected: original, Candidate: candidate, Columns: col})
	}
	commit := func() error { return save(ctx, changes, removals) }
	if b.Retire != nil && len(plan.CascadedIDs) > 0 {
		err = b.Retire(plan.CascadedIDs, commit)
	} else {
		err = commit()
	}
	if err != nil {
		return nil, err
	}
	reply := make([]map[string]json.RawMessage, 0, len(plan.SavedIDs))
	for _, id := range plan.SavedIDs {
		if removed[id] {
			continue
		}
		session, err := b.Sessions.Get(id)
		if err != nil {
			return nil, err
		}
		if session == nil {
			continue
		}
		reply = append(reply, fixtureMetadataProjection(session))
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "taskStateSaved", "sessions": reply}})
}

// saveTaskState remains fixture-only; production must coordinate Boss,
// terminals and the other service owners too.
func (b *FixtureMetadataBackend) saveTaskState(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if b.SaveGate == nil || b.Sessions == nil || b.Projectless == nil {
		return nil, errors.New("fixture task state save is unavailable")
	}
	input, err := storage.DecodeSessionSaveInput(request.Command)
	if err != nil {
		return nil, err
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	views := b.Hub.TaskViewsEnabled(transport.SubscriptionFromContext(ctx))
	var sessions []map[string]json.RawMessage
	err = b.SaveGate(func(active map[string]string, commit func([]string, func() error) error) error {
		prepare := b.Sessions.PrepareFixtureTaskStateSave
		if b.AllowBossResidents {
			prepare = b.Sessions.PrepareDesktopTaskStateSave
		}
		plan, err := prepare(ctx, input, views, active, b.Projectless, b.Blobs, now)
		if err != nil {
			return err
		}
		return commit(plan.CascadeIDs(), func() error {
			var err error
			sessions, err = b.Sessions.CommitFixtureTaskStateSave(ctx, plan)
			return err
		})
	})
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "taskStateSaved", "sessions": sessions}})
}

func fixtureMetadataProjection(session map[string]json.RawMessage) map[string]json.RawMessage {
	result := storage.ProjectLiveSession(session).Projection
	for _, key := range []string{"auto_title", "friend_peer_id", "friend_peer_name", "workspace", "side_chat_of", "spawn_group_root", "model", "pending_model_switch", "reasoning_effort", "service_tier", "context_window", "config_activation", "route_decision", "phase", "last_reply_at", "archived_at", "pinned_at", "dormant_at", "dormant_exempt_until", "landed_at", "work_activity", "planning", "runtime_event_cursor"} {
		if bytes.Equal(bytes.TrimSpace(result[key]), []byte("null")) {
			delete(result, key)
		}
	}
	for _, key := range []string{"auto_title_is_prompt", "antigravity_acp", "auto_route", "quarantined", "incognito", "agent_rename_allowed", "boss_managed"} {
		if bytes.Equal(bytes.TrimSpace(result[key]), []byte("false")) {
			delete(result, key)
		}
	}
	return result
}
