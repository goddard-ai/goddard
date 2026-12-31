package backend

import (
	"context"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

const providerCatalogLimit = 1 << 20

var providerCatalogWrite sync.Mutex
var providerCatalogSlots = make(chan struct{}, 4)

type catalogOutput struct {
	limit    int
	data     []byte
	overflow bool
	cancel   context.CancelFunc
}

func (w *catalogOutput) Write(p []byte) (int, error) {
	n := len(p)
	limit := w.limit
	if limit == 0 {
		limit = providerCatalogLimit
	}
	if n > limit-len(w.data) {
		w.overflow = true
		w.cancel()
		return n, nil
	}
	w.data = append(w.data, p...)
	return n, nil
}

// captureProviderCatalog bounds each listing and its process tree. The caller
// owns the overall deadline, which may cover multiple provider commands.
func captureProviderCatalog(ctx context.Context, binary string, searchPath *string, shellEnv []string, args ...string) ([]byte, bool) {
	stdout, _, ok := captureProviderCatalogStreams(ctx, binary, searchPath, shellEnv, args...)
	return stdout, ok
}

func captureProviderCatalogStreams(ctx context.Context, binary string, searchPath *string, shellEnv []string, args ...string) ([]byte, []byte, bool) {
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return nil, nil, false
	}
	runCtx, cancel := context.WithCancel(ctx)
	defer cancel()
	cmd := exec.CommandContext(runCtx, binary, args...)
	if searchPath != nil || len(shellEnv) > 0 {
		cmd.Env = append(os.Environ(), shellEnv...)
		if searchPath != nil {
			cmd.Env = append(cmd.Env, "PATH="+*searchPath)
		}
	}
	cmd.WaitDelay = 10 * time.Second
	stdout, stderr := catalogOutput{cancel: cancel}, catalogOutput{cancel: cancel}
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	prepareProjectCommand(cmd)
	err := subprocess.Run(runCtx, cmd, "provider:catalog")
	if cmd.Process != nil {
		killProjectCommand(cmd)
	}
	var exit *exec.ExitError
	if (err != nil && !errors.As(err, &exit)) || runCtx.Err() != nil || stdout.overflow || stderr.overflow {
		return nil, nil, false
	}
	return stdout.data, stderr.data, true
}

// discoverAntigravityModels runs the provider's catalog command with the
// same per-stream limit and deadline as the Rust daemon.
func discoverAntigravityModels(parent context.Context, binary string, searchPath *string, shellEnv []string) []providers.Model {
	ctx, cancel := context.WithTimeout(parent, 10*time.Second)
	defer cancel()
	output, ok := captureProviderCatalog(ctx, binary, searchPath, shellEnv, "models")
	if !ok {
		return nil
	}

	var models []providers.Model
	for _, line := range strings.Split(strings.ToValidUTF8(string(output), "\uFFFD"), "\n") {
		id, name, ok := strings.Cut(strings.TrimSpace(line), "\t")
		if !ok {
			continue
		}
		id, name = strings.TrimSpace(id), strings.TrimSpace(name)
		if id == "" {
			continue
		}
		if name == "" {
			name = id
		}
		models = append(models, providers.Model{ID: id, Name: name, ReasoningEfforts: []providers.ModelOption{}, ServiceTiers: []providers.ModelOption{}, ContextWindows: []providers.ModelOption{}})
	}
	return models
}

func discoverFxModels(parent context.Context, binary string, searchPath *string, shellEnv []string) []providers.Model {
	ctx, cancel := context.WithTimeout(parent, 10*time.Second)
	defer cancel()
	catalog, ok := captureProviderCatalog(ctx, binary, searchPath, shellEnv, "models", "--json")
	if !ok || !providers.ValidCatalogJSON(catalog) {
		return nil
	}
	status, _ := captureProviderCatalog(ctx, binary, searchPath, shellEnv, "status", "--json")
	return providers.ParseFxModels(catalog, status)
}

