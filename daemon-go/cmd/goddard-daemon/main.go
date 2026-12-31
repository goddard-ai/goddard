// Command goddard-daemon is the Go daemon candidate under development.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"math"
	"net"
	"net/http"
	"os"
	"os/signal"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
	"github.com/goddard-ai/goddard/daemon-go/internal/power"
	"github.com/goddard-ai/goddard/daemon-go/internal/providerbridge"
	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/startup"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/subagents"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/usage"
	"github.com/goddard-ai/goddard/daemon-go/internal/whistle"
)

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[1:], os.Stdout, os.Stderr); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

// Only debug bundles use the watcher's data directory. An empty root would
// silently select release storage in startup.OpenState.
var debugBuild string

func daemonDataRoot(debug bool) (string, error) {
	if !debug {
		return "", nil
	}
	dir := os.Getenv("GODDARD_DATA_DIR")
	if dir == "" {
		return "", errors.New("debug daemon requires GODDARD_DATA_DIR")
	}
	return filepath.Abs(dir)
}

func run(ctx context.Context, args []string, stdout, stderr io.Writer) error {
	if len(args) > 0 && args[0] == "--provider-bridge" {
		if len(args) >= 2 && args[1] == "muse" {
			return providerbridge.RunMuse(ctx, args[2:], os.Stdin, stdout)
		}
		if len(args) >= 2 && args[1] == "openCode" {
			return providerbridge.RunOpenCode(ctx, args[2:], os.Stdin, stdout)
		}
		if len(args) >= 2 && args[1] == "deepSeek" {
			return providerbridge.RunDeepSeek(ctx, args[2:], os.Stdin, stdout)
		}
		if len(args) >= 2 && args[1] == "copilot" {
			return providerbridge.RunCopilot(ctx, args[2:], os.Stdin, stdout)
		}
		if len(args) >= 2 && (args[1] == "pi" || args[1] == "ohMyPi") {
			return providerbridge.RunPi(ctx, args[1], args[2:], os.Stdin, stdout)
		}
		if len(args) >= 2 && args[1] == "amp" {
			return providerbridge.RunAmp(ctx, args[2:], os.Stdin, stdout)
		}
		if len(args) < 2 || args[1] != "claude" {
			return errors.New("unknown provider bridge")
		}
		return providerbridge.RunClaude(ctx, args[2:], os.Stdin, stdout)
	}
	flags := flag.NewFlagSet("goddard-daemon", flag.ContinueOnError)
	flags.SetOutput(stderr)
	enableBoss := flags.Bool("enable-boss-dispatch", false, "enable Go dispatch for an existing Boss roster")
	agentHelper := flags.String("agent-helper", "", "absolute goddard-agent executable for local task ingress")
	bossAgentHelper := flags.String("boss-agent-helper", "", "absolute goddard-agent executable for scoped Boss runtime ingress")
	bind := flags.String("bind", "127.0.0.1:0", "daemon listen address")
	allowRemote := flags.Bool("allow-non-loopback", false, "allow a non-loopback listen address")
	parentPID := flags.Uint("parent-pid", 0, "exit after the supervising process exits")
	origins := make(map[string]struct{})
	flags.Func("allow-origin", "allow an exact browser origin", func(origin string) error {
		if strings.TrimSpace(origin) == "" {
			return errors.New("--allow-origin requires an origin")
		}
		origins[origin] = struct{}{}
		return nil
	})
	if err := flags.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return nil
		}
		return err
	}
	if flags.NArg() != 0 {
		return fmt.Errorf("unknown argument %q", flags.Arg(0))
	}
	var parentSet bool
	flags.Visit(func(f *flag.Flag) { parentSet = parentSet || f.Name == "parent-pid" })
	if parentSet && (*parentPID == 0 || *parentPID > math.MaxInt32 || !startup.ParentMonitoringSupported()) {
		return errors.New("--parent-pid requires a supported positive process id")
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	if parentSet {
		go startup.WatchParent(ctx, uint32(*parentPID), cancel)
	}
	token := os.Getenv("GODDARD_DAEMON_TOKEN")
	if token == "" {
		return errors.New("Goddard daemon authentication token is missing")
	}
	for _, name := range []string{"GODDARD_DAEMON_TOKEN", "GODDARD_AGENT_TOKEN", "GODDARD_TASK_ID", "GODDARD_DAEMON_ADDRESS"} {
		if err := os.Unsetenv(name); err != nil {
			return err
		}
	}
	listener, err := net.Listen("tcp", *bind)
	if err != nil {
		return err
	}
	defer listener.Close()
	if addr := listener.Addr().(*net.TCPAddr); !addr.IP.IsLoopback() && !*allowRemote {
		return fmt.Errorf("refusing non-loopback daemon bind %s; pass --allow-non-loopback only after configuring authentication and exact browser origins", addr)
	}
	dataRoot, err := daemonDataRoot(debugBuild == "1")
	if err != nil {
		return err
	}
	state, err := startup.OpenState(ctx, dataRoot, nil, func(format string, args ...any) {
		fmt.Fprintf(stderr, format+"\n", args...)
	})
	if err != nil {
		return err
	}
	defer state.Close()
	hub, err := transport.NewHub()
	if err != nil {
		return err
	}
	cwd, err := os.Getwd()
	if err != nil {
		return err
	}
	bossCatalog := func(ctx context.Context) (backend.BossCatalogView, error) {
		return backend.ReadBossCatalog(ctx, state.DB)
	}
	source := &backend.LiveCatalogSource{Sessions: state.Live, DefaultCWD: cwd, Boss: bossCatalog}
	reads, windows := backend.SessionReads(state.DB, state.Live, bossCatalog)
	home, err := os.UserHomeDir()
	if err != nil {
		return err
	}
	projectlessRoot := filepath.Join(home, ".goddard", "projects")
	source.ProjectlessRoot = &projectlessRoot
	projectless := storage.NewProjectlessStore(projectlessRoot)
	metadata := &backend.FixtureMetadataBackend{
		SidebarPath: filepath.Join(state.Owner.Root(), "app.sidebar-receipts.json"),
		Sessions:    state.Live, Fallback: reads, Hub: hub, Projectless: projectless, AllowBossResidents: true,
		Blobs: storage.NewBlobStore(state.Owner.Root()),
	}
	root := state.Owner.Root()
	scratch := storage.NewScratchStore(root, state.Live)
	scratch.StartSweep()
	plans := storage.NewPlanDeliveryStore(root, state.Live)
	if err := plans.Sweep(); err != nil {
		return fmt.Errorf("sweep plan deliveries: %w", err)
	}
	catalog := &backend.CatalogBackend{
		DB:       state.DB,
		Prepare:  func(context.Context) error { scratch.StartSweep(); return nil },
		Snapshot: source.Snapshot, Fallback: metadata,
	}
	workspaceFiles := &backend.WorkspaceFileBackend{}
	assets := backend.TaskAssets(state.DB, state.Live, root, scratch, metadata.Blobs, catalog, workspaceFiles)
	workspaceFiles.OnLandingActivity = func(err error) {
		if err != nil {
			fmt.Fprintf(stderr, "could not save task landing status: %v\n", err)
			return
		}
		hub.BroadcastTaskStateChanged(nil)
	}

	stopLanding, err := workspaceFiles.StartLandingQueue(ctx, hub)
	if err != nil {
		return err
	}
	defer stopLanding()

	readSettings := func() ([]byte, error) { return readDaemonSettings(home, root) }
	awake := power.New(stderr)
	defer awake.Close()
	initialSettings, err := readSettings()
	if err != nil {
		return err
	}
	if err := awake.Apply(initialSettings); err != nil {
		return fmt.Errorf("read keep-awake setting: %w", err)
	}
	workspaceFiles.ReadSubmissionSettings = readSettings
	workspaceFiles.SubmissionDataRoot = root
	workspaceFiles.SubmissionProjectless = projectless
	toolsEnabled := func() bool {
		raw, err := readSettings()
		var settings struct {
			Enabled bool `json:"agent_tools_enabled"`
		}
		return err == nil && json.Unmarshal(raw, &settings) == nil && settings.Enabled
	}
	wireframes := &backend.WireframeBackend{DB: state.DB, Sessions: state.Live, Hub: hub, Root: root, ReadSettings: readSettings, Fallback: assets}
	search := &backend.AgentSearchBackend{DB: state.DB, Sessions: state.Live, Fallback: wireframes, ToolsEnabled: toolsEnabled}
	history := &backend.AgentHistoryBackend{DB: state.DB, Sessions: state.Live, ToolsEnabled: toolsEnabled, Fallback: search}
	agentReads := &backend.AgentReadBackend{DB: state.DB, Sessions: state.Live, Fallback: history, ToolsEnabled: toolsEnabled}
	drafts := &backend.ComposerDraftBackend{
		Store: storage.NewComposerDraftStore(root), Fallback: agentReads,
		Enabled: func(context.Context) bool {
			raw, err := readSettings()
			if err != nil {
				return false
			}
			var doc struct {
				Enabled bool `json:"composer_drafts_experiment_enabled"`
			}
			return json.Unmarshal(raw, &doc) == nil && doc.Enabled
		},
	}
	var validateMCP storage.CandidateMCPSettingsValidator
	settingsPath := filepath.Join(home, ".goddard", "settings.json")
	secretStore := storage.NewSecretStore(state.Owner.Root())
	settings := &backend.CandidateSettingsBackend{
		ComputerUsePrincipal: func(ctx context.Context, task string) (bool, error) {
			role, err := boss.ReadProjectSubmissionRole(ctx, state.DB, task)
			return role.BossPrincipal(), err
		},
		Usage:            &usage.Scanner{DataDir: state.Owner.Root()},
		InferenceSecrets: secretStore,
		Read:             readSettings, Hub: hub, Fallback: &backend.DictationBackend{Model: whistle.New(root, home), Fallback: drafts},
		EvalLogPath: filepath.Join(home, ".goddard", "eval-decisions.jsonl"),
		CustomCommands: &backend.CustomCommandBackend{
			Owner: storage.CandidateCustomCommands{Path: settingsPath, Read: readSettings},
			Hub:   hub,
			Managed: func(ctx context.Context, task string) (bool, error) {
				return boss.ReadManagedSettingsRole(ctx, state.DB, task)
			},
		},
		Write: func(ctx context.Context, current, proposed []byte) (json.RawMessage, error) {
			saved, err := storage.SaveCandidateSettings(ctx, settingsPath, current, proposed, validateMCP, secretStore)
			if err != nil {
				return nil, err
			}
			return saved, awake.Apply(saved)
		},
		SetIntegrationProviders: func(current []byte, id string, providers json.RawMessage) (json.RawMessage, error) {
			return storage.SaveCandidateIntegrationProviders(settingsPath, current, id, providers, validateMCP)
		},
	}
	shell, err := backend.NewDefaultProviderShellOwner()
	if err != nil {
		return fmt.Errorf("provider discovery: %w", err)
	}
	automations := &backend.AutomationReads{Path: filepath.Join(root, "automations.json"), Publish: hub.BroadcastAutomationsChanged, Fallback: settings}
	daemonName := strings.TrimSpace(os.Getenv("USER"))
	if daemonName == "" {
		daemonName = "Goddard"
	}
	executable, err := os.Executable()
	if err != nil {
		return err
	}
	friendStore := &friends.Store{LinksDir: friends.TransferLinksDirectory(home), Dir: filepath.Join(root, "share"), DefaultName: daemonName, Publish: hub.BroadcastFriendsChanged}
	peers := friends.NewNetwork(ctx, friendStore, filepath.Join(filepath.Dir(executable), "goddard-iroh"))
	peers.ReceiveFile = func(ctx context.Context, peer, sender, title, path string, note *string, total uint64) (string, error) {
		id, err := state.Live.ReceiveFriendFile(ctx, friendStore.Dir, peer, sender, title, path, note, total)
		if err == nil {
			hub.BroadcastTaskStateChanged(nil)
		}
		return id, err
	}
	peers.ReceiveChat = func(ctx context.Context, peer, sender, title, text string) (string, error) {
		id, err := state.Live.ReceiveFriendChat(ctx, friendStore.Dir, peer, sender, title, text)
		if err == nil {
			hub.BroadcastTaskStateChanged(nil)
		}
		return id, err
	}
	peers.Cleanup = backend.FriendCleanup(friendStore.Dir)
	peers.DefaultBranch = backend.FriendDefaultBranch
	peers.Repositories = backend.FriendRepositories(state.Live)
	peers.ListSessions = backend.FriendSessionSource(state.Live)
	peers.SetSessionHub(hub, state.Live.Hydrate)
	peers.FetchReviewNotes = workspaceFiles.FetchReviewNotes
	peers.ReviewChanged = hub.BroadcastReviewChanged
	workspaceFiles.NotifyReview = peers.NotifyReview
	peers.StartSync(backend.FriendGit{Dir: friendStore.Dir})
	workspaceFiles.NotifyPush = peers.NotifyPush
	workspaceFiles.NoteRepoActivity = peers.NoteRepoActivity
	defer peers.Close()
	contacts := &backend.FriendsBackend{Store: friendStore, Network: peers, RenameSessions: state.Live.RenameFriendSessions, Fallback: automations}
	pairing, err := backend.OpenPairing(filepath.Join(root, "paired-clients.json"), daemonName, hub, contacts)
	if err != nil {
		return fmt.Errorf("load paired clients: %w", err)
	}
	probe := &backend.FixtureProviderProbeBackend{
		DataDir:  state.Owner.Root(),
		Sessions: state.Live, ReadSettings: readSettings, Hub: hub,
		Config: providers.FastProbeConfig{
			Environment: providers.CurrentSearchEnvironment(),
			CacheDir:    filepath.Join(root, "model-cache"), Translate: localization.Translate,
		},
		Shell: shell, Fallback: pairing,
	}
	settings.PlanProviders = probe
	workspaceFiles.CommandProbe = probe
	memory, err := storage.OpenMemoryRecovery(state.Owner.Root())
	if err != nil {
		return fmt.Errorf("load memory recovery: %w", err)
	}
	runtimeCtx, stopRuntime := context.WithCancel(ctx)
	pressure := memory.WatchPressure(runtimeCtx)
	runtime := &backend.StableRuntimeBackend{
		MemoryRecovery: memory,
		Hub:            hub, Sessions: state.Live, Projectless: projectless, RecoveryWindow: windows.ReadWindow, Fallback: probe,
		Scratch: scratch, Plans: plans, AgentAskEnabled: toolsEnabled,
		Maps: &backend.ProjectMaps{DB: state.DB, Settings: settings},
	}
	defer func() { stopRuntime(); runtime.WaitComputerShutdown() }()
	settings.ComputerRuntime = runtime
	resolveAutomationProvider := configuredProviderResolver(probe, readSettings)
	runtime.ResolveForkBinary = resolveAutomationProvider
	runtime.CheckpointWorkspace = workspaceFiles
	workspaceFiles.RecoverTaskWorkspace = runtime.RecoverTaskWorkspace
	automations.KnownTask = func(task string) bool {
		row, err := state.Live.Get(task)
		return err == nil && row != nil
	}
	automations.Dispatch = func(ctx context.Context, run storage.ExistingAutomationRun) error {
		return runtime.DispatchExistingAutomation(ctx, run, resolveAutomationProvider)
	}
	metadata.BindRuntime(runtime)
	metadata.ArchiveAuthority = backend.ArchiveAuthority(state.DB, toolsEnabled)
	runtimeRoot, binary := os.Getenv("WAKU_STABLE_RUNTIME_ROOT"), os.Getenv("WAKU_RUNTIME_HOST_BIN")
	if binary == "" {
		sibling := filepath.Join(filepath.Dir(executable), "waku-runtime-host")
		if _, err := os.Stat(sibling); runtimeRoot != "" || err == nil {
			binary = sibling
		} else if !errors.Is(err, os.ErrNotExist) {
			return err
		}
	}
	if binary != "" {
		root := runtimeRoot
		if root == "" {
			root = filepath.Join(state.Owner.Root(), "runtime", "goddard")
		}
		executables := hostExecutables(initialSettings, probe.Config.Environment)
		executables.Bridge = executable
		host, err := runtimeipc.EnsureHost(runtimeCtx, root, "goddard", binary, executables)
		if err != nil {
			return fmt.Errorf("runtime host startup: %w", err)
		}
		hello := runtimeipc.CurrentHello()
		controller, capabilities, err := runtimeipc.DialController(runtimeCtx, host.Root, host.Controller, hello)
		if err != nil {
			return fmt.Errorf("runtime host capabilities: %w", err)
		}
		_ = controller.Close()
		hello = runtimeipc.AgentPromptHello(capabilities)
		persistentCodex := strings.Contains(capabilities.AdapterVersions["codex"], "+persistent.")

		var integrationAddress, integrationToken string
		var files *integrations.FileDelivery
		var integrationProxy *integrations.Proxy
		if strings.Contains(capabilities.AdapterVersions["codex"], "+http-mcp.1") {
			credentials := &integrations.CredentialManager{Store: secretStore}
			settings.ConnectIntegration = func(ctx context.Context, current []byte, id, variant, key string, providers json.RawMessage) (json.RawMessage, error) {
				selected, err := integrations.CatalogVariantID(id, variant)
				if err != nil {
					return nil, err
				}
				if key == "" {
					return storage.ConnectCandidateIntegration(settingsPath, current, id, selected, "needsAuth", providers, validateMCP, nil)
				}
				return storage.ConnectCandidateIntegration(settingsPath, current, id, selected, "connected", providers, validateMCP, func() error {
					return credentials.StoreAPIKey(ctx, id, key)
				})
			}
			oauth, err := installIntegrationOAuth(runtimeCtx, settings, settingsPath, credentials, stderr)
			if err != nil {
				return err
			}
			defer oauth.Close()

			settings.DisconnectIntegration = func(ctx context.Context, current []byte, id string) (json.RawMessage, error) {
				updated, err := storage.DisconnectCandidateIntegration(settingsPath, current, id, validateMCP)
				if err != nil {
					return nil, err
				}
				// Only catalog IDs own integration credentials. Historical
				// selections can be removed without touching other secrets.
				if _, err := integrations.CatalogVariantID(id, ""); err != nil {
					return updated, nil
				}
				cleanup, cancel := context.WithTimeout(context.WithoutCancel(ctx), 10*time.Second)
				defer cancel()
				if err := credentials.Remove(cleanup, id); err != nil {
					fmt.Fprintln(stderr, "integration credential cleanup failed")
				}
				return updated, nil
			}

			resolve := integrations.SettingsResolver(func() []byte {
				raw, _ := readSettings()
				return raw
			}, integrations.CatalogResolver(credentials))
			listener, proxy, token, err := integrations.ListenProxy(runtimeCtx, state.Owner.Root(), resolve)
			if err != nil {
				return fmt.Errorf("integration proxy startup: %w", err)
			}
			defer listener.Close()
			defer proxy.Close()
			var ok bool
			integrationProxy, ok = proxy.Handler.(*integrations.Proxy)
			if !ok {
				return errors.New("missing integration proxy authority")
			}
			integrationAddress, integrationToken = listener.Addr().String(), token
			files = &integrations.FileDelivery{
				Goose:    slices.Contains(capabilities.Capabilities, "goose-mcp-v1"),
				Bridge:   slices.Contains(capabilities.Capabilities, "bridge-mcp-stdin-v1"),
				ACPStdio: slices.Contains(capabilities.Capabilities, "acp-stdio-mcp-v1"),
				Home:     home, Address: integrationAddress, Token: token, Read: readSettings,
			}
			if slices.Contains(capabilities.Capabilities, "acp-http-mcp-v1") {
				files.HTTP = integrations.OpenCapabilities(filepath.Join(state.Owner.Root(), "integration-http-capable-providers.json"))
			}
			settings.RefreshIntegrations = func() {
				files.Refresh(func(provider string) { fmt.Fprintf(stderr, "could not sync %s integration configuration\n", provider) })
			}
			settings.RefreshIntegrations()
			go func() {
				if err := proxy.Serve(listener); err != nil && !errors.Is(err, http.ErrServerClosed) {
					fmt.Fprintln(stderr, "integration proxy stopped")
				}
			}()
		}

		codexStdio := strings.Contains(capabilities.AdapterVersions["codex"], "+stdio-mcp.1")
		validateMCP = func(current, proposed []byte) error {
			if files != nil {
				return files.Validate(current, proposed, codexStdio)
			}
			return integrations.ValidateStableMCPUpdate(current, proposed, codexStdio, integrationAddress, integrationToken)
		}

		manager := storage.NewStableRuntimeManager(state.Live, &runtimeipc.ControllerRegistry{})
		if files != nil {
			manager.RecordHTTPMCP = func(provider string, supported bool) {
				if err := files.RecordHTTP(provider, supported); err != nil {
					fmt.Fprintln(stderr, "could not update ACP HTTP integration capability")
				}
			}
		}
		if _, err := manager.ClaimDaemonRouteEpoch(runtimeCtx, host.Root, host.Controller, hello); err != nil {
			return fmt.Errorf("runtime route claim: %w", err)
		}
		runtime.Start = &backend.StableStartConfig{
			Manager: manager, Root: host.Root, Credential: host.Controller, Hello: hello,
			Context: runtimeCtx, IngressBackend: runtime, ComputerUseExperiment: settings.ComputerUseExperiment, SavedComputerUse: settings.SavedComputerUse, PersistentCodex: persistentCodex,
			EnsureOpenCode: func(ctx context.Context) error {
				if !probe.EnsureOpenCodeService(ctx, executables.OpenCode) {
					return errors.New("OpenCode service unavailable")
				}
				return nil
			},
			ValidateLaunch: func(provider string) error {
				// Unversioned hosts do not advertise their registry. Leave those
				// launches to host admission, as before.
				if len(capabilities.AdapterVersions) > 0 {
					if _, ok := capabilities.AdapterVersions[provider]; !ok {
						return errors.New("the runtime host has no adapter for this provider")
					}
				}
				return nil
			},
			LaunchSubagents: func(provider string) (subagents.Choices, error) {
				raw, err := readSettings()
				if err != nil {
					return nil, err
				}
				return storage.SubagentChoices(raw, provider)
			},
			LaunchMCP: func(provider string, managed bool) (storage.MCPLaunch, error) {
				if files.SupportsBridge(provider) {
					return files.LaunchBridge(provider)
				}
				if files.SupportsStdio(provider) {
					return files.LaunchACP(provider, managed)
				}
				if files.Handles(provider) {
					return storage.MCPLaunch{}, files.Prepare(provider, managed)
				}
				stdio := provider == "codex" && codexStdio
				return providerLaunchMCP(home, state.Owner.Root(), provider, stdio, integrationAddress, integrationToken)
			},
			OnIngressExit: func(_, _ string, err error) {
				if err != nil && runtimeCtx.Err() == nil {
					fmt.Fprintf(stderr, "runtime ingress service: %v\n", err)
				}
			},
			OnExit: func(_, _ string, exit backend.RuntimePumpExit) {
				if exit.Err != nil && runtimeCtx.Err() == nil {
					fmt.Fprintf(stderr, "runtime event pump: %v\n", exit.Err)
				}
			},
		}
		if files != nil {
			runtime.Start.ManagedMCP = func(ctx context.Context, task, provider string, coordinator bool) (storage.ScopedMCP, error) {
				assignment := "coordinator"
				var ids []string
				authorize := func(context.Context, string) bool { return false }
				if !coordinator {
					var err error
					assignment, ids, authorize, err = boss.EmployeeIntegrations(ctx, state.DB, task)
					if err != nil {
						return nil, err
					}
				}
				return files.Managed(integrationProxy, task, provider, assignment, ids, codexStdio, authorize)
			}
		}
		runtime.Start.ConfigureComputerUse(metadata.Blobs)
		if err := configureLocalAgents(runtimeCtx, state, runtime, settings, home, executable, *agentHelper, stderr); err != nil {
			return err
		}
	}
	exposure := &exposureService{ctx: ctx}
	defer exposure.set(nil)
	runtime.Fallback = backend.ExposureBackend{Set: exposure.set, Fallback: runtime.Fallback}
	terminalCount, tryTerminalCount, stopTerminals := installTerminals(runtime, root)
	defer stopTerminals()
	connection := &transport.ExperimentalConnection{}
	stats := &backend.DaemonStatsBackend{
		Pools:    &connection.Pools,
		Fallback: runtime.Fallback,
		Runtime:  runtime, TryTerminalCount: tryTerminalCount,
		Report: func(err error) { fmt.Fprintf(stderr, "daemon stats: %v\n", err) },
	}
	stopStats := backend.StartDaemonStats(ctx, root, stats)
	runtime.Fallback = stats
	cleanShutdown := false
	defer func() { stopStats(cleanShutdown) }()
	if parentSet {
		runtime.IdleGate = &transport.IdleShutdownGate{Idle: func() bool {
			return runtime.ReplacementIdle(runtimeCtx, state.DB, automations, terminalCount)
		}}
		automations.IdleGate = runtime.IdleGate
	}
	bossEnabled := *enableBoss
	if !bossEnabled {
		raw, err := readSettings()
		if err != nil {
			return err
		}
		var doc struct {
			Enabled bool `json:"boss_experiment_enabled"`
		}
		if err := json.Unmarshal(raw, &doc); err != nil {
			return fmt.Errorf("read Boss experiment setting: %w", err)
		}
		bossEnabled = doc.Enabled
	}
	if bossEnabled {
		if runtime.Start == nil {
			return errors.New("Boss dispatch requires the stable runtime host")
		}
		runtime.Start.ClassifyInstruction = settings.InstructionCandidate
		stop, err := startBoss(runtimeCtx, state, runtime, probe, home, *bossAgentHelper, readSettings, stderr)
		if err != nil {
			return err
		}
		defer stop()
		metadata.SidebarBoss = runtime.SidebarBoss
	}
	if runtime.Start != nil {
		stopReaper := runtime.StartIdleReaper(runtimeCtx, pressure, readSettings, func(err error) { fmt.Fprintf(stderr, "idle runtime cleanup: %v\n", err) })
		defer stopReaper()
	}
	stopPromptStarts := runtime.StartLocalPromptWorker(runtimeCtx, func(err error) { fmt.Fprintf(stderr, "agent prompt startup: %v\n", err) })
	defer stopPromptStarts()
	if err := automations.RecoverRuns(runtimeCtx, state.DB); err != nil {
		automations.Dispatch = nil
		fmt.Fprintf(stderr, "automation dispatch disabled after recovery error: %v\n", err)
	} else {
		stopAutomationDispatch := automations.StartDispatchWorker(runtimeCtx, func(err error) {
			fmt.Fprintf(stderr, "automation dispatch: %v\n", err)
		})
		defer stopAutomationDispatch()
		automationDone := make(chan struct{})
		go func() {
			defer close(automationDone)
			ticker := time.NewTicker(time.Second)
			defer ticker.Stop()
			for {
				select {
				case <-runtimeCtx.Done():
					return
				case now := <-ticker.C:
					leave, err := automations.IdleGate.Enter()
					if err != nil {
						continue
					}
					err = errors.Join(automations.ReconcileRuns(runtimeCtx, state.DB), automations.DispatchDue(runtimeCtx, now))
					leave()
					if err != nil && runtimeCtx.Err() == nil {
						fmt.Fprintf(stderr, "automation runs: %v\n", err)
					}
				}
			}
		}()
		defer func() {
			stopRuntime()
			<-automationDone
		}()
	}
	dispatch := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: runtime, ManagesTerminalStart: true}
	connection.Dispatcher, connection.Runtime = dispatch, transport.NewRuntimeQueues(dispatch)
	if parentSet {
		connection.Shutdown = cancel
		connection.IdleGate = automations.IdleGate
	}
	handler := &transport.Server{
		ProtocolVersion: transport.CurrentProtocolVersion, PrimaryToken: token,
		AllowedOrigins: origins, Handle: connection.Handle,
		Pair: pairing.Pair, Credentials: pairing,
		Capabilities: transport.HelloCapabilities{LandingReceiptsAvailable: true, LandingQueueAvailable: true},
	}
	exposure.handler = func(config *backend.ExposureConfig) http.Handler {
		copy := *handler
		copy.PrimaryToken = config.Token
		copy.AllowedOrigins = make(map[string]struct{}, len(config.AllowedOrigins))
		for _, origin := range config.AllowedOrigins {
			copy.AllowedOrigins[origin] = struct{}{}
		}
		return automations.WithWebhookRoute(&copy)
	}
	exposure.advert = func(addr *net.TCPAddr) func() {
		if !addr.IP.IsLoopback() {
			go peers.Start()
		}
		stop, err := startup.StartLANAdvert(ctx, root, daemonName, addr, transport.CurrentProtocolVersion, stderr)
		if err != nil {
			fmt.Fprintf(stderr, "could not advertise the daemon on the LAN: %v\n", err)
		}
		return stop
	}
	server := &http.Server{Handler: automations.WithWebhookRoute(handler), BaseContext: func(net.Listener) context.Context { return ctx }}
	if stopAdvert := exposure.advert(listener.Addr().(*net.TCPAddr)); stopAdvert != nil {
		defer stopAdvert()
	}
	ready := transport.DaemonReady{
		Address: listener.Addr().String(), ProtocolVersion: transport.CurrentProtocolVersion, PID: os.Getpid(),
	}
	if err := json.NewEncoder(stdout).Encode(ready); err != nil {
		return err
	}
	stop := context.AfterFunc(ctx, func() { _ = server.Close() })
	defer stop()
	if err := server.Serve(listener); !errors.Is(err, http.ErrServerClosed) {
		return err
	}
	cleanShutdown = true
	return nil
}

