package backend

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// FixtureProviderProbeBackend exposes cached and version probes and the live
// model discovery paths implemented by the experimental daemon.
type FixtureProviderProbeBackend struct {
	DataDir      string
	Hub          *transport.Hub
	Sessions     *storage.LiveSessions
	ReadSettings func() ([]byte, error)
	Config       providers.FastProbeConfig
	Shell        *ProviderShellOwner
	Fallback     transport.RequestBackend
}

func (b *FixtureProviderProbeBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	header, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(header["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if (kind == "sandboxAuthStatus" || kind == "sandboxSignIn") && b.DataDir != "" {
		if agent != "" {
			return nil, errors.New("sandbox authentication requires user authority")
		}
		fields, err := exactObject(request.Command, "type", "provider")
		if err != nil {
			return nil, err
		}
		var provider string
		if json.Unmarshal(fields["provider"], &provider) != nil {
			return nil, errors.New("invalid provider")
		}
		if kind == "sandboxSignIn" {
			return b.sandboxSignIn(ctx, provider)
		}
		signedIn, err := providers.SandboxSignedIn(b.DataDir, provider)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "sandboxAuthStatus", "signedIn": signedIn}})
	}
	if (kind == "forkProviderSession" || kind == "refreshSessionHistory" || kind == "listProviderSessions" || kind == "loadProviderSession") && b.ReadSettings != nil {
		if agent != "" {
			return nil, errors.New("native session import requires user authority")
		}
		if kind == "forkProviderSession" {
			return b.forkProviderSession(ctx, request.Command)
		}
		if kind == "refreshSessionHistory" {
			return b.refreshHistory(ctx, request)
		}
		return b.providerSessions(ctx, kind, request.Command)
	}
	if kind != "probeProvider" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	fields, err := exactObject(request.Command, "type", "provider", "binaryOverride", "discoverModels", "probeVersion")
	if err != nil {
		return nil, err
	}
	var provider *string
	if json.Unmarshal(fields["provider"], &provider) != nil || provider == nil {
		return nil, errors.New("invalid provider")
	}
	var override *string
	if raw, ok := fields["binaryOverride"]; ok && json.Unmarshal(raw, &override) != nil {
		return nil, errors.New("invalid binary override")
	}
	var discover, version *bool
	if json.Unmarshal(fields["discoverModels"], &discover) != nil || discover == nil || json.Unmarshal(fields["probeVersion"], &version) != nil || version == nil {
		return nil, errors.New("invalid provider probe options")
	}
	if (*discover && ((*provider != "antigravity" && *provider != "fx" && *provider != "kimi" && *provider != "grok" && *provider != "claude" && *provider != "codex" && *provider != "pi" && *provider != "ohMyPi" && *provider != "devin" && *provider != "cursor" && *provider != "droid" && *provider != "deepSeek" && *provider != "openCode" && *provider != "openCode2" && *provider != "copilot") || !providerVersionSupported())) || (*version && !providerVersionSupported()) {
		return nil, errors.New("fixture does not support requested live provider probing")
	}
	config, shellEnv, err := b.probeConfiguration(ctx, override != nil && fixtureAbsoluteOverride(*override))
	if err != nil {
		return nil, err
	}
	var probe providers.Probe
	if *version || *discover {
		probe, err = config.UncachedProbe(*provider, override)
	} else {
		probe, err = config.FastProbe(*provider, override)
	}
	if err != nil {
		return nil, err
	}
	var cliVersion *string
	if probe.Path != nil && (*version || *discover) {
		var childPath *string
		if path, ok := config.Environment.ChildSearchPath(*probe.Path); ok {
			childPath = &path
		}
		if *version {
			cliVersion = probeProviderVersion(ctx, *probe.Path, childPath, shellEnv)
		}
		if *discover {
			applyLiveCatalog(ctx, config, &probe, childPath, shellEnv)
		}
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "providerProbe", "probe": probe, "version": cliVersion}})
}

// ResolveProviderBinary uses the same shell search and override resolution as
// desktop probes while refreshing the executable lookup for an admission.
func (b *FixtureProviderProbeBackend) ResolveProviderBinary(ctx context.Context, provider string, override *string) (string, error) {
	config, _, err := b.probeConfiguration(ctx, override != nil && fixtureAbsoluteOverride(*override))
	if err != nil {
		return "", err
	}
	probe, err := config.UncachedProbe(provider, override)
	if err != nil {
		return "", err
	}
	if probe.Path == nil {
		return "", errors.New("provider executable is unavailable")
	}
	return *probe.Path, nil
}

func (b *FixtureProviderProbeBackend) probeConfiguration(ctx context.Context, absoluteOverride bool) (providers.FastProbeConfig, []string, error) {
	config := b.Config
	var shellEnv []string
	if b.Shell != nil {
		snapshot, err := b.Shell.snapshot(ctx)
		if err != nil {
			return config, nil, err
		}
		shellEnv = snapshot.values
		config.ShellLookup = func(_, name string) (string, bool, error) {
			return b.Shell.lookupCommand(ctx, snapshot.generation, name)
		}
		for _, entry := range shellEnv {
			if strings.HasPrefix(entry, "PATH=") {
				path := strings.TrimPrefix(entry, "PATH=")
				config.Environment.ShellPath = &path
				break
			}
		}
	} else if !absoluteOverride {
		// Without a shell snapshot, a higher-priority shell installation
		// could be missed by relative and default-provider discovery.
		return config, nil, errors.New("fixture provider probe requires an absolute binary override")
	}
	return config, shellEnv, nil
}

func fixtureAbsoluteOverride(value string) bool {
	return filepath.IsAbs(strings.TrimSpace(value))
}
