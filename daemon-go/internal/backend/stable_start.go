package backend

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/subagents"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableStartConfig supplies daemon-owned host identity and lifecycle. OnExit
// must reconcile failed pumps; a successful termination is already retired.
type StableStartConfig struct {
	CounselDelivered      func()
	CounselQueue          storage.CounselQueueAuthority
	ManagedMCP            func(context.Context, string, string, bool) (storage.ScopedMCP, error)
	EmployeeAgent         func(context.Context, string) (*storage.StableAgentLaunch, func(context.Context) context.Context, error)
	EmployeeComputer      func(context.Context, string) (*storage.StableAgentLaunch, func(context.Context) error, error)
	launchComputer        func(context.Context, string) (*computerKernel, string, error)
	LaunchSubagents       func(string) (subagents.Choices, error)
	ComputerUseExperiment func() (bool, error)
	SavedComputerUse      func() (bool, error)
	Manager               *storage.StableRuntimeManager
	Root, Credential      string
	Hello                 runtimeipc.ClientHello
	Context               context.Context
	OnExit                func(taskID, runtimeID string, exit RuntimePumpExit)
	EnsureOpenCode        func(context.Context) error
	ValidateLaunch        func(provider string) error
	LaunchMCP             func(provider string, managed bool) (storage.MCPLaunch, error)
	PersistentCodex       bool
	AuthorizeComposer     storage.ComposerAuthority
	AuthorizeReport       storage.ReportAuthority
	BossQueueContext      func(context.Context, string, string) (string, func(context.Context, *sql.Conn) error, error)
	CounselAccess         func(context.Context, string) (bool, error)
	// AuthorizeBossChat pins the active coordinator for a desktop launch.
	AuthorizeBossChat func(context.Context, string, string) (func(context.Context, *sql.Conn) error, func(), error)
	// EmployeePrompt renders a provider-only prefix and returns a validator for the dispatch transaction.
	EmployeePrompt      func(context.Context, string, string, uint64, *boss.EmployeeLaunch) (string, func(context.Context, *sql.Conn) error, error)
	ClassifyInstruction func(context.Context, string) bool
	CaptureInstruction  func(string, string, string)
	// AuthorizeBossPrompt pins the active coordinator through prompt submission.
	AuthorizeBossPrompt func(context.Context, string) (string, func(context.Context, *sql.Conn) error, func(), error)
	// AgentLaunch supplies daemon-owned provisioning, never client-controlled data.
	// A nil result starts without an agent surface.
	AgentLaunch func(context.Context, string) (*storage.StableAgentLaunch, error)
	// LocalAgent supplies the ordinary task helper independently of Boss.
	LocalAgent         func(string) *storage.StableAgentLaunch
	BindAgentResources func(context.Context, *storage.ManagedStableAttachment, bool) error
	// CertifyAgentRead asserts that agentReadSession has no durable effects.
	// The ingress owner must leave this false for unverified handlers.
	CertifyAgentRead bool
	IngressBackend   transport.RequestBackend
	OnIngressExit    func(taskID, runtimeID string, err error)
}

func (b *StableRuntimeBackend) ManagesRuntimeStart() bool {
	return b.Start != nil || runtimeStartManaged(b.Fallback)
}

