package backend

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"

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
