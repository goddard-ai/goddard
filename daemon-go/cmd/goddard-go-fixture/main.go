// Command goddard-go-fixture runs the incomplete Go daemon against explicitly
// marked test data. It is not the desktop daemon or a shipping entry point.
package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	_ "github.com/mattn/go-sqlite3"
)

const fixtureMarker = ".goddard-go-fixture"

type fixtureOrigins []string

func (o *fixtureOrigins) String() string { return strings.Join(*o, ",") }
func (o *fixtureOrigins) Set(value string) error {
	if strings.TrimSpace(value) == "" {
		return errors.New("--allow-origin requires an origin")
	}
	*o = append(*o, value)
	return nil
}

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[1:], os.Stdout, os.Stderr); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

type fixtureDependencies struct {
	OAuthOpen   func(string) error
	OAuthTarget func([]byte, string) (string, *string, error)
}

func run(ctx context.Context, args []string, stdout, stderr io.Writer) error {
	return runWithDependencies(ctx, args, stdout, stderr, fixtureDependencies{})
}

func runWithDependencies(ctx context.Context, args []string, stdout, stderr io.Writer, deps fixtureDependencies) error {
	flags := flag.NewFlagSet("goddard-go-fixture", flag.ContinueOnError)
	flags.SetOutput(stderr)
	bind := flags.String("bind", "127.0.0.1:0", "loopback listen address")
	parentPID := flags.Uint("parent-pid", 0, "exit after the supervising process exits")
	var origins fixtureOrigins
	flags.Var(&origins, "allow-origin", "allow an exact browser origin")
	fixtureDir := flags.String("fixture-dir", "", "marked fixture data directory")
	migrationDir := flags.String("migration-dir", "", "repository SQL migrations directory")
	defaultCWD := flags.String("default-cwd", "", "fixture default working directory")
	projectlessRoot := flags.String("projectless-root", "", "fixture projectless workspace root")
	runtimeRoot := flags.String("runtime-root", "", "optional isolated fixture runtime host root")
	runtimeDiscover := flags.Bool("runtime-discover", false, "discover or launch the isolated fixture runtime host")
	runtimeNamespace := flags.String("runtime-namespace", "goddard", "fixture runtime namespace")
	runtimeBinary := flags.String("runtime-host-bin", "", "optional fixture runtime host binary")
	bossBinary := flags.String("fixture-boss-provider-bin", "", "enable isolated Boss dispatch with an absolute provider executable")
	draftsEnabled := flags.Bool("composer-drafts-enabled", true, "enable the fixture composer drafts experiment")
	partialSettings := flags.Bool("partial-settings", false, "enable the isolated partial settings service")
	agentAsk := flags.Bool("experimental-agent-ask", false, "enable isolated agent question handling")
	agentHelper := flags.String("experimental-agent-helper", "", "absolute agent helper path for isolated managed launches")
	partialProviderProbe := flags.Bool("partial-provider-probe", false, "enable isolated provider probes")
	providerShell := flags.String("provider-shell", "", "optional absolute shell or auto for isolated provider environment capture")
	integrationProxy := flags.Bool("integration-proxy", false, "enable the isolated experimental integration proxy")
	providerFiles := flags.Bool("integration-json-provider-files", false, "write isolated fixture provider JSON files at startup")
	integrationOAuth := flags.Bool("integration-oauth", false, "enable browser authorization in the isolated fixture")
	if err := flags.Parse(args); err != nil {
		return err
	}
	if flags.NArg() != 0 || *fixtureDir == "" || *migrationDir == "" {
		return errors.New("fixture-dir and migration-dir are required")
	}
	if uint64(*parentPID) > uint64(^uint32(0)) {
		return errors.New("--parent-pid is not a valid process id")
	}
	hasParent := false
	flags.Visit(func(f *flag.Flag) {
		if f.Name == "parent-pid" {
			hasParent = true
		}
	})
	if hasParent && !fixtureParentSupported() {
		return errors.New("fixture parent monitoring is unavailable on this platform")
	}
	if *integrationOAuth && !*providerFiles {
		return errors.New("fixture OAuth requires integration provider files")
	}
	if *providerShell != "" && !*partialProviderProbe {
		return errors.New("fixture provider shell requires provider probing")
	}
	if *providerFiles && !*integrationProxy {
		return errors.New("fixture provider files require integration proxy")
	}
	if *integrationProxy && !*partialSettings {
		return errors.New("fixture integration proxy requires partial settings")
	}
	root, err := filepath.Abs(*fixtureDir)
	if err != nil {
		return err
	}
	marker, err := os.Stat(filepath.Join(root, fixtureMarker))
	if err != nil || !marker.Mode().IsRegular() {
		return errors.New("fixture directory must contain a regular .goddard-go-fixture marker")
	}
	token, ok := os.LookupEnv("GODDARD_DAEMON_TOKEN")
	if !ok || token == "" {
		return errors.New("fixture daemon token is missing")
	}
	runtimeCredential := os.Getenv("GODDARD_FIXTURE_RUNTIME_CONTROLLER")
	if *bossBinary != "" && (*runtimeRoot == "" || !filepath.IsAbs(*bossBinary)) {
		return errors.New("fixture Boss dispatch requires a runtime root and absolute provider binary")
	}
	if *runtimeDiscover && *runtimeRoot == "" {
		return errors.New("fixture runtime discovery requires a runtime root")
	}
	if *runtimeRoot != "" && runtimeCredential == "" && !*runtimeDiscover {
		return errors.New("fixture runtime controller credential is missing")
	}
	if *agentHelper != "" && (*runtimeRoot == "" || !filepath.IsAbs(*agentHelper)) {
		return errors.New("fixture agent helper requires an absolute path and a runtime root")
	}
	for _, key := range []string{"GODDARD_DAEMON_TOKEN", "GODDARD_AGENT_TOKEN", "GODDARD_TASK_ID", "GODDARD_DAEMON_ADDRESS", "GODDARD_FIXTURE_RUNTIME_CONTROLLER"} {
		_ = os.Unsetenv(key)
	}
	var bossOwner *storage.DataDirectoryOwner
	var exclusiveLock bool
	logLock := func(format string, args ...any) { fmt.Fprintf(stderr, format+"\n", args...) }
	if *bossBinary != "" {
		bossOwner, err = storage.OpenDataDirectoryOwner(root, logLock)
		if err != nil {
			return err
		}
		defer bossOwner.Close()
		exclusiveLock = true
	} else {
		lock, err := storage.LockDataDirectory(root, logLock)
		if err != nil {
			return err
		}
		if lock != nil {
			defer lock.Close()
			exclusiveLock = true
		}
	}
	migrations, err := storage.LoadMigrations(os.DirFS(*migrationDir), ".")
	if err != nil {
		return err
	}
	uri := url.URL{Scheme: "file", Path: filepath.Join(root, "app.db")}
	query := uri.Query()
	query.Set("_journal_mode", "WAL")
	query.Set("_busy_timeout", "5000")
	if bossOwner != nil {
		query.Set("_synchronous", "FULL")
	}
	uri.RawQuery = query.Encode()
	db, err := sql.Open("sqlite3", uri.String())
	if err != nil {
		return err
	}
	defer db.Close()
	if bossOwner == nil {
		if err := ensureFixtureNoBoss(ctx, db); err != nil {
			return err
		}
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	_, migrationErr := storage.ApplyMigrations(ctx, conn, migrations)
	closeErr := conn.Close()
	if migrationErr != nil {
		return migrationErr
	}
	if closeErr != nil {
		return closeErr
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		return err
	}
	cwd := *defaultCWD
	if cwd == "" {
		cwd, err = os.Getwd()
		if err != nil {
			return err
		}
	}
	var projectless *string
	var projectlessStore *storage.ProjectlessStore
	if *projectlessRoot != "" {
		projectless = projectlessRoot
		projectlessStore = storage.NewProjectlessStore(*projectlessRoot)
	}
	bossCatalog := func(ctx context.Context) (backend.BossCatalogView, error) {
		return backend.ReadBossCatalog(ctx, db)
	}
	projection := backend.BossProjection(func(ctx context.Context, id string) (*backend.EmployeeSelection, error) {
		view, err := bossCatalog(ctx)
		if err != nil {
			return nil, err
		}
		employee, ok := view.Employees[id]
		if !ok {
			return nil, nil
		}
		return &employee, nil
	})
	hydration := &backend.HydrationBackend{Sessions: live, Projection: projection}
	source := &backend.LiveCatalogSource{Sessions: live, Boss: bossCatalog, DefaultCWD: cwd, ProjectlessRoot: projectless}
	payloads := &backend.TranscriptPayloadBackend{DB: db, Convert: func(ctx context.Context, id string) (bool, error) { return storage.ConvertTranscript(ctx, db, id) }, Fallback: hydration}
	windows := &backend.TranscriptWindowBackend{DB: db, Flush: live.FlushSession, Convert: func(ctx context.Context, id string) (bool, error) { return storage.ConvertTranscript(ctx, db, id) }, Fallback: payloads}
	find := &backend.TranscriptFindBackend{DB: db, Flush: live.FlushSession, Convert: func(ctx context.Context, id string) (bool, error) { return storage.ConvertTranscript(ctx, db, id) }, Fallback: windows}
	metadata := &backend.FixtureMetadataBackend{Sessions: live, Fallback: find}
	scratchStore := storage.NewScratchStore(root, live)
	scratchStore.StartSweep()
	planStore := storage.NewPlanDeliveryStore(root, live)
	_ = planStore.Sweep()
	catalog := &backend.CatalogBackend{Prepare: func(context.Context) error { scratchStore.StartSweep(); return nil }, Snapshot: source.Snapshot, Fallback: metadata}
	hub, err := transport.NewHub()
	if err != nil {
		return err
	}
	metadata.Hub = hub
	metadata.Blobs = storage.NewBlobStore(root)
	metadata.Projectless = projectlessStore
	if metadata.Projectless == nil {
		home, err := os.UserHomeDir()
		if err != nil {
			return err
		}
		metadata.Projectless = storage.NewProjectlessStore(filepath.Join(home, ".goddard", "projects"))
	}
	if *runtimeDiscover {
		host, err := runtimeipc.EnsureHost(ctx, *runtimeRoot, *runtimeNamespace, *runtimeBinary)
		if err != nil {
			return fmt.Errorf("fixture runtime discovery: %w", err)
		}
		*runtimeRoot, runtimeCredential = host.Root, host.Controller
	}
	workspaceFiles := &backend.WorkspaceFileBackend{Fallback: catalog}
	scratch := &backend.ScratchBackend{Store: scratchStore, Fallback: workspaceFiles}
	attachments := &backend.AttachmentBackend{Store: storage.NewAttachmentStore(root), Fallback: scratch}
	blobs := &backend.BlobBackend{Store: storage.NewBlobStore(root), Sweep: func(ctx context.Context) { _ = storage.SweepAssets(ctx, db, root, time.Now()) }, Fallback: attachments}
	drafts := &backend.ComposerDraftBackend{Store: storage.NewComposerDraftStore(root), Enabled: func(context.Context) bool { return *draftsEnabled }, Fallback: blobs}
	var fallback transport.RequestBackend = drafts
	if *partialProviderProbe {
		var shell *backend.ProviderShellOwner
		if *providerShell != "" {
			if *providerShell == "auto" {
				shell, err = backend.NewDefaultProviderShellOwner()
			} else {
				shell, err = backend.NewProviderShellOwner(*providerShell)
			}
			if err != nil {
				return err
			}
		}
		fallback = &backend.FixtureProviderProbeBackend{Config: providers.FastProbeConfig{Environment: providers.CurrentSearchEnvironment(), CacheDir: filepath.Join(root, "model-cache"), Translate: localization.Translate}, Shell: shell, Fallback: fallback}
	}
	var settingsOwner *storage.PartialSettingsOwner
	var settingsBackend *backend.PartialSettingsBackend
	if *partialSettings {
		owner, err := storage.OpenPartialSettingsOwner(ctx, filepath.Join(root, "settings.json"), nil, storage.PartialDaemonSettingsCodec{Development: true}, storage.NewFileOnlySecretStore(root), nil)
		if err != nil {
			return fmt.Errorf("fixture settings: %w", err)
		}
		settingsOwner = owner
		drafts.Enabled = func(context.Context) bool { return *draftsEnabled && backend.FixtureDraftsEnabled(owner) }
		fallback = &backend.CustomCommandBackend{Owner: owner, Hub: hub, Managed: func(context.Context, string) (bool, error) { return false, nil }, Fallback: fallback}
		settingsBackend = &backend.PartialSettingsBackend{Owner: owner, Hub: hub, Fallback: fallback}
		fallback = settingsBackend
	}
	agentToolsEnabled := func() bool {
		if settingsOwner == nil {
			return false
		}
		var settings struct {
			Enabled bool `json:"agent_tools_enabled"`
		}
		return json.Unmarshal(settingsOwner.Get(), &settings) == nil && settings.Enabled
	}
	fallback = &backend.AgentHistoryBackend{DB: db, Sessions: live, ToolsEnabled: agentToolsEnabled, Fallback: fallback}
	fallback = &backend.AgentSearchBackend{DB: db, Sessions: live, ToolsEnabled: agentToolsEnabled, Fallback: fallback}
	fallback = &backend.AgentReadBackend{Sessions: live, ToolsEnabled: agentToolsEnabled, Fallback: fallback}
	stableBackend := &backend.StableRuntimeBackend{Hub: hub, Sessions: live, Scratch: scratchStore, Plans: planStore, Projectless: projectlessStore, RecoveryWindow: windows.ReadWindow, Fallback: fallback, AgentAskEnabled: func() bool { return *agentAsk }}
	metadata.Retire = stableBackend.RetireRuntimeSet
	metadata.SaveGate = stableBackend.WithTaskStateSave
	metadata.SwitchGate = stableBackend.WithProviderSwitch
	metadata.RenameApproval = stableBackend.RequestAgentRenameApproval
	runtimeCtx, cancelRuntime := context.WithCancel(ctx)
	defer cancelRuntime()
	if hasParent {
		go watchFixtureParent(runtimeCtx, uint32(*parentPID), cancelRuntime)
	}
	runtimeErrors := make(chan error, 1)
	var proxyAddress, providerHome string
	if *integrationProxy {
		master, err := fixtureProxyToken(ctx, settingsOwner)
		if err != nil {
			return fmt.Errorf("fixture integration proxy: %w", err)
		}
		credentials := &integrations.CredentialManager{Store: storage.NewFileOnlySecretStore(root)}
		proxy, err := integrations.NewProxy(master, integrations.SettingsResolver(settingsOwner.Get, integrations.CatalogResolver(credentials)))
		if err != nil {
			return fmt.Errorf("fixture integration proxy: %w", err)
		}
		proxyListener, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			return fmt.Errorf("fixture integration proxy: %w", err)
		}
		proxyAddress = proxyListener.Addr().String()
		if *providerFiles {
			providerHome, err = os.MkdirTemp(root, "provider-home-")
			if err != nil {
				_ = proxyListener.Close()
				return fmt.Errorf("fixture provider home: %w", err)
			}
			capabilities := integrations.OpenCapabilities(filepath.Join(root, "integration-http-capable-providers.json"))
			if err = syncFixtureProviderFiles(providerHome, settingsOwner.Get(), proxyAddress, master, capabilities); err != nil {
				_ = proxyListener.Close()
				return fmt.Errorf("fixture provider files: %w", err)
			}
			settingsBackend.ValidateMCPUpdate = validateFixtureMCPUpdate
			settingsBackend.ValidateIntegrationProviders = validateFixtureIntegrationProviders
			settingsBackend.ValidateIntegrationDisconnect = validateFixtureIntegrationDisconnect
			settingsBackend.RemoveIntegrationCredential = credentials.Remove
			settingsBackend.StoreIntegrationAPIKey = credentials.StoreAPIKey
			settingsBackend.SyncProviderFiles = func(snapshot []byte) error {
				return syncFixtureProviderFiles(providerHome, snapshot, proxyAddress, master, capabilities)
			}
			settingsBackend.OnProviderSyncError = func(error) { fmt.Fprintln(stderr, "fixture provider synchronization failed") }
			if *integrationOAuth {
				opener := deps.OAuthOpen
				if opener == nil {
					opener = openIntegrationBrowser
				}
				targetResolver := deps.OAuthTarget
				if targetResolver == nil {
					targetResolver = integrations.CatalogAuthorizationTarget
				}
				authorizer := &integrations.OAuthAuthorizer{OpenURL: opener}
				coordinator, err := integrations.NewOAuthCoordinator(runtimeCtx, func(ctx context.Context, id string) ([]byte, error) {
					target, scope, err := targetResolver(settingsOwner.Get(), id)
					if err != nil {
						return nil, err
					}
					return authorizer.Authorize(ctx, target, scope, nil, nil)
				}, func(ctx context.Context, id string, credential []byte) error {
					return settingsOwner.CompleteIntegrationAuth(id, func() error { return credentials.StoreOAuth(ctx, id, credential) })
				}, func() { _ = hub.BroadcastSettingsChanged(settingsOwner.Get(), nil) }, func(string, error) { fmt.Fprintln(stderr, "fixture integration authorization failed") })
				if err != nil {
					_ = proxyListener.Close()
					return fmt.Errorf("fixture OAuth: %w", err)
				}
				defer coordinator.Close()
				settingsBackend.BeginIntegrationOAuth = coordinator.Begin
			}

		}

		proxyServer := &http.Server{Handler: proxy, MaxHeaderBytes: 64 * 1024}
		defer proxyServer.Close()
		go func() {
			if err := proxyServer.Serve(proxyListener); err != nil && !errors.Is(err, http.ErrServerClosed) {
				select {
				case runtimeErrors <- fmt.Errorf("integration proxy listener: %w", err):
				default:
				}
				cancelRuntime()
			}
		}()
	}
	if *runtimeRoot != "" {
		if !exclusiveLock {
			return errors.New("fixture runtime route recovery requires an exclusive data directory lock")
		}
		manager := storage.NewStableRuntimeManager(live, &runtimeipc.ControllerRegistry{})
		if _, err := manager.ClaimDaemonRouteEpoch(ctx, *runtimeRoot, runtimeCredential, runtimeipc.CurrentHello()); err != nil {
			return fmt.Errorf("fixture runtime route claim: %w", err)
		}
		var validateLaunch func(string) error
		if settingsOwner != nil {
			validateLaunch = func(provider string) error {
				return integrations.ValidateStableRuntimeLaunch(settingsOwner.Get(), provider)
			}
		}
		stableBackend.Start = &backend.StableStartConfig{
			Manager: manager, Root: *runtimeRoot, Credential: runtimeCredential, ValidateLaunch: validateLaunch,
			Hello: runtimeipc.CurrentHello(), Context: runtimeCtx,
			IngressBackend: stableBackend,
			OnIngressExit: func(_, _ string, err error) {
				if runtimeCtx.Err() == nil {
					select {
					case runtimeErrors <- fmt.Errorf("runtime ingress service: %w", err):
					default:
					}
					cancelRuntime()
				}
			},
			OnExit: func(_, _ string, exit backend.RuntimePumpExit) {
				if exit.Err != nil && runtimeCtx.Err() == nil {
					select {
					case runtimeErrors <- fmt.Errorf("runtime event pump: %w", exit.Err):
					default:
					}
					cancelRuntime()
				}
			},
		}
		if *agentHelper != "" {
			stableBackend.Start.CertifyAgentRead = true
			stableBackend.Start.AgentLaunch = func(ctx context.Context, task string) (*storage.StableAgentLaunch, error) {
				row, err := live.Get(task)
				if err != nil {
					return nil, err
				}
				if row == nil {
					return nil, errors.New("agent launch task is unavailable")
				}
				var parent *string
				if raw := row["side_chat_of"]; len(raw) > 0 && json.Unmarshal(raw, &parent) != nil {
					return nil, errors.New("invalid agent parent task")
				}
				parentID := ""
				if parent != nil {
					parentID = *parent
				}
				return &storage.StableAgentLaunch{HelperPath: *agentHelper, DescriptorDir: filepath.Join(root, "agent", task), ParentTask: parentID, DeveloperInstructions: "The scoped goddard-agent helper can read this task with `goddard-agent read` and create scratch paths with `goddard-agent scratch`."}, nil
			}
		}
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: stableBackend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	allowedOrigins := make(map[string]struct{}, len(origins))
	for _, origin := range origins {
		allowedOrigins[origin] = struct{}{}
	}
	handler := &transport.Server{ProtocolVersion: 21, PrimaryToken: token, AllowedOrigins: allowedOrigins, Capabilities: transport.HelloCapabilities{DaemonVersion: "go-fixture"}, Pair: func(context.Context, string) transport.PairDecision {
		return transport.PairDecision{DeclineMessage: "fixture pairing is unavailable"}
	}, Handle: connection.Handle}
	listener, err := net.Listen("tcp", *bind)
	if err != nil {
		return err
	}
	defer listener.Close()
	if addr, ok := listener.Addr().(*net.TCPAddr); !ok || !addr.IP.IsLoopback() {
		return errors.New("fixture daemon requires a loopback bind")
	}
	if bossOwner != nil {
		stop, err := startFixtureBossDispatch(runtimeCtx, db, bossOwner, stableBackend, *bossBinary, stderr)
		if err != nil {
			return err
		}
		defer stop()
	}
	server := &http.Server{Handler: handler}
	ready := map[string]any{"address": listener.Addr().String(), "protocolVersion": 21, "pid": os.Getpid(), "experimental": true}
	if proxyAddress != "" {
		ready["integrationProxyAddress"] = proxyAddress
	}
	if providerHome != "" {
		ready["integrationProviderHome"] = providerHome
	}
	if err := json.NewEncoder(stdout).Encode(ready); err != nil {
		return err
	}
	go func() { <-runtimeCtx.Done(); _ = server.Close() }()
	if err := server.Serve(listener); err != nil && !errors.Is(err, http.ErrServerClosed) {
		return err
	}
	select {
	case err := <-runtimeErrors:
		return fmt.Errorf("fixture background service: %w", err)
	default:
		return nil
	}
}

// The fixture does not implement Boss operation. Rust initializes an unused
// default coordinator on startup; it can be retained untouched when it has no
// tasks or work, but any actual Boss state still requires the real owner.
func ensureFixtureNoBoss(ctx context.Context, db *sql.DB) error {
	present := 0
	for _, table := range []string{"boss_coordinator", "boss_records"} {
		var exists bool
		if err := db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)`, table).Scan(&exists); err != nil {
			return err
		}
		if !exists {
			continue
		}
		present++
	}
	if present == 0 {
		return nil
	}
	if present != 2 {
		return errors.New("fixture daemon does not support stored Boss state")
	}
	raw, revision, err := boss.ReadSnapshot(ctx, db)
	if err != nil {
		return err
	}
	if raw == nil {
		return nil
	}
	if revision != 1 {
		return errors.New("fixture daemon does not support stored Boss state")
	}
	var state map[string]json.RawMessage
	if json.Unmarshal(raw, &state) != nil || state == nil {
		return errors.New("invalid fixture Boss state")
	}
	if string(state["revision"]) != "0" {
		return errors.New("fixture daemon does not support stored Boss state")
	}
	if len(state["sessionId"]) == 0 || string(state["sessionId"]) != "null" {
		return errors.New("fixture daemon does not support stored Boss state")
	}
	var counsel map[string]json.RawMessage
	if json.Unmarshal(state["counsel"], &counsel) != nil || string(counsel["sessionId"]) != "null" {
		return errors.New("fixture daemon does not support stored Boss state")
	}
	for _, key := range []string{"identity", "reviewedActivity"} {
		if len(counsel[key]) > 0 && string(counsel[key]) != "null" {
			return errors.New("fixture daemon does not support stored Boss state")
		}
	}
	for _, key := range []string{"employees", "retiredEmployees", "planning", "chains", "outcomes", "deliverables", "instructionPins", "completionReports", "outbox", "waves", "waveOutbox"} {
		if len(state[key]) == 0 {
			continue
		}
		var values []json.RawMessage
		if json.Unmarshal(state[key], &values) != nil || values == nil || len(values) != 0 {
			return errors.New("fixture daemon does not support stored Boss state")
		}
	}
	for _, key := range []string{"recommendations", "recommendationTurns"} {
		var values []json.RawMessage
		if json.Unmarshal(counsel[key], &values) != nil || values == nil || len(values) != 0 {
			return errors.New("fixture daemon does not support stored Boss state")
		}
	}
	return nil
}