func parseStableStart(raw json.RawMessage) (storage.StableAdmissionOptions, error) {
	var opts storage.StableAdmissionOptions
	fields, err := exactObject(raw, "type", "options")
	if err != nil {
		return opts, err
	}
	fields, err = exactObject(fields["options"], "provider", "binary", "cwd", "mode", "model", "reasoningEffort", "serviceTier", "contextWindow", "agentPreset", "computerUseEnabled", "readOwnTranscript", "providerCursor")
	if err != nil {
		return opts, err
	}
	for name, dest := range map[string]*string{"provider": &opts.Provider, "binary": &opts.Binary, "cwd": &opts.CWD, "mode": &opts.Mode} {
		v := bytes.TrimSpace(fields[name])
		if len(v) == 0 || bytes.Equal(v, []byte("null")) || json.Unmarshal(v, dest) != nil {
			return opts, errors.New("invalid runtime start options")
		}
	}
	for name, dest := range map[string]**string{"model": &opts.Model, "reasoningEffort": &opts.ReasoningEffort, "serviceTier": &opts.ServiceTier, "contextWindow": &opts.ContextWindow, "agentPreset": &opts.AgentPreset} {
		if v, ok := fields[name]; ok && !bytes.Equal(bytes.TrimSpace(v), []byte("null")) {
			var value string
			if json.Unmarshal(v, &value) != nil {
				return opts, errors.New("invalid runtime start options")
			}
			*dest = &value
		}
	}
	var computer *bool
	if json.Unmarshal(fields["computerUseEnabled"], &computer) != nil || computer == nil {
		return opts, errors.New("invalid runtime start options")
	}
	// Like the Rust stable host, the local helper is provisioned for every
	// ordinary task when available. Transcript access is decided at read
	// time from the authenticated task and its saved parent, never this flag.
	var readTranscript bool
	if v, ok := fields["readOwnTranscript"]; ok && (bytes.Equal(bytes.TrimSpace(v), []byte("null")) || json.Unmarshal(v, &readTranscript) != nil) {
		return opts, errors.New("invalid runtime start options")
	}
	opts.ComputerUse = *computer
	if opts.AgentPreset != nil && opts.Provider != "copilot" && opts.Provider != "deepSeek" && opts.Provider != "openCode" && opts.Provider != "openCode2" {
		return opts, errors.New("provider does not support agent presets")
	}
	if !storage.ValidStableTier(opts.Provider, opts.ServiceTier) {
		return opts, errors.New("unsupported stable runtime service tier")
	}
	if !storage.ValidStableWindow(opts.Provider, opts.Model, opts.ContextWindow) {
		return opts, errors.New("unsupported stable runtime context window")
	}
	if opts.Provider == "openCode2" {
		opts.Provider = "openCode"
	}
	opts.ResumeCursor, err = storage.LaunchCursor(opts.Provider, fields["providerCursor"])
	if err != nil {
		return opts, err
	}
	opts.ValidateConfiguration = true
	return opts, nil
}

// Fresh binding refuses to replace an unrelated owner that appeared while the
// host was admitting the provider. The durable link remains for reconciliation.
func (b *StableRuntimeBackend) bindFresh(task, runtime string, owner stableStopper) (*stableStopRoute, error) {
	if err := b.ensureSessionNotRemoved(task); err != nil {
		return nil, err
	}
	route := &stableStopRoute{lastActive: time.Now(), runtime: runtime, owner: owner, settingsGate: make(chan struct{}, 1), retired: make(chan struct{})}
	route.mu.Lock()
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.routes[task] != nil {
		route.mu.Unlock()
		return nil, errors.New("daemon session already has a runtime")
	}
	if b.routes == nil {
		b.routes = make(map[string]*stableStopRoute)
	}
	b.routes[task] = route
	b.Hub.BeginRuntime(task, runtime)
	return route, nil
}

func (b *StableRuntimeBackend) handleStart(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	opts, err := parseStableStart(request.Command)
	if err != nil {
		return nil, err
	}
	if opts.ComputerUse {
		if b.Start.ComputerUseExperiment != nil {
			opts.ComputerUse, err = b.Start.ComputerUseExperiment()
			if err != nil {
				return nil, err
			}
		}
		if opts.ComputerUse && b.Start.launchComputer == nil {
			return nil, errors.New("stable runtime Computer Use is not qualified")
		}
	}
	release, err := b.LockBossTaskLifecycles(ctx, request.SessionID)
	if err != nil {
		return nil, err
	}
	defer release()
	if authorize := b.Start.AuthorizeBossChat; authorize != nil {
		check, done, err := authorize(ctx, request.SessionID, opts.CWD)
		if err != nil {
			return nil, err
		}
		if check != nil {
			defer done()
			opts.BossAuthorize = check
			opts.BossCoordinator = true
		}
	}
	if err = b.MemoryRecovery.UserResume(request.SessionID); err != nil {
		return nil, err
	}
	return b.startRuntime(ctx, request.SessionID, request.RuntimeID, opts, false)
}

