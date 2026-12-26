//go:build darwin || linux

package main

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"slices"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/startup"
)

func startBoss(ctx context.Context, state *startup.State, runtime *backend.StableRuntimeBackend, probe *backend.FixtureProviderProbeBackend, home, helper string, readSettings func() ([]byte, error), stderr io.Writer) (func(), error) {
	if helper == "" {
		executable, err := os.Executable()
		if err != nil {
			return nil, err
		}
		helper, err = bundledBossAgentHelper(executable)
		if err != nil {
			return nil, err
		}
	}
	broker, err := resourcebroker.New(filepath.Join(home, ".goddard", "resource-broker"))
	if err != nil {
		return nil, err
	}
	return startup.StartBossDispatch(ctx, state.DB, state.Owner, runtime, startup.BossDispatchConfig{
		Broker: broker, ValidatePath: bossWorkspace, CoordinatorAgentHelper: helper,
		ResolveBinary: func(ctx context.Context, provider string) (string, error) {
			raw, err := readSettings()
			if err != nil {
				return "", err
			}
			var settings struct {
				Disabled  []string          `json:"disabled_providers"`
				Overrides map[string]string `json:"provider_binary_overrides"`
			}
			if err := json.Unmarshal(raw, &settings); err != nil {
				return "", err
			}
			if slices.Contains(settings.Disabled, provider) {
				return "", errors.New("Boss ticket provider is disabled")
			}
			var override *string
			if binary, ok := settings.Overrides[provider]; ok {
				override = &binary
			}
			return probe.ResolveProviderBinary(ctx, provider, override)
		},
		Summon: func(gate *boss.PromptAuthorityGate, wake func()) *backend.BossSummonBackend {
			return startup.BossSummon(state.DB, runtime, gate, wake, bossWorkspace)
		},
	}, stderr)
}

func bossWorkspace(path string) (string, error) {
	if !filepath.IsAbs(path) {
		return "", errors.New("Boss workspace must be absolute")
	}
	resolved, err := filepath.EvalSymlinks(path)
	if err != nil {
		return "", err
	}
	info, err := os.Stat(resolved)
	if err != nil {
		return "", err
	}
	if !info.IsDir() {
		return "", errors.New("Boss workspace is not a directory")
	}
	return resolved, nil
}

// bundledBossAgentHelper searches the daemon archive and macOS app layouts.
func bundledBossAgentHelper(executable string) (string, error) {
	dir := filepath.Dir(executable)
	candidates := []string{filepath.Join(dir, "goddard-agent")}
	if filepath.Base(dir) == "MacOS" {
		candidates = append(candidates, filepath.Join(filepath.Dir(dir), "Resources", "goddard-agent"))
	}
	for _, path := range candidates {
		if _, err := os.Stat(path); err == nil {
			return path, nil
		} else if !errors.Is(err, os.ErrNotExist) {
			return "", err
		}
	}
	return "", nil
}
