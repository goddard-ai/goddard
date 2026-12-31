package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"runtime"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type computerResources struct {
	repl, skill, helper string
}

// A Linux package puts executables and the driver SDK together in bin/.
// The macOS helper is installed separately to retain its signed identity.
func packagedComputerResources(app, platform string) (computerResources, error) {
	var paths computerResources
	if !filepath.IsAbs(app) {
		return paths, errors.New("invalid desktop executable")
	}
	bin := filepath.Dir(app)
	resources := filepath.Join(bin, "resources")
	switch platform {
	case "darwin":
		resources = filepath.Join(filepath.Dir(bin), "Resources")
		paths.repl = filepath.Join(resources, "goddard_js_repl")
	case "linux":
		if filepath.Base(bin) == "bin" {
			resources = filepath.Join(filepath.Dir(bin), "share", "goddard")
		}
		paths.repl = filepath.Join(bin, "goddard_js_repl")
		paths.helper = filepath.Join(bin, "goddard_computer_use")
		if info, err := os.Stat(paths.helper); err != nil || !info.Mode().IsRegular() || info.Mode().Perm()&0111 == 0 {
			return paths, errors.New("Cua Driver helper is missing from this Goddard build")
		}
		if info, err := os.Stat(filepath.Join(bin, "libcua_driver_sdk.so")); err != nil || !info.Mode().IsRegular() {
			return paths, errors.New("Cua Driver SDK is missing from this Goddard build")
		}
	default:
		return paths, errors.New("Computer Use requires a supported desktop helper")
	}
	paths.skill = filepath.Join(resources, "skills", "goddard-computer-use", "SKILL.md")
	if info, err := os.Stat(paths.repl); err != nil || !info.Mode().IsRegular() || info.Mode().Perm()&0111 == 0 {
		return paths, errors.New("Computer Use kernel is missing from this Goddard build")
	}
	if info, err := os.Stat(paths.skill); err != nil || !info.Mode().IsRegular() {
		return paths, errors.New("Computer Use skill is missing from this Goddard build")
	}
	return paths, nil
}

// ConfigureComputerUse selects only the packaged helper and REPL. Neither the
// task's cwd nor its request can name a program to receive desktop access.
func (cfg *StableStartConfig) ConfigureComputerUse(blobs *storage.BlobStore) {
	cfg.launchComputer = func(ctx context.Context, cwd string) (*computerKernel, string, error) {
		app := os.Getenv("GODDARD_APP_EXECUTABLE")
		if app == "" {
			var err error
			app, err = os.Executable()
			if err != nil {
				return nil, "", err
			}
		}
		paths, err := packagedComputerResources(app, runtime.GOOS)
		if err != nil {
			return nil, "", err
		}
		if runtime.GOOS == "darwin" {
			home, err := os.UserHomeDir()
			if err != nil {
				return nil, "", err
			}
			paths.helper, err = installComputerHelper(ctx, app, filepath.Join(home, "Library", "Application Support", "Goddard"))
			if err != nil {
				return nil, "", err
			}
		}
		directory, err := os.MkdirTemp("", "goddard-computer-use-")
		if err != nil {
			return nil, "", err
		}
		kernel := newComputerKernel(cwd, directory, paths.helper, paths.repl)
		kernel.blobs = blobs
		kernel.cleanup = func() { _ = os.RemoveAll(directory) }
		return kernel, paths.skill, nil
	}
}

func (b *StableRuntimeBackend) prepareComputer(ctx context.Context, task string, opts *storage.StableAdmissionOptions, grant func(context.Context) error) (*computerKernel, error) {
	if !opts.ComputerUse {
		return nil, nil
	}
	// Computer Use runs in this daemon and is never delegated to the provider host.
	opts.ComputerUse = false
	if opts.Sandbox || opts.Ephemeral || opts.BossCoordinator || (opts.BossAuthorize != nil) != (grant != nil) || b.Sessions == nil {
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
	if (string(session["boss_managed"]) == "true") != (grant != nil) {
		return nil, nil
	}
	if grant != nil {
		if err := grant(ctx); err != nil {
			return nil, err
		}
	}
	for _, field := range []string{"quarantined", "sandboxed", "incognito"} {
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
	kernel.authorize = grant
	if opts.AgentLaunch != nil && opts.Provider == "codex" {
		launch := *opts.AgentLaunch
		launch.DeveloperInstructions += "\n\nFor a bounded browser task with an explicit URL and goal, use `goddard-agent computer run`; it uses a new isolated browser profile and returns structured completion status. For direct CUA work, use `goddard-agent computer js` (or the session-specific launcher supplied in the Goddard instructions) and read the Goddard Computer Use skill at " + skill + " before the first call. JavaScript bindings persist per task. Returned image paths must be opened with your image-reading tool."
		opts.AgentLaunch = &launch
	}
	return kernel, nil
}

// The desktop grant is independent of ordinary agent tools. Never turn a
// computer-only employee launch into an unrestricted agent CLI surface.
type employeeAgentIngress struct {
	grant         func(context.Context) context.Context
	backend       transport.RequestBackend
	task, runtime string
	authorize     func(context.Context) error
}

func (e employeeAgentIngress) Handle(ctx context.Context, req transport.Request, agent string) (json.RawMessage, error) {
	denied := errors.New("employee computer access is unavailable")
	if !req.StableIngress || agent != e.task || req.SessionID != e.task || req.RuntimeID != e.runtime {
		return nil, denied
	}
	fields, err := commandFields(req.Command, false)
	var kind string
	if err != nil || json.Unmarshal(fields["type"], &kind) != nil {
		return nil, denied
	}
	if kind == "agentResources" && e.grant != nil {
		return e.backend.Handle(e.grant(ctx), req, agent)
	}
	if kind == "boss" && e.grant != nil {
		command, err := exactObject(req.Command, "type", "operation")
		if err != nil {
			return nil, denied
		}
		op, err := commandFields(command["operation"], false)
		if err != nil {
			return nil, denied
		}
		var key string
		switch string(op["type"]) {
		case `"summon"`, `"publishDeliverable"`, `"resume"`, `"retryPlanReview"`:
			return e.backend.Handle(e.grant(ctx), req, agent)
		case `"control"`:
			// The control backend checks supervisor authority and the captured
			// assignment grant inside the same transaction as the roster write.
			operation, err := bossOperationFields(command["operation"], "type", "sessionId", "action")
			if err != nil {
				return nil, denied
			}
			action, err := commandFields(operation["action"], false)
			if err != nil {
				return nil, denied
			}
			switch string(action["type"]) {
			case `"prompt"`, `"steer"`, `"setModel"`, `"setWorkspace"`, `"setResources"`, `"setPermissions"`, `"setPlan"`, `"setPersona"`, `"setPurpose"`:
				return e.backend.Handle(e.grant(ctx), req, agent)
			default:
				return nil, denied
			}
		case `"reportBlocker"`:
			key = "message"
		case `"listFiles"`, `"readFile"`:
			key = "path"
		case `"previewPlan"`:
			key = "plan"
		default:
			return nil, denied
		}
		if _, err := bossOperationFields(command["operation"], "type", key); err != nil {
			return nil, denied
		}
		return e.backend.Handle(e.grant(ctx), req, agent)
	}
	if !req.DeferredIngress || e.authorize == nil {
		return nil, denied
	}
	switch kind {
	case "agentComputerUse", "agentComputerUseReset", "agentComputerUseRun":
	default:
		return nil, denied
	}
	if err = e.authorize(ctx); err != nil {
		return nil, denied
	}
	return e.backend.Handle(ctx, req, agent)
}
