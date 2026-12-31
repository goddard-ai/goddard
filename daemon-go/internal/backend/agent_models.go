package backend

import (
	"cmp"
	"context"
	"encoding/json"
	"errors"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func nativeModelProvider(model string) string {
	id := strings.ToLower(strings.TrimSpace(model))
	for _, pair := range [][2]string{
		{"claude", "claude"}, {"gpt", "codex"}, {"codex", "codex"}, {"o1", "codex"}, {"o3", "codex"}, {"o4", "codex"},
		{"grok", "grok"}, {"deepseek", "deepSeek"}, {"kimi", "kimi"}, {"moonshot", "kimi"}, {"swe", "devin"}, {"devin", "devin"}, {"composer", "cursor"}, {"gemini", "antigravity"},
	} {
		if strings.HasPrefix(id, pair[0]) {
			return pair[1]
		}
	}
	return ""
}

func (b *CandidateSettingsBackend) agentModelOptions(ctx context.Context) (json.RawMessage, error) {
	if b.Read == nil || b.PlanProviders == nil || b.PlanProviders.Sessions == nil {
		return nil, errors.New("agent model history is unavailable")
	}
	raw, err := b.Read()
	if err != nil {
		return nil, err
	}
	var settings struct {
		Enabled  bool     `json:"agent_tools_enabled"`
		Disabled []string `json:"disabled_providers"`
	}
	if err = json.Unmarshal(raw, &settings); err != nil {
		return nil, err
	}
	if !settings.Enabled {
		return nil, errors.New("agent session commands are disabled on this daemon")
	}
	uses, err := b.PlanProviders.Sessions.SessionModelUses()
	if err != nil {
		return nil, err
	}
	_, evalErr := b.resolveEvalConfig(ctx, raw, nil)
	options := agentModelHistory(uses, settings.Disabled, evalErr == nil)
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentModelOptions", "options": options}})
}

var agentProviderOrder = []string{"antigravity", "amp", "claude", "codex", "copilot", "cursor", "deepSeek", "devin", "droid", "fx", "openCode", "goose", "grok", "kimi", "muse", "ohMyPi", "pi"}

func agentModelHistory(uses []storage.SessionModelUse, disabled []string, auto bool) []storage.SessionModelUse {
	skip := map[string]bool{}
	for _, name := range disabled {
		p, _ := providers.CanonicalProvider(name)
		skip[p] = true
	}
	type key struct{ provider, model string }
	type record struct {
		option   storage.SessionModelUse
		traitsAt uint64
	}
	entries := map[key]record{}
	for _, use := range uses {
		p, ok := providers.CanonicalProvider(use.Provider)
		if !ok || skip[p] {
			continue
		}
		k := key{p, use.Model}
		r := entries[k]
		r.option.Provider = p
		r.option.Model = use.Model
		r.option.Updated = max(use.Updated, r.option.Updated)
		if use.Updated >= r.traitsAt && (use.Effort != nil || use.Tier != nil || use.Window != nil) {
			r.traitsAt = use.Updated
			r.option.Effort, r.option.Tier, r.option.Window = use.Effort, use.Tier, use.Window
		}
		entries[k] = r
	}
	options := make([]storage.SessionModelUse, 0, len(entries)+1)
	for _, r := range entries {
		options = append(options, r.option)
	}
	// Rust breaks ties in ProviderKind declaration order.

	slices.SortFunc(options, func(a, b storage.SessionModelUse) int {
		an, bn := nativeModelProvider(a.Model) == a.Provider, nativeModelProvider(b.Model) == b.Provider
		if an != bn {
			if an {
				return -1
			}
			return 1
		}
		return cmp.Or(cmp.Compare(b.Updated, a.Updated), cmp.Compare(slices.Index(agentProviderOrder, a.Provider), slices.Index(agentProviderOrder, b.Provider)), cmp.Compare(a.Model, b.Model))
	})
	if auto {
		options = slices.Insert(options, 0, storage.SessionModelUse{Model: "auto"})
	}
	return options
}
