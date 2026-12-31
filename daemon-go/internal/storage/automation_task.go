package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// CreateAutomationTask installs an ordinary task shell before provider launch.
// The caller owns the task lifecycle gate.
func (s *LiveSessions) CreateAutomationTask(ctx context.Context, run ExistingAutomationRun, project Project, register bool, workspace *string, now uint64) error {
	return s.createLocalTask(ctx, run.SessionID, run.Provider, run.Model, run.Name, project, register, workspace, now, nil)
}

// AgentChild binds the sender posture read during selection to the same
// durable request and source route when the child is inserted.
type AgentChild struct {
	ServiceTier, ContextWindow *string
	// ClientRequest is set only by the authenticated user RPC path.
	ClientRequest                                    bool
	Route                                            *RouteDecision
	Workspace                                        *string
	FirstPrompt                                      SubmittedPrompt
	ID, Provider, Model, Title, Sender, Mode, Effort string
	Parent                                           map[string]json.RawMessage
	Authorize                                        func(context.Context, *sql.Conn, string, string) error
}

func (child *AgentChild) verifyRequest(ctx context.Context, conn *sql.Conn) error {
	a, scoped := runtimeipc.IngressAuthorityFromContext(ctx)
	if child.ClientRequest && !scoped {
		if child.Sender == "" && (child.Mode != "autoAcceptEdits" || child.Parent != nil) {
			return errors.New("invalid senderless creation posture")
		}
		return nil
	}
	if child.ClientRequest || !scoped || !isDeferredAgentCreate(a.Request) || child.Sender == "" {
		return errors.New("agent creation authority unavailable")
	}
	return verifyPermissionOwner(ctx, conn, a, child.Sender)
}

// CheckAgentParent verifies the pending request before any checkout is
// created. Do not hold SQLite or the host controller across Git operations.
func (s *LiveSessions) CheckAgentParent(ctx context.Context, child AgentChild, authorize func(context.Context, *sql.Conn, string) error) error {
	if authorize == nil {
		return errors.New("agent creation authority unavailable")
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
	if err := child.verifyRequest(ctx, conn); err != nil || child.Sender == "" {
		return err
	}
	return authorize(ctx, conn, child.Sender)
}

func (s *LiveSessions) CreateAgentChild(ctx context.Context, child AgentChild, project Project, register bool, now uint64) error {
	return s.createLocalTask(ctx, child.ID, child.Provider, child.Model, child.Title, project, register, child.Workspace, now, &child)
}

func (s *LiveSessions) createLocalTask(ctx context.Context, id, provider, selectedModel, title string, project Project, register bool, workspace *string, now uint64, child *AgentChild) error {
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
	mode := "ask"
	var root, effort *string
	if child != nil {
		if child.Authorize == nil {
			return errors.New("agent creation authority unavailable")
		}
		if err := child.verifyRequest(ctx, conn); err != nil {
			return err
		}
		mode = child.Mode
		if child.Sender != "" {
			s.mu.Lock()
			parent := s.sessions[child.Sender]
			valid := parent != nil && sessionDetailLoaded(parent) && !metadataBool(parent, "boss_managed") && !metadataBool(parent, "quarantined") && !metadataBool(parent, "incognito") && !metadataBool(parent, "sandboxed")
			for _, key := range []string{"runtime_mode", "environment", "sandboxed", "provider", "model", "reasoning_effort", "service_tier", "context_window", "spawn_group_root"} {
				if !bytes.Equal(parent[key], child.Parent[key]) {
					valid = false
				}
			}
			mode = metadataString(parent, "runtime_mode")
			environment := metadataString(parent, "environment")
			group := metadataString(parent, "spawn_group_root")
			s.mu.Unlock()
			if !valid || mode != child.Mode || (environment != "" && environment != "local") {
				return errors.New("agent sender posture changed or is unsupported")
			}
			if group == "" {
				group = child.Sender
			}
			root = &group
		}
		if child.Effort != "" {
			effort = &child.Effort
		}
	}
	inserted := false
	if register {
		// Another automation or desktop save may already have registered
		// this canonical path while the provider workspace was prepared.
		var existingID string
		err := conn.QueryRowContext(ctx, `SELECT id FROM projects WHERE path=? AND friend_peer_id IS NULL ORDER BY position LIMIT 1`, project.Path).Scan(&existingID)
		switch {
		case err == nil:
			project.ID = existingID
		case errors.Is(err, sql.ErrNoRows):
			_, err = conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at,temporary,starred,submissions_enabled)
				VALUES(?,?,?,(SELECT COALESCE(MAX(position)+1,0) FROM projects),?,0,0,0)`,
				project.ID, project.Name, project.Path, project.CreatedAt)
			if err != nil {
				return err
			}
			inserted = true
		default:
			return err
		}
	} else {
		var path string
		if err := conn.QueryRowContext(ctx, "SELECT path FROM projects WHERE id=? AND friend_peer_id IS NULL", project.ID).Scan(&path); err != nil {
			return err
		}
		if path != project.Path {
			return errors.New("automation project changed before task creation")
		}
	}
	var model *string
	if selectedModel != "" {
		model = &selectedModel
	}
	options := map[string]any{"mode": mode, "model": model}
	if effort != nil {
		options["reasoningEffort"] = *effort
	}
	if child != nil {
		if child.ServiceTier != nil {
			options["serviceTier"] = *child.ServiceTier
		}
		if child.ContextWindow != nil {
			options["contextWindow"] = *child.ContextWindow
		}
	}
	configuration := map[string]any{"type": "configuration", "configuration": map[string]any{"provider": provider, "options": options}, "auto_route": false}
	if child != nil && child.Route != nil {
		configuration["route_decision"] = child.Route
	}
	config, err := json.Marshal(configuration)
	if err != nil {
		return err
	}
	configText := string(config)
	columns := SessionColumns{ID: id, ProjectID: project.ID, Title: title, Provider: provider, Model: model,
		Status: "idle", CreatedAt: now, UpdatedAt: now, TaskConfiguration: &configText, Workspace: workspace, SpawnGroupRoot: root, ReasoningEffort: effort}
	shell, err := ProjectSession(columns)
	if err != nil {
		return err
	}
	if child != nil {
		shell["runtime_mode"] = mode
	}
	delete(shell, "detail_loaded")
	raw, err := json.Marshal(shell)
	if err != nil {
		return err
	}
	var snapshot sessionFields
	if err := json.Unmarshal(raw, &snapshot); err != nil {
		return err
	}
	if child != nil {
		sender := child.FirstPrompt.SentByTask
		if (sender == nil) != (child.Sender == "") || (sender != nil && *sender != child.Sender) {
			return errors.New("missing agent task sender")
		}
		columns, snapshot, err = projectPromptSubmission(columns, snapshot, child.FirstPrompt, now, now*1000)
		if err != nil {
			return err
		}
	}
	prepared, err := PrepareIndexedNewSessionWrite(columns, snapshot)
	if err != nil {
		return err
	}
	if err := prepared.Write(ctx, conn); err != nil {
		return err
	}
	if child != nil && child.Sender != "" {
		if err := child.Authorize(ctx, conn, child.Sender, id); err != nil {
			return err
		}
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		return err
	}
	if err := conn.Close(); err != nil {
		return err
	}
	if inserted {
		s.mu.Lock()
		s.projects = append(s.projects, cloneProject(project))
		s.mu.Unlock()
	}
	return s.publishCommittedSessionLocked(context.WithoutCancel(ctx), id, false)
}