// StartBossRuntime launches an employee admitted by the daemon's scheduler.
// opts must originate from the admitted ticket and resolved workspace.
func (b *StableRuntimeBackend) StartBossRuntime(ctx context.Context, task, runtime string, opts storage.StableAdmissionOptions) error {
	if opts.BossAuthorize == nil {
		return errors.New("Boss runtime launch authority is unavailable")
	}
	opts.ValidateConfiguration = true
	_, err := b.startRuntime(ctx, task, runtime, opts, false)
	return err
}

// Projectless workspaces are daemon-owned. A restored task may outlive
// its directory, while an ordinary checkout must never be recreated.
func (b *StableRuntimeBackend) ensureRuntimeDirectory(ctx context.Context, path string) error {
	info, err := os.Stat(path)
	if err == nil && info.IsDir() {
		return nil
	}
	if errors.Is(err, os.ErrNotExist) && b.Projectless != nil && b.Projectless.IsProjectlessCatalogPath(path) {
		if _, err = b.Projectless.RestoreWorkspace(ctx, path); err != nil {
			return fmt.Errorf("could not recreate the task's projectless workspace %s: %w", path, err)
		}
		return nil
	}
	return errors.New("the task's working directory does not exist: " + path)
}

func (b *StableRuntimeBackend) startRuntime(ctx context.Context, taskID, runtimeID string, opts storage.StableAdmissionOptions, reattachOnly bool) (json.RawMessage, error) {
	b.lifecycle.RLock()
	defer b.lifecycle.RUnlock()
	cfg := b.Start
	if b.Hub == nil || cfg == nil || cfg.Manager == nil || cfg.Context == nil || cfg.OnExit == nil || cfg.Root == "" || cfg.Credential == "" {
		return nil, errors.New("stable runtime start is not initialized")
	}
	if cfg.IngressBackend != nil && cfg.OnIngressExit == nil {
		return nil, errors.New("stable runtime ingress supervision is not initialized")
	}
	opts.EnsureOpenCode = cfg.EnsureOpenCode
	opts.PersistentCodex = cfg.PersistentCodex && opts.Provider == "codex" && opts.BossAuthorize == nil
	if err := cfg.Context.Err(); err != nil {
		return nil, err
	}
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return nil, err
	}
	runtime, err := wireuuid.Normalize(runtimeID)
	if err != nil {
		return nil, err
	}
	if err := b.MemoryRecovery.CheckAdmission(task); err != nil {
		return nil, err
	}
	if err := b.ensureSessionNotRemoved(task); err != nil {
		return nil, err
	}
	if task == nilTask || runtime == nilTask {
		return nil, errors.New("runtime start requires task and runtime identities")
	}
	if cfg.ValidateLaunch != nil {
		if err := cfg.ValidateLaunch(opts.Provider); err != nil {
			return nil, err
		}
	}

	counsel := false
	if opts.BossCoordinator && cfg.CounselAccess != nil {
		counsel, err = cfg.CounselAccess(ctx, task)
		if err != nil {
			return nil, err
		}
		check := opts.BossAuthorize
		opts.BossAuthorize = func(ctx context.Context, conn *sql.Conn) error {
			if err := check(ctx, conn); err != nil {
				return err
			}
			role, _, err := boss.ReadPromptRolesInTransaction(ctx, conn, task, task)
			if err != nil {
				return err
			}
			if role.Counsel != counsel {
				return errors.New("managed role changed during launch")
			}
			return nil
		}
	}
	unsupportedSubagents := false
	if cfg.LaunchSubagents != nil && opts.BossAuthorize == nil && !opts.BossCoordinator {
		opts.Subagents, err = cfg.LaunchSubagents(opts.Provider)
		if err != nil {
			return nil, err
		}
		if opts.Subagents != nil && !subagents.Supported(opts.Provider) {
			unsupportedSubagents = true
			opts.Subagents = nil
		}
	}
	if opts.BossAuthorize != nil && cfg.ManagedMCP != nil {
		opts.ScopedMCP, err = cfg.ManagedMCP(ctx, task, opts.Provider, opts.BossCoordinator)
		if err != nil {
			return nil, err
		}
		if opts.ScopedMCP == nil {
			return nil, errors.New("missing managed integration scope")
		}
		defer func() {
			if opts.ScopedMCP != nil {
				opts.ScopedMCP.Revoke()
			}
		}()
	} else if cfg.LaunchMCP != nil {
		opts.MCP, err = cfg.LaunchMCP(opts.Provider, opts.BossAuthorize != nil || opts.BossCoordinator)
		if err != nil {
			return nil, err
		}
		if (opts.BossAuthorize != nil || opts.BossCoordinator) && opts.MCP.Configured() {
			return nil, errors.New("stable runtime Boss integration delivery is not yet supported")
		}
	}

	if err := b.ensureRuntimeDirectory(ctx, opts.CWD); err != nil {
		return nil, err
	}
	b.mu.Lock()
	busy := b.routes[task] != nil
	b.mu.Unlock()
	if busy {
		return nil, errors.New("daemon session already has a runtime")
	}
	employee := opts.BossAuthorize != nil && !opts.BossCoordinator
	var computerGrant func(context.Context) error
	if employee && cfg.EmployeeComputer != nil && cfg.SavedComputerUse != nil {
		enabled, err := cfg.SavedComputerUse()
		if err != nil {
			return nil, err
		}
		if enabled {
			launch, authorize, err := cfg.EmployeeComputer(ctx, task)
			if err != nil {
				return nil, err
			}
			if launch != nil && authorize != nil {
				if cfg.IngressBackend == nil || cfg.OnIngressExit == nil {
					return nil, errors.New("employee computer use requires supervised ingress")
				}
				opts.AgentLaunch, opts.Agent, opts.ComputerUse = launch, true, true
				computerGrant = authorize
			}
		}
	} else if cfg.LocalAgent != nil && opts.BossAuthorize == nil {
		opts.AgentLaunch = cfg.LocalAgent(task)
		opts.Agent = opts.AgentLaunch != nil
	} else if cfg.AgentLaunch != nil {
		launch, err := cfg.AgentLaunch(ctx, task)
		if err != nil {
			return nil, err
		}
		if launch != nil {
			if cfg.IngressBackend == nil || cfg.OnIngressExit == nil {
				return nil, errors.New("agent launch requires supervised ingress")
			}
			opts.Agent, opts.AgentLaunch = true, launch
		}
	}
	var agentGrant func(context.Context) context.Context
	if employee && cfg.EmployeeAgent != nil {
		launch, authorize, err := cfg.EmployeeAgent(ctx, task)
		if err != nil {
			return nil, err
		}
		if launch != nil && authorize != nil {
			if cfg.IngressBackend == nil || cfg.OnIngressExit == nil {
				return nil, errors.New("employee reports require supervised ingress")
			}
			if opts.AgentLaunch == nil {
				opts.AgentLaunch = launch
				opts.Agent = true
			} else {
				combined := *opts.AgentLaunch
				combined.DeveloperInstructions += " " + launch.DeveloperInstructions
				opts.AgentLaunch = &combined
			}
			agentGrant = authorize
		}
	}
	computer, computerErr := b.prepareComputer(ctx, task, &opts, computerGrant)
	defer func() {
		if computer != nil {
			computer.close()
		}
	}()
	now := uint64(time.Now().Unix())
	if b.Now != nil {
		now = b.Now()
	}
	var owner *storage.ManagedStableAttachment
	var reattached bool
	if reattachOnly {
		owner, err = cfg.Manager.ReattachBossDispatchRuntime(ctx, task, cfg.Root, cfg.Credential, cfg.Hello, opts)
	} else {
		owner, reattached, err = cfg.Manager.StartOrReattach(ctx, task, runtime, cfg.Root, cfg.Credential, cfg.Hello, opts, now)
	}
	if err != nil {
		return nil, err
	}
	if owner.SwitchRecoveryPending() {
		return nil, b.recoverStoppedStart(ctx, task, runtime, owner)
	}
	provisioned := owner.AgentProvisioned()
	if provisioned && (opts.BossAuthorize == nil || agentGrant != nil) && cfg.BindAgentResources != nil {
		if err := cfg.BindAgentResources(ctx, owner, reattached || reattachOnly); err != nil {
			_ = owner.Close()
			return nil, fmt.Errorf("bind agent resources: %w", err)
		}
	}
	if err := owner.PrepareDaemonRoute(ctx, runtime); err != nil {
		_ = owner.Close()
		return nil, errors.New("runtime is live but daemon route requires reconciliation: " + err.Error())
	}
	route, err := b.bindFresh(task, runtime, owner)
	if err != nil {
		_ = owner.Close()
		return nil, errors.New("runtime is live but ownership requires reconciliation: " + err.Error())
	}
	// Match the session daemon's RuntimeEntry, which records the admitted cwd.
	route.cwd = opts.CWD
	route.scopedMCP, opts.ScopedMCP = opts.ScopedMCP, nil
	if computer != nil {
		b.bindComputer(cfg.Context, task, route, computer)
		computer = nil
	}
	route.userSteer = opts.BossAuthorize == nil && !opts.BossCoordinator && owner.SupportsUserSteer(opts.Provider)
	route.userInputActions = opts.Provider == "muse" && owner.SupportsMuseInputActions()
	route.localQueue = cfg.LocalAgent != nil && opts.BossAuthorize == nil && !opts.BossCoordinator
	// The Boss delegates code research. Planners research their own workspace.
	if b.Maps != nil && provisioned && (!opts.BossCoordinator || b.Sessions.IsPlanning(task)) {
		b.bindIndex(cfg.Context, route, opts.CWD)
	}
	if opts.BossAuthorize != nil && !opts.BossCoordinator {
		route.composer = b.Start.AuthorizeComposer
	}
	if opts.BossAuthorize != nil || opts.BossCoordinator {
		if opts.BossCoordinator {
			route.counselQueue = b.Start.CounselQueue
		}
		route.reports = b.Start.AuthorizeReport
		if contextualize := b.Start.BossQueueContext; contextualize != nil {
			route.bossQueueContext = func(ctx context.Context, task string) (string, func(context.Context, *sql.Conn) error, error) {
				return contextualize(ctx, task, runtime)
			}
		}
	}
	retireStartup := func() {
		b.mu.Lock()
		if b.routes[task] == route {
			delete(b.routes, task)
			route.retire()
			if route.pump != nil {
				route.pump.cancel()
			}
			b.Hub.EndRuntime(task, &runtime)
		}
		b.mu.Unlock()
		route.mu.Unlock()
		_ = owner.Close()
	}
	pump, err := b.startRuntimeEventsLocked(ctx, cfg.Context, task, runtime, route)
	if err != nil {
		retireStartup()
		return nil, errors.New("runtime is live but event supervision requires reconciliation: " + err.Error())
	}
	if cfg.IngressBackend != nil {
		ingressBackend := cfg.IngressBackend
		if counsel {
			ingressBackend = counselIngress{backend: ingressBackend, task: task, runtime: runtime, access: cfg.CounselAccess}
		} else if employee && (cfg.EmployeeComputer != nil || cfg.EmployeeAgent != nil) {
			ingressBackend = employeeAgentIngress{backend: ingressBackend, task: task, runtime: runtime, authorize: computerGrant, grant: agentGrant}
		}
		ingress, err := owner.StartIngressService(cfg.Context, runtime, func(ctx context.Context, task, runtime string, forwarded runtimeipc.ForwardedRequest) json.RawMessage {
			if forwarded.DeferredExecution {
				return transport.ExecuteDeferredAgentIngress(ctx, ingressBackend, task, runtime, forwarded.RequestID, forwarded.Subject)
			}
			return transport.ExecuteAgentIngress(ctx, ingressBackend, task, runtime, forwarded.RequestID, forwarded.Subject)
		}, cfg.CertifyAgentRead && !employee)
		if err != nil {
			retireStartup()
			return nil, errors.New("runtime is live but ingress supervision requires reconciliation: " + err.Error())
		}
		go func() {
			err := <-ingress
			if err != nil && !errors.Is(err, context.Canceled) {
				cfg.OnIngressExit(task, runtime, err)
			}
		}()
	}
	if cfg.Context.Err() != nil || route.pump == nil || route.pump.stopped.Load() {
		retireStartup()
		return nil, errors.New("runtime supervision stopped during startup")
	}
	if err := owner.ActivateDaemonRoute(ctx, runtime); err != nil {
		retireStartup()
		return nil, errors.New("runtime is live but daemon route requires reconciliation: " + err.Error())
	}
	if route.pump.wake != nil {
		route.queueReady = true
		select {
		case route.pump.wake <- struct{}{}:
		default:
		}
	}
	route.mu.Unlock()
	if computerErr != nil {
		detail := computerErr.Error()
		payload, _ := json.Marshal(map[string]any{"message": "Computer Use could not start; the session will continue without it. Details: " + detail, "i18n": map[string]any{"key": "errors.computer_use_start_failed", "args": map[string]string{"error": detail}}})
		b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "localizedError", Payload: payload}, true)
	}
	if unsupportedSubagents && !reattached {
		provider := providerDisplayNames[opts.Provider]
		payload, _ := json.Marshal(map[string]any{"message": "Named subagents are unavailable for " + provider + "; this session will run without the Goddard helper roster.",
			"i18n": map[string]any{"key": "errors.subagents_unsupported_provider", "args": map[string]string{"provider": provider}}})
		b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "localizedError", Payload: payload}, true)
	}
	go func() { exit := <-pump; cfg.OnExit(task, runtime, exit) }()
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "started", "supportsSteer": route.userSteer, "supportsUserInputActions": route.userInputActions}})
}

