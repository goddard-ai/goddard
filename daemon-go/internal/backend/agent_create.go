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
	if json.Unmarshal(raw, &selection) != nil || strings.TrimSpace(selection.Prompt) == "" || !filepath.IsAbs(selection.Project) || (selection.Workspace != "local" && selection.Workspace != "worktree") {
		return selection, child, errors.New("agent creation requires a local or worktree workspace, absolute project and prompt")
	}
	if selection.Workspace == "worktree" {
		if selection.BaseBranch == nil {
			return selection, child, errors.New("worktree sessions require a base branch")
		}
		base := strings.TrimSpace(*selection.BaseBranch)
		if base == "" || strings.HasPrefix(base, "-") || strings.ContainsRune(base, 0) {
			return selection, child, errors.New("invalid worktree base branch")
		}
		selection.BaseBranch = &base
	}
	child.Title = "New task"
	if selection.Title != nil {
		child.Title = strings.TrimSpace(*selection.Title)
		if child.Title == "" {
			return selection, child, errors.New("agent task titles cannot be empty")
		}
	}
	err = inheritAgentSelection(&child, selection, parent)
	return selection, child, err
}

func inheritAgentSelection(child *storage.AgentChild, selection childSelection, parent map[string]json.RawMessage) error {
	read := func(key string) string { var v string; _ = json.Unmarshal(parent[key], &v); return v }
	child.Mode = read("runtime_mode")
	if parent == nil {
		child.Mode = "autoAcceptEdits"
	}
	var environment string
	if raw := parent["environment"]; len(raw) > 0 && json.Unmarshal(raw, &environment) != nil {
		return errors.New("invalid agent task environment")
	}
	var sandboxed bool
	if raw := parent["sandboxed"]; len(raw) > 0 && json.Unmarshal(raw, &sandboxed) != nil {
		return errors.New("invalid agent sandbox setting")
	}
	if !validRuntimeMode(child.Mode) || child.Mode == "plan" || sandboxed || (environment != "" && environment != "local") {
		return errors.New("unsupported agent task access mode or environment")
	}
	provider := read("provider")
	if selection.Provider != nil {
		provider = *selection.Provider
	}
	var ok bool
	if parent == nil && selection.Provider == nil {
		if selection.Model == nil || strings.TrimSpace(*selection.Model) != "auto" {
			return errors.New("`provider` is required when no sending task is known to inherit from")
		}
	} else {
		child.Provider, ok = providers.CanonicalProvider(provider)
		if !ok {
			return errors.New("invalid agent task provider")
		}
	}
	if selection.Model != nil {
		child.Model = strings.TrimSpace(*selection.Model)
		if child.Model == "default" {
			child.Model = ""
		}
		if child.Model == "auto" && selection.Provider != nil {
			return errors.New("automatic routing requires omitting the provider")
		}
	} else if child.Provider == read("provider") {
		child.Model = read("model")
	}
	child.Parent = parent
	child.Sender = read("id")
	return nil
}

func (c *agentTaskCreator) withAuthority(work func(*boss.PromptAuthorityLease) error) error {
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
	return work(lease)
}

func (b *StableRuntimeBackend) createChild(ctx context.Context, request transport.Request, sender string) (json.RawMessage, error) {
	client := sender == "" && !request.StableIngress && !request.DeferredIngress
	scoped := sender != "" && request.DeferredIngress && request.StableIngress && sender == request.SessionID
	if b.createAgentTask == nil || (!client && !scoped) || b.AgentAskEnabled == nil || !b.AgentAskEnabled() {
		return nil, errors.New("agent creation requires an enabled task credential")
	}
	leave, err := b.IdleGate.Enter()
	if err != nil {
		return nil, err
	}
	defer leave()
	if client && request.SessionID != nilTask && b.Sessions.HasSession(request.SessionID) {
		sender = request.SessionID
	}
	var parent map[string]json.RawMessage
	if sender != "" {
		var columns storage.SessionColumns
		parent, columns, err = b.Sessions.BeginSessionUpdate(ctx, sender)
		if err != nil {
			return nil, err
		}
		if columns.BossManaged || columns.ArchivedAt != nil || columns.FriendPeerID != nil {
			return nil, errors.New("agent task sender is unavailable")
		}
	}
	selection, child, err := selectAgentChild(request.Command, parent)
	child.ClientRequest = client
	if err != nil {
		return nil, err
	}
	now := uint64(time.Now().Unix())
	project, register, err := b.resolveTaskProject(selection.Project, now)
	if err != nil {
		return nil, err
	}
	if child.Model == "auto" {
		if err := b.createAgentTask.withAuthority(func(lease *boss.PromptAuthorityLease) error {
			return b.Sessions.CheckAgentParent(ctx, child, lease.AuthorizeLocalParent)
		}); err != nil {
			return nil, err
		}
		decision, err := b.createAgentTask.settings.routeAgentChild(ctx, project.Path, selection.Prompt)
		if err != nil {
			return nil, err
		}
		child.Route = &decision
		child.Provider = decision.Target.Provider
		child.Model = ""
		if decision.Target.Model != nil {
			child.Model = *decision.Target.Model
		}
	}
	probe := b.createAgentTask.settings.PlanProviders
	if probe == nil {
		return nil, errors.New("provider catalog unavailable")
	}
	models, _, _ := providers.FallbackCatalog(child.Provider, probe.Config.Translate)
	models = providers.SelectCachedModels(probe.Config.CacheDir, child.Provider, models)
	if err := applyChildTraits(selection, &child, models); err != nil {
		return nil, err
	}
	if b.Start == nil || b.ResolveForkBinary == nil {
		return nil, errors.New("agent runtime unavailable")
	}
	if err := storage.ValidateStableProviderMode(child.Provider, child.Mode); err != nil {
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
	if sender != "" {
		parsed.prompt.SentByTask = &sender
	}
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
	if err := b.persistChild(ctx, child, selection, project, register, now); err != nil {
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

func (b *StableRuntimeBackend) persistChild(ctx context.Context, child storage.AgentChild, selection childSelection, project storage.Project, register bool, now uint64) error {
	var checkout string
	if selection.Workspace == "worktree" {
		err := b.createAgentTask.withAuthority(func(lease *boss.PromptAuthorityLease) error {
			return b.Sessions.CheckAgentParent(ctx, child, lease.AuthorizeLocalParent)
		})
		if err != nil {
			return err
		}
		created, err := createWorkspaceWorktree(ctx, project.Path, nil, selection.BaseBranch, false, nil)
		if err != nil {
			return err
		}
		raw, err := json.Marshal(map[string]string{"kind": "worktree", "path": created.Path, "name": created.Name, "baseBranch": *selection.BaseBranch})
		if err != nil {
			return err
		}
		saved := string(raw)
		child.Workspace = &saved
		checkout = created.Path
	}
	err := b.createAgentTask.withAuthority(func(lease *boss.PromptAuthorityLease) error {
		child.Authorize = lease.AuthorizeLocalPrompt
		return b.Sessions.CreateAgentChild(ctx, child, project, register, now)
	})
	if err != nil {
		if checkout != "" {
			return fmt.Errorf("created worktree %q requires reconciliation: %w", checkout, err)
		}
		return err
	}
	return nil
}
