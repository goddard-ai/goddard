package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// CatalogSnapshot is a detached view captured from the live task and Boss
// state. Employee selections include active employees only; ManagedIDs also
// includes Boss chat, retired employees and planning sessions.
type CatalogSnapshot struct {
	Projects        []storage.Project
	Sessions        []map[string]json.RawMessage
	BossProjectID   string
	ManagedIDs      map[string]bool
	Employees       map[string]EmployeeSelection
	DefaultCWD      string
	ProjectlessRoot *string
}

// CatalogBackend implements loadTaskState for an experimental daemon. Prepare
// must perform the daemon's archive purge and start its scratch and detail
// sweeps. Snapshot must return detached, ordered live state after that work.
// Neither the Go Boss service nor those maintenance operations exist yet.
type CatalogBackend struct {
	Prepare  func(context.Context) error
	Snapshot func(context.Context) (CatalogSnapshot, error)
	Fallback transport.RequestBackend
}

func (b *CatalogBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil || bytes.Equal(bytes.TrimSpace(fields["type"]), []byte("null")) {
		return nil, errors.New("invalid command type")
	}
	if kind != "loadTaskState" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if b.Prepare == nil || b.Snapshot == nil {
		return nil, errors.New("task catalog backend is not initialized")
	}
	if err := b.Prepare(ctx); err != nil {
		return nil, err
	}
	snapshot, err := b.Snapshot(ctx)
	if err != nil {
		return nil, err
	}
	projects := make([]storage.Project, 0, len(snapshot.Projects))
	for _, project := range snapshot.Projects {
		if project.ID != snapshot.BossProjectID {
			projects = append(projects, project)
		}
	}
	sessions := make([]map[string]json.RawMessage, 0, len(snapshot.Sessions))
	for _, session := range snapshot.Sessions {
		var id string
		if json.Unmarshal(session["id"], &id) != nil {
			return nil, errors.New("invalid session identity")
		}
		var managed bool
		_ = json.Unmarshal(session["boss_managed"], &managed)
		if !sessionStarted(session) && !managed && !snapshot.ManagedIDs[id] {
			continue
		}
		projected := sessionListProjection(session)
		if employee, exists := snapshot.Employees[id]; exists {
			project := BossProjection(func(context.Context, string) (*EmployeeSelection, error) { return &employee, nil })
			projected, err = project(ctx, id, projected)
			if err != nil {
				return nil, err
			}
		}
		sessions = append(sessions, projected)
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "taskState", "projects": projects, "sessions": sessions, "defaultCwd": snapshot.DefaultCWD, "projectlessRoot": snapshot.ProjectlessRoot}})
}

func sessionStarted(session map[string]json.RawMessage) bool {
	var loaded bool = true
	if raw, exists := session["detail_loaded"]; exists {
		_ = json.Unmarshal(raw, &loaded)
	}
	if !loaded {
		return true
	}
	for _, key := range []string{"turns", "messages"} {
		var items []json.RawMessage
		if json.Unmarshal(session[key], &items) == nil && len(items) > 0 {
			return true
		}
	}
	raw, exists := session["provider_cursor"]
	return exists && !bytes.Equal(bytes.TrimSpace(raw), []byte("null"))
}

func sessionListProjection(session map[string]json.RawMessage) map[string]json.RawMessage {
	result := make(map[string]json.RawMessage)
	for _, key := range []string{"id", "metadata_revision", "history_generation", "title", "auto_title", "auto_title_is_prompt", "project_id", "friend_peer_id", "friend_peer_name", "workspace", "side_chat_of", "spawn_group_root", "provider", "antigravity_acp", "model", "pending_model_switch", "runtime_mode", "reasoning_effort", "service_tier", "context_window", "config_activation", "auto_route", "route_decision", "phase", "status", "created_at", "updated_at", "last_reply_at", "archived_at", "pinned_at", "dormant_at", "dormant_exempt_until", "quarantined", "landed_at", "work_activity", "incognito", "agent_rename_allowed", "boss_managed", "planning", "runtime_event_cursor"} {
		if value, exists := session[key]; exists {
			result[key] = append(json.RawMessage(nil), value...)
		}
	}
	var environment string
	_ = json.Unmarshal(session["environment"], &environment)
	var sandboxed bool
	_ = json.Unmarshal(session["sandboxed"], &sandboxed)
	if (environment == "" || environment == "local") && sandboxed {
		environment = "sandbox"
	}
	if environment != "" && environment != "local" {
		result["environment"], _ = json.Marshal(environment)
	}
	result["provider_cursor"] = json.RawMessage("null")
	var incognito bool
	_ = json.Unmarshal(session["incognito"], &incognito)
	if incognito {
		if raw, exists := session["provider_cursor"]; exists {
			result["provider_cursor"] = append(json.RawMessage(nil), raw...)
		}
	}
	result["messages"], result["transcript_blocks"], result["turns"] = json.RawMessage("[]"), json.RawMessage("[]"), json.RawMessage("[]")
	result["detail_loaded"] = json.RawMessage("false")
	return result
}
