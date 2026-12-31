package backend

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// Route a child with the same classifier, fallback and decision log as
// routeTask. Only installed, enabled providers enter the candidate list.
func (b *CandidateSettingsBackend) routeAgentChild(ctx context.Context, project, prompt string) (storage.RouteDecision, error) {
	var empty storage.RouteDecision
	if b.PlanProviders == nil || b.PlanProviders.Sessions == nil || b.Read == nil {
		return empty, errors.New("agent routing is unavailable")
	}
	raw, err := b.Read()
	if err != nil {
		return empty, err
	}
	var settings struct {
		Disabled  []string          `json:"disabled_providers"`
		Overrides map[string]string `json:"provider_binary_overrides"`
	}
	if err := json.Unmarshal(raw, &settings); err != nil {
		return empty, err
	}
	disabled := map[string]bool{}
	for _, name := range settings.Disabled {
		p, _ := providers.CanonicalProvider(name)
		disabled[p] = true
	}
	input := routeInput{Prompt: &prompt}
	if name := filepath.Base(project); name != "." && name != string(filepath.Separator) {
		input.Project = &name
	}
	for _, provider := range agentProviderOrder {
		if disabled[provider] {
			continue
		}
		var override *string
		if value, ok := settings.Overrides[provider]; ok {
			override = &value
		}
		cfg, _, err := b.PlanProviders.probeConfiguration(ctx, override != nil && fixtureAbsoluteOverride(*override))
		if err != nil {
			continue
		}
		probe, err := cfg.FastProbe(provider, override)
		if err != nil || probe.Path == nil {
			continue
		}
		c := routeCandidate{Provider: provider}
		for _, m := range probe.Models {
			c.Models = append(c.Models, m.ID)
		}
		input.Candidates = append(input.Candidates, c)
	}
	if err := ctx.Err(); err != nil {
		return empty, err
	}
	_, sessions := b.PlanProviders.Sessions.CatalogSnapshot()
	var last uint64
	for _, session := range sessions {
		row := session.Projection
		var at uint64
		var hidden bool
		var target storage.RouteTarget
		_ = json.Unmarshal(row["incognito"], &hidden)
		if hidden || json.Unmarshal(row["updated_at"], &at) != nil || at < last || json.Unmarshal(row["provider"], &target.Provider) != nil || disabled[target.Provider] {
			continue
		}
		_ = json.Unmarshal(row["model"], &target.Model)
		_ = json.Unmarshal(row["reasoning_effort"], &target.Effort)
		input.Last = &target
		last = at
	}
	return b.decideRoute(ctx, input, raw)
}

// Explicit traits are passed through, including ids absent from a stale
// catalog. Only inherited traits are constrained by a model change.
func agentTrait(explicit *string, inherited string, options []providers.ModelOption, fallback *string) string {
	if explicit != nil {
		value := strings.TrimSpace(*explicit)
		if value == "default" {
			return ""
		}
		return value
	}
	if inherited == "" || len(options) == 0 {
		return inherited
	}
	for _, option := range options {
		if option.ID == inherited {
			return inherited
		}
	}
	if fallback != nil {
		return *fallback
	}
	return ""
}

