package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type agentTaskCreator struct {
	gate     *boss.PromptAuthorityGate
	settings *CandidateSettingsBackend
}

type childSelection struct {
	Provider, Model, ReasoningEffort, ServiceTier, ContextWindow, Title *string
	Project, Workspace, Prompt                                          string
	BaseBranch                                                          *string
}

func selectAgentChild(raw json.RawMessage, parent map[string]json.RawMessage) (childSelection, storage.AgentChild, error) {
	var selection childSelection
	var child storage.AgentChild
	fields, err := exactObject(raw, "type", "provider", "model", "project", "workspace", "baseBranch", "prompt", "title", "reasoningEffort", "serviceTier", "contextWindow")
	if err != nil {
		return selection, child, err
	}
	// Decode only exact wire names. encoding/json otherwise also accepts
	// differently cased keys, unlike the Rust command decoder.
	raw, err = json.Marshal(fields)
	if err != nil {
		return selection, child, err
	}
	if json.Unmarshal(raw, &selection) != nil || strings.TrimSpace(selection.Prompt) == "" || !filepath.IsAbs(selection.Project) || selection.Workspace != "local" {
		return selection, child, errors.New("agent creation requires a local workspace, absolute project and prompt")
	}
	child.Title = "New task"
	if selection.Title != nil {
		child.Title = strings.TrimSpace(*selection.Title)
		if child.Title == "" {
			return selection, child, errors.New("agent task titles cannot be empty")
		}
	}
	read := func(key string) string { var v string; _ = json.Unmarshal(parent[key], &v); return v }
	child.Mode = read("runtime_mode")
	var environment string
	if raw := parent["environment"]; len(raw) > 0 && json.Unmarshal(raw, &environment) != nil {
		return selection, child, errors.New("invalid agent task environment")
	}
	var sandboxed bool
	if raw := parent["sandboxed"]; len(raw) > 0 && json.Unmarshal(raw, &sandboxed) != nil {
		return selection, child, errors.New("invalid agent sandbox setting")
	}
	if !validRuntimeMode(child.Mode) || child.Mode == "plan" || sandboxed || (environment != "" && environment != "local") {
		return selection, child, errors.New("unsupported agent task access mode or environment")
	}
	provider := read("provider")
	if selection.Provider != nil {
		provider = *selection.Provider
	}
	var ok bool
	child.Provider, ok = providers.CanonicalProvider(provider)
	if !ok {
		return selection, child, errors.New("invalid agent task provider")
	}
	option := func(request *string, key string) string {
		if request == nil {
			if child.Provider == read("provider") {
				return read(key)
			}
			return ""
		}
		v := strings.TrimSpace(*request)
		if v == "default" {
			return ""
		}
		return v
	}
	child.Model = option(selection.Model, "model")
	child.Effort = option(selection.ReasoningEffort, "reasoning_effort")
	if child.Model == "auto" || option(selection.ServiceTier, "service_tier") != "" || option(selection.ContextWindow, "context_window") != "" {
		return selection, child, errors.New("unsupported agent task routing, service tier or context window")
	}
	child.Parent = parent
	child.Sender = read("id")
	return selection, child, nil
}

func (c *agentTaskCreator) persist(ctx context.Context, live *storage.LiveSessions, child storage.AgentChild, project storage.Project, register bool, now uint64) error {
	if !c.settings.mu.TryLock() {
		return errors.New("settings are changing, retry agent creation")
	}
	defer c.settings.mu.Unlock()
	raw, err := c.settings.Read()
	if err != nil {
		return err
	}
	var settings struct {
		Enabled bool `json:"agent_tools_enabled"`
	}
	if json.Unmarshal(raw, &settings) != nil || !settings.Enabled {
		return errors.New("agent session commands are disabled on this daemon")
	}
	lease, err := c.gate.TryObserve()
	if err != nil {
		return err
	}
	defer lease.Close()
	child.Authorize = lease.AuthorizeLocalPrompt
	return live.CreateAgentChild(ctx, child, project, register, now)
}

func (b *StableRuntimeBackend) createChild(ctx context.Context, request transport.Request, sender string) (json.RawMessage, error) {
	if b.createAgentTask == nil || !request.DeferredIngress || !request.StableIngress || sender == "" || sender != request.SessionID || b.AgentAskEnabled == nil || !b.AgentAskEnabled() {
		return nil, errors.New("agent creation requires an enabled task credential")
	}
	leave, err := b.IdleGate.Enter()
	if err != nil {
		return nil, err
	}
	defer leave()
	parent, columns, err := b.Sessions.BeginSessionUpdate(ctx, sender)
	if err != nil {
		return nil, err
	}
	if columns.BossManaged || columns.ArchivedAt != nil || columns.FriendPeerID != nil {
		return nil, errors.New("agent task sender is unavailable")
	}
	selection, child, err := selectAgentChild(request.Command, parent)
	if err != nil {
		return nil, err
	}
	if b.Start.ValidateLaunch != nil {
		if err := b.Start.ValidateLaunch(child.Provider); err != nil {
			return nil, err
		}
	}
	binary, err := b.ResolveForkBinary(ctx, child.Provider)
	if err != nil {
		return nil, err
	}
	now := uint64(time.Now().Unix())
	project, register, err := b.resolveTaskProject(selection.Project, now)
	if err != nil {
		return nil, err
	}
	if register {
		git, ok, err := repoGit(ctx, project.Path, "rev-parse", "--absolute-git-dir")
		if err != nil {
			return nil, err
		}
		if ok {
			common, err := gitCommonDir(ctx, project.Path)
			if err != nil {
				return nil, err
			}
			if common == nil || canonicalBranchPath(git) != *common {
				return nil, errors.New("only primary checkouts can be registered as projects")
			}
		}
	}
	var parsed parsedStablePrompt
	parsed.mode = child.Mode
	parsed.prompt.Message = selection.Prompt
	parsed.prompt.SentByTask = &sender
	parsed.input = selection.Prompt
	for _, id := range []*string{&child.ID, &parsed.prompt.MessageID, &parsed.prompt.TurnID} {
		*id, err = runtimeUUID()
		if err != nil {
			return nil, err
		}
	}
	child.FirstPrompt = parsed.prompt
	release, err := b.LockBossTaskLifecycles(ctx, child.ID)
	if err != nil {
		return nil, err
	}
	defer release()
	if err := b.createAgentTask.persist(ctx, b.Sessions, child, project, register, now); err != nil {
		return nil, err
	}
	b.Hub.BroadcastTaskStateChanged(nil)
	row, created, err := b.Sessions.BeginSessionUpdate(ctx, child.ID)
	if err == nil {
		err = b.startSavedRuntime(ctx, child.ID, row, created, binary, false)
	}
	if err != nil {
		return nil, fmt.Errorf("created task %s could not start: %w", child.ID, err)
	}
	b.mu.Lock()
	route := b.routes[child.ID]
	b.mu.Unlock()
	if route == nil {
		return nil, fmt.Errorf("created task %s detached before its first prompt", child.ID)
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	if _, err = b.handlePrompt(ctx, child.ID, route.runtime, route, request, "prompt", &parsed, false, false); err != nil {
		return nil, fmt.Errorf("created task %s could not submit its first prompt: %w", child.ID, err)
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentSessionCreated", "sessionId": child.ID}})
}