type stoppedRecoveryOwner interface {
	stableStopper
	Close() error
	ReplayStoppedProviderSwitch(context.Context, uint64, uint64, func() (string, error), func([]storage.StableDriverEvent)) error
}

// recoverStoppedStart reserves the route before publishing replay. Other route
// users wait until replay and retirement finish and cannot command this owner.
func (b *StableRuntimeBackend) recoverStoppedStart(ctx context.Context, task, runtime string, owner stoppedRecoveryOwner) error {
	route := &stableStopRoute{runtime: runtime, owner: owner, settingsGate: make(chan struct{}, 1), retired: make(chan struct{})}
	route.mu.Lock()
	defer route.mu.Unlock()
	b.mu.Lock()
	if b.routes[task] != nil {
		b.mu.Unlock()
		_ = owner.Close()
		return errors.New("daemon session already has a runtime")
	}
	if b.routes == nil {
		b.routes = make(map[string]*stableStopRoute)
	}
	b.routes[task] = route
	b.Hub.BeginRuntime(task, runtime)
	b.mu.Unlock()
	newID := b.NewID
	if newID == nil {
		newID = runtimeUUID
	}
	now := time.Now()
	seconds, millis := uint64(now.Unix()), uint64(now.UnixMilli())
	if b.Now != nil {
		seconds = b.Now()
		millis = seconds * 1000
	}
	err := owner.ReplayStoppedProviderSwitch(ctx, seconds, millis, newID, func(events []storage.StableDriverEvent) {
		for _, event := range events {
			if event.Kind != "processExited" {
				b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: event.Kind, Payload: event.Payload}, event.Replayable)
			}
		}
	})
	b.mu.Lock()
	if b.routes[task] == route {
		delete(b.routes, task)
		route.retire()
		if errors.Is(err, storage.ErrSwitchReplayChanged) {
			b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "processExited", Payload: json.RawMessage("null")}, false)
		}
		b.Hub.EndRuntime(task, &runtime)
	}
	b.mu.Unlock()
	_ = owner.Close()
	return err
}