func applyChildTraits(selection childSelection, child *storage.AgentChild, models []providers.Model) error {
	model := providers.CatalogSelection(models, child.Provider, child.Model)
	if model == nil {
		model = &providers.Model{}
	}
	var parentProvider string
	_ = json.Unmarshal(child.Parent["provider"], &parentProvider)
	inherited := func(name string) string {
		var value string
		if child.Provider == parentProvider {
			_ = json.Unmarshal(child.Parent[name], &value)
		}
		return value
	}
	effort := strings.ToLower(strings.TrimSpace(inherited("reasoning_effort")))
	effort = strings.NewReplacer("_", "-", " ", "-").Replace(effort)
	if effort == "extra-high" {
		effort = "xhigh"
	}
	explicit := selection.ReasoningEffort
	if explicit == nil && child.Route != nil {
		explicit = child.Route.Target.Effort
	}
	child.Effort = agentTrait(explicit, effort, model.ReasoningEfforts, model.DefaultReasoningEffort)
	tier := agentTrait(selection.ServiceTier, inherited("service_tier"), model.ServiceTiers, model.DefaultServiceTier)
	window := agentTrait(selection.ContextWindow, inherited("context_window"), model.ContextWindows, model.DefaultContextWindow)
	child.ServiceTier, child.ContextWindow = nil, nil
	if tier != "" {
		child.ServiceTier = &tier
	}
	if window != "" {
		child.ContextWindow = &window
	}
	if !storage.ValidStableTier(child.Provider, child.ServiceTier) || !storage.ValidStableWindow(child.Provider, &child.Model, child.ContextWindow) {
		return errors.New("unsupported agent service tier or context window")
	}
	return nil
}

// ResolveBossSelection runs after summon deduplication. Persist a concrete model
// for capacity accounting while keeping the fingerprint of the original request.
func (b *StableRuntimeBackend) ResolveBossSelection(ctx context.Context, supervisor, project string, request BossSummonRequest) (storage.AgentChild, error) {
	var child storage.AgentChild
	parent, err := b.Sessions.Hydrate(ctx, supervisor)
	if err != nil {
		return child, err
	}
	if err = inheritAgentSelection(&child, childSelection{Provider: request.Provider, Model: request.Model}, parent); err != nil {
		return child, err
	}
	if request.WorkGoal == "assistant" {
		child.Mode = "ask"
	}
	var settings *CandidateSettingsBackend
	if b.createAgentTask != nil {
		settings = b.createAgentTask.settings
	}
	if child.Model == "auto" {
		if settings == nil {
			return child, errors.New("agent routing is unavailable")
		}
		decision, err := settings.routeAgentChild(ctx, project, request.Prompt)
		if err != nil {
			return child, err
		}
		child.Route = &decision
		child.Provider = decision.Target.Provider
		child.Model = ""
		if decision.Target.Model != nil {
			child.Model = *decision.Target.Model
		}
	}
	if !storage.StableProviderSupported(child.Provider) {
		return child, errors.New("Boss summon requires a supported provider")
	}
	if err = storage.ValidateStableProviderMode(child.Provider, child.Mode); err != nil {
		return child, err
	}
	return resolveBossTraits(child, request, b.employeeModels(child.Provider))
}

func (b *StableRuntimeBackend) employeeModels(provider string) []providers.Model {
	var settings *CandidateSettingsBackend
	if b.createAgentTask != nil {
		settings = b.createAgentTask.settings
	}
	models, _, _ := providers.FallbackCatalog(provider, nil)
	if settings != nil && settings.PlanProviders != nil && settings.PlanProviders.Config.CacheDir != "" {
		models = providers.SelectCachedModels(settings.PlanProviders.Config.CacheDir, provider, models)
	}
	return models
}

func resolveBossTraits(child storage.AgentChild, request BossSummonRequest, models []providers.Model) (storage.AgentChild, error) {
	model := providers.CatalogSelection(models, child.Provider, child.Model)
	if child.Model == "" {
		if model == nil || model.ID == "" {
			return child, errors.New("could not resolve a concrete model — pass model explicitly")
		}
		child.Model = model.ID
	}
	if model != nil && len(model.ReasoningEfforts) > 0 && request.ReasoningEffort != nil {
		effort := strings.TrimSpace(*request.ReasoningEffort)
		if effort != "" && effort != "default" && agentTrait(nil, effort, model.ReasoningEfforts, nil) == "" {
			return child, errors.New("reasoning effort is not supported by the selected model")
		}
	}
	selection := childSelection{ReasoningEffort: request.ReasoningEffort, ServiceTier: request.ServiceTier}
	err := applyChildTraits(selection, &child, models)
	return child, err
}
