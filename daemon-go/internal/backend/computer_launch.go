package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"runtime"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// ConfigureComputerUse selects only the packaged helper and REPL. Neither the
// task's cwd nor its request can name a program to receive desktop access.
func (cfg *StableStartConfig) ConfigureComputerUse(blobs *storage.BlobStore) {
	cfg.launchComputer = func(ctx context.Context, cwd string) (*computerKernel, string, error) {
		if runtime.GOOS != "darwin" {
			return nil, "", errors.New("Computer Use requires a supported desktop helper")
		}
		app := os.Getenv("GODDARD_APP_EXECUTABLE")
		if app == "" {
			var err error
			app, err = os.Executable()
			if err != nil {
				return nil, "", err
			}
		}
		if !filepath.IsAbs(app) {
			return nil, "", errors.New("invalid desktop executable")
		}
		resources := filepath.Join(filepath.Dir(filepath.Dir(app)), "Resources")
		repl := filepath.Join(resources, "goddard_js_repl")
		skill := filepath.Join(resources, "skills", "goddard-computer-use", "SKILL.md")
		if info, err := os.Stat(repl); err != nil || !info.Mode().IsRegular() || info.Mode().Perm()&0111 == 0 {
			return nil, "", errors.New("Computer Use kernel is missing from this Goddard build")
		}
		if info, err := os.Stat(skill); err != nil || !info.Mode().IsRegular() {
			return nil, "", errors.New("Computer Use skill is missing from this Goddard build")
		}
		home, err := os.UserHomeDir()
		if err != nil {
			return nil, "", err
		}
		helper, err := installComputerHelper(ctx, app, filepath.Join(home, "Library", "Application Support", "Goddard"))
		if err != nil {
			return nil, "", err
		}
		directory, err := os.MkdirTemp("", "goddard-computer-use-")
		if err != nil {
			return nil, "", err
		}
		kernel := newComputerKernel(cwd, directory, helper, repl)
		kernel.blobs = blobs
		kernel.cleanup = func() { _ = os.RemoveAll(directory) }
		return kernel, skill, nil
	}
}

func (b *StableRuntimeBackend) prepareComputer(ctx context.Context, task string, opts *storage.StableAdmissionOptions) (*computerKernel, error) {
	if !opts.ComputerUse {
		return nil, nil
	}
	// Computer Use runs in this daemon and is never delegated to the provider host.
	opts.ComputerUse = false
	if opts.Sandbox || opts.Ephemeral || opts.BossAuthorize != nil || opts.BossCoordinator || b.Sessions == nil {
		return nil, nil
	}
	session, err := b.Sessions.Get(task)
	if err != nil || session == nil {
		return nil, err
	}
	var environment string
	if raw := session["environment"]; raw != nil && (json.Unmarshal(raw, &environment) != nil || environment != "local") {
		return nil, nil
	}
	for _, field := range []string{"boss_managed", "quarantined", "sandboxed", "incognito"} {
		if raw := session[field]; raw != nil && string(raw) != "false" {
			return nil, nil
		}
	}
	if err = b.Sessions.CheckComputerControl(ctx, task); err != nil {
		return nil, err
	}
	if b.Start.launchComputer == nil {
		return nil, errComputerUnavailable
	}
	kernel, skill, err := b.Start.launchComputer(ctx, opts.CWD)
	if err != nil {
		return nil, err
	}
	if opts.AgentLaunch != nil && opts.Provider == "codex" {
		launch := *opts.AgentLaunch
		launch.DeveloperInstructions += "\n\nFor a bounded browser task with an explicit URL and goal, use `goddard-agent computer run`; it uses a new isolated browser profile and returns structured completion status. For direct CUA work, use `goddard-agent computer js` (or the session-specific launcher supplied in the Goddard instructions) and read the Goddard Computer Use skill at " + skill + " before the first call. JavaScript bindings persist per task. Returned image paths must be opened with your image-reading tool."
		opts.AgentLaunch = &launch
	}
	return kernel, nil
}
