package providers

import "errors"

// Probe is the daemon's providerProbe payload, excluding the separately
// returned CLI version.
type Probe struct {
	Provider     string        `json:"provider"`
	Installed    bool          `json:"installed"`
	Path         *string       `json:"path"`
	Models       []Model       `json:"models"`
	AgentPresets []AgentPreset `json:"agent_presets"`
}

// FastProbeConfig describes the snapshot used for the cached, non-versioned
// probe. ShellLookup must resolve a miss using the daemon's captured login
// shell; an absent callback cannot be treated as proof of non-installation.
type FastProbeConfig struct {
	Environment SearchEnvironment
	CacheDir    string
	Translate   Translate
	ShellLookup func(provider, command string) (string, bool, error)
}

// ProviderCommands is the Rust provider cohort used by one shell lookup.
func ProviderCommands() []string {
	return []string{"agy", "amp", "claude", "codex", "copilot", "cursor-agent", "dsh", "devin", "droid", "fx", "opencode", "goose", "grok", "kimi", "muse", "omp", "pi"}
}

// CanonicalProvider validates a protocol provider name and resolves legacy aliases.
func CanonicalProvider(provider string) (string, bool) {
	canonical, _, ok := providerCommand(provider)
	return canonical, ok
}

func providerCommand(provider string) (string, string, bool) {
	switch provider {
	case "openCode2":
		return "openCode", "opencode", true
	case "openCode":
		return provider, "opencode", true
	case "antigravity":
		return provider, "agy", true
	case "cursor":
		return provider, "cursor-agent", true
	case "deepSeek":
		return provider, "dsh", true
	case "ohMyPi":
		return provider, "omp", true
	case "amp", "claude", "codex", "copilot", "devin", "droid", "fx", "goose", "grok", "kimi", "muse", "pi":
		return provider, provider, true
	default:
		return "", "", false
	}
}

// FastProbe returns the Rust daemon's cached probe without spawning provider
// processes. Callers remain responsible for refreshing shell state first.
func (c FastProbeConfig) FastProbe(provider string, binaryOverride *string) (Probe, error) {
	return c.probe(provider, binaryOverride, true)
}

// UncachedProbe is the discovery/version starting point: live Rust probes use
// fallback models without reading the cached catalog.
func (c FastProbeConfig) UncachedProbe(provider string, binaryOverride *string) (Probe, error) {
	return c.probe(provider, binaryOverride, false)
}

func (c FastProbeConfig) probe(provider string, binaryOverride *string, useCache bool) (Probe, error) {
	canonical, command, ok := providerCommand(provider)
	if !ok {
		return Probe{}, errors.New("unknown provider")
	}
	models, presets, _ := FallbackCatalog(canonical, c.Translate)
	if useCache {
		models = SelectCachedModels(c.CacheDir, canonical, models)
	}
	var path string
	var installed bool
	if binaryOverride != nil {
		path, installed = c.Environment.ResolveOverride(*binaryOverride)
	} else {
		path, installed = c.Environment.FindExecutable(command)
		if !installed {
			if c.ShellLookup == nil {
				return Probe{}, errors.New("shell provider lookup is unavailable")
			}
			var err error
			path, installed, err = c.ShellLookup(canonical, command)
			if err != nil {
				return Probe{}, err
			}
		}
	}
	probe := Probe{Provider: canonical, Installed: installed, Models: models, AgentPresets: presets}
	if installed {
		probe.Path = &path
	}
	return probe, nil
}