func discoverKimiModels(parent context.Context, binary string, searchPath *string, shellEnv []string, tr providers.Translate) []providers.Model {
	ctx, cancel := context.WithTimeout(parent, 10*time.Second)
	defer cancel()
	catalog, ok := captureProviderCatalog(ctx, binary, searchPath, shellEnv, "provider", "list", "--json")
	if !ok || !providers.ValidCatalogJSON(catalog) {
		return nil
	}
	status, _ := captureProviderCatalog(ctx, binary, searchPath, shellEnv, "provider", "list")
	return providers.ParseKimiModels(catalog, status, tr)
}

func discoverGrokModels(parent context.Context, binary string, searchPath *string, shellEnv []string, tr providers.Translate) []providers.Model {
	ctx, cancel := context.WithTimeout(parent, 10*time.Second)
	defer cancel()
	stdout, stderr, ok := captureProviderCatalogStreams(ctx, binary, searchPath, shellEnv, "models")
	if !ok {
		return nil
	}
	home := os.Getenv("GROK_HOME")
	if home == "" {
		if userHome, err := os.UserHomeDir(); err == nil {
			home = filepath.Join(userHome, ".grok")
		}
	}
	var cache []byte
	if home != "" {
		cache, _ = os.ReadFile(filepath.Join(home, "models_cache.json"))
	}
	output := append(append(stdout, '\n'), stderr...)
	return providers.ParseGrokModels(output, cache, tr)
}

func applyLiveCatalog(ctx context.Context, config providers.FastProbeConfig, probe *providers.Probe, childPath *string, shellEnv []string) {
	var models []providers.Model
	switch probe.Provider {
	case "antigravity":
		models = discoverAntigravityModels(ctx, *probe.Path, childPath, shellEnv)
	case "fx":
		models = discoverFxModels(ctx, *probe.Path, childPath, shellEnv)
	case "kimi":
		models = discoverKimiModels(ctx, *probe.Path, childPath, shellEnv, config.Translate)
	case "grok":
		models = discoverGrokModels(ctx, *probe.Path, childPath, shellEnv, config.Translate)
	case "claude":
		models = discoverClaudeModels(ctx, *probe.Path, childPath, shellEnv, config.Translate)
	case "codex":
		models = discoverCodexModels(ctx, *probe.Path, childPath, shellEnv, config.Translate)
	case "pi", "ohMyPi":
		models = discoverPiModels(ctx, *probe.Path, probe.Provider, childPath, shellEnv, config.Translate)
	case "copilot":
		models = discoverCopilotModels(ctx, *probe.Path, childPath, shellEnv, config.Translate)
	case "openCode":
		var presets []providers.AgentPreset
		models, presets = discoverOpenCodeCatalog(ctx, config.Translate)
		if presets != nil {
			probe.AgentPresets = presets
		}
	case "deepSeek":
		var presets []providers.AgentPreset
		models, presets = discoverDeepSeekCatalog(ctx, *probe.Path, childPath, shellEnv)
		if presets != nil {
			probe.AgentPresets = presets
		}
	case "droid":
		models = discoverDroidModels(ctx, *probe.Path, childPath, shellEnv)
	case "cursor":
		models = discoverCursorModels(ctx, *probe.Path, childPath, shellEnv, config.Translate)
	case "devin":
		models = discoverDevinModels(ctx, *probe.Path, childPath, shellEnv, config.Translate)
	}
	if len(models) == 0 {
		models = providers.SelectCachedModels(config.CacheDir, probe.Provider, probe.Models)
		probe.Models = providers.FoldPackedAliases(models, config.Translate)
		return
	}
	probe.Models = providers.FoldDiscoveredModels(models, config.Translate)
	if config.CacheDir != "" {
		providerCatalogWrite.Lock()
		_ = providers.WriteCachedModels(config.CacheDir, probe.Provider, probe.Models)
		providerCatalogWrite.Unlock()
	}
}
