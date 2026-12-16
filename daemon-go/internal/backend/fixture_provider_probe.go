package backend

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// FixtureProviderProbeBackend exposes the cached probe in a marked fixture.
// Live discovery, version probing and shell-environment capture need their
// own owners before this service can be used by a production daemon.
type FixtureProviderProbeBackend struct {
	Config   providers.FastProbeConfig
	Fallback transport.RequestBackend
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
	if *discover || *version {
		return nil, errors.New("fixture does not support live provider discovery or version probing")
	}
	// Restrict relative paths and bare command overrides until shell PATH
	// refresh is wired. Absolute overrides do not depend on the shell snapshot.
	if override == nil || !fixtureAbsoluteOverride(*override) {
		return nil, errors.New("fixture provider probe requires an absolute binary override")
	}
	probe, err := b.Config.FastProbe(*provider, override)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "providerProbe", "probe": probe, "version": nil}})
}

func fixtureAbsoluteOverride(value string) bool {
	return filepath.IsAbs(strings.TrimSpace(value))
}