// Read the release settings first, following the Rust daemon's legacy
// fallback. The candidate does not migrate settings or their credentials.
func providerLaunchMCP(home, dataDir, provider string, stdio bool, proxyAddress, proxyToken string) (storage.MCPLaunch, error) {
	raw, err := readDaemonSettings(home, dataDir)
	if err != nil {
		return storage.MCPLaunch{}, err
	}
	return integrations.StableRuntimeMCPServers(raw, provider, stdio, proxyAddress, proxyToken)
}

func readDaemonSettings(home, dataDir string) ([]byte, error) {
	for _, path := range []string{filepath.Join(home, ".goddard", "settings.json"), filepath.Join(dataDir, "settings.json")} {
		raw, err := os.ReadFile(path)
		if errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err != nil {
			return nil, fmt.Errorf("read daemon settings: %w", err)
		}
		return raw, nil
	}
	return (storage.PartialDaemonSettingsCodec{}).DefaultDocument(), nil
}

// Only local daemon settings can supply executable overrides to a new host.
// Never use a client start request to configure the host's trusted registry.
func hostExecutables(raw []byte, env providers.SearchEnvironment) runtimeipc.HostExecutables {
	var settings struct {
		Overrides map[string]string `json:"provider_binary_overrides"`
	}
	if json.Unmarshal(raw, &settings) != nil {
		return runtimeipc.HostExecutables{}
	}
	resolve := func(provider string) string {
		if path, ok := env.ResolveOverride(settings.Overrides[provider]); ok && filepath.IsAbs(path) {
			return path
		}
		return ""
	}
	return runtimeipc.HostExecutables{
		Muse:        resolve("muse"),
		OpenCode:    resolve("openCode"),
		DeepSeek:    resolve("deepSeek"),
		Copilot:     resolve("copilot"),
		Antigravity: resolve("antigravity"),
		Amp:         resolve("amp"),
		Pi:          resolve("pi"),
		OhMyPi:      resolve("ohMyPi"),
		Claude:      resolve("claude"),
		Grok:        resolve("grok"),
		Cursor:      resolve("cursor"),
		Devin:       resolve("devin"),
		Goose:       resolve("goose"),
		Droid:       resolve("droid"),
		Fx:          resolve("fx"),
		Kimi:        resolve("kimi"),
	}
}

func configuredProviderResolver(probe *backend.FixtureProviderProbeBackend, readSettings func() ([]byte, error)) func(context.Context, string) (string, error) {
	return func(ctx context.Context, provider string) (string, error) {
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
	}
}
