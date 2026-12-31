//go:build darwin || linux

package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/startup"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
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
		ReadSettings: readSettings, Broker: broker, ValidatePath: bossWorkspace, CoordinatorAgentHelper: helper,
		ResolveBinary: configuredProviderResolver(probe, readSettings),
		Summon: func(gate *boss.PromptAuthorityGate, wake func()) *backend.BossSummonBackend {
			return startup.BossSummon(state.DB, runtime, gate, broker, wake, bossWorkspace)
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

func configureLocalAgents(ctx context.Context, state *startup.State, runtime *backend.StableRuntimeBackend, settings *backend.CandidateSettingsBackend, home, executable, helper string, stderr io.Writer) error {
	if helper == "" {
		var err error
		helper, err = bundledBossAgentHelper(executable)
		if err != nil || helper == "" {
			return err
		}
	}
	info, err := os.Stat(helper)
	if err != nil {
		return err
	}
	if !filepath.IsAbs(helper) || !info.Mode().IsRegular() || info.Mode().Perm()&0111 == 0 {
		return errors.New("local agent helper requires an absolute executable file")
	}
	broker, err := resourcebroker.New(filepath.Join(home, ".goddard", "resource-broker"))
	if err != nil {
		return err
	}
	cfg := runtime.Start
	if err = cfg.Manager.ConfigureResourceBroker(ctx, broker, func(e error) { fmt.Fprintf(stderr, "agent resource cleanup: %v\n", e) }); err != nil {
		return err
	}
	if err := runtime.ConfigureLocalPrompts(cfg.Manager, state.Owner, settings); err != nil {
		return err
	}
	cfg.LocalAgent = func(task string) *storage.StableAgentLaunch {
		return &storage.StableAgentLaunch{
			HelperPath: helper, DescriptorDir: filepath.Join(state.Owner.Root(), "agent-ingress", task),
			ParentTask:            state.Live.SideChatParent(task),
			DeveloperInstructions: "Use the scoped goddard-agent CLI for task operations. Run goddard-agent --help for available commands.",
			ReconcileClaims:       storage.BrokerAgentClaims(broker), AllowExistingWithoutAgent: true,
		}
	}
	cfg.BindAgentResources = func(ctx context.Context, a *storage.ManagedStableAttachment, reattached bool) error {
		endpoint, err := runtimeipc.ReadEndpoint(cfg.Root)
		if err != nil {
			return err
		}
		if !reattached {
			return a.EnableFreshResourceOwner(ctx, broker, endpoint.PID)
		}
		if err := a.EnableResourceLifecycle(ctx, broker.CancelScope, broker.CancelPrepared); err != nil {
			return err
		}
		return a.BindResourceOwner(ctx, broker, endpoint.PID)
	}
	runtime.Fallback = &backend.ResourcesBackend{Resolve: cfg.Manager.LeaseResourceOwner, IngressManager: cfg.Manager, Hub: runtime.Hub, Fallback: runtime.Fallback, EmployeeReservation: func(ctx context.Context, task string, op resourcebroker.Operation) (string, error) {
		return boss.EmployeeReservation(ctx, state.DB, task, op)
	}, IsBoss: func(task string) bool {
		role, err := boss.ReadProjectSubmissionRole(ctx, state.DB, task)
		return err != nil || role.Boss
	}}
	return nil
}
