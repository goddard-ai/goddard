//go:build darwin || linux

package backend

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestStableStartWebSocketAdmitsAndSupervisesRustRuntime(t *testing.T) {
	for _, provider := range []string{"devin", "codex"} {
		t.Run(provider, func(t *testing.T) { testStableStartWebSocket(t, provider, false, false, "") })
	}
	t.Run("idle", func(t *testing.T) { testStableStartWebSocket(t, "codex", false, false, "idle") })
	t.Run("activation failure", func(t *testing.T) { testStableStartWebSocket(t, "codex", true, false, "") })
	t.Run("agent admission", func(t *testing.T) { testStableStartWebSocket(t, "codex", false, true, "") })
}

type recordedMCP struct {
	storage.ScopedMCP
	token string
}

func (m *recordedMCP) Bind(instance, session string) storage.MCPLaunch {
	launch := m.ScopedMCP.Bind(instance, session)
	m.token = launch.ProxyToken
	return launch
}

func fixtureMCP(t *testing.T, backend *StableRuntimeBackend, db *sql.DB) func(int) string {
	t.Helper()
	files := &integrations.FileDelivery{Home: t.TempDir(), Address: "127.0.0.1:12345", Token: "fixture-master", Read: func() ([]byte, error) {
		return []byte(`{"integrations_enabled":true,"mcp_servers":[{"id":"remote","transport":"http","url":"https://example.invalid"}]}`), nil
	}}
	proxy, err := integrations.NewProxy(files.Token, func(context.Context, string) (*integrations.Upstream, error) { return nil, nil })
	if err != nil {
		t.Fatal(err)
	}
	var scope *recordedMCP
	backend.Start.ManagedMCP = func(ctx context.Context, task, provider string, coordinator bool) (storage.ScopedMCP, error) {
		assignment, ids, authorize := "ticket", []string{"remote"}, func(context.Context, string) bool { return !coordinator }
		if db != nil {
			var err error
			assignment, ids, authorize, err = boss.EmployeeIntegrations(ctx, db, task)
			if err != nil {
				return nil, err
			}
		}
		m, err := files.Managed(proxy, task, provider, assignment, ids, true, authorize)
		if err != nil {
			return nil, err
		}
		scope = &recordedMCP{ScopedMCP: m}
		return scope, nil
	}
	return func(status int) string {
		t.Helper()
		if scope == nil || scope.token == "" || scope.token == files.Token {
			t.Fatal("missing scoped launch token")
		}
		req := httptest.NewRequest("POST", "/mcp/remote", nil)
		req.Header.Set("Authorization", "Bearer "+scope.token)
		rec := httptest.NewRecorder()
		proxy.ServeHTTP(rec, req)
		if rec.Code != status {
			t.Fatalf("proxy returned %d, want %d", rec.Code, status)
		}
		return scope.token
	}
}

func TestStableBossDispatchThroughRustRuntime(t *testing.T) {
	testStableStartWebSocket(t, "codex", false, false, "dispatch")
}

func TestBossSchedulerDispatchThroughRustRuntime(t *testing.T) {
	testStableStartWebSocket(t, "codex", false, false, "scheduler")
}

func TestBossSchedulerComputerGrant(t *testing.T) {
	if os.Getenv("GODDARD_AGENT_CLI_BINARY") == "" {
		t.Skip("set GODDARD_AGENT_CLI_BINARY for the employee launch fixture")
	}
	testStableStartWebSocket(t, "codex", false, false, "scheduler-computer")
}

func TestBossSchedulerRecoversAcceptedDispatch(t *testing.T) {
	testStableStartWebSocket(t, "codex", false, false, "scheduler-recovery")
}

func TestBossSchedulerRecoversUnrecordedHostReceipt(t *testing.T) {
	testStableStartWebSocket(t, "codex", false, false, "scheduler-host-receipt")
}

func TestBossSchedulerReattachesAfterDaemonRestart(t *testing.T) {
	testStableStartWebSocket(t, "codex", false, false, "scheduler-restart")
}

func testStableStartWebSocket(t *testing.T, provider string, failActivation, agentAdmission bool, scenario string) {
	bossPath := scenario
	if scenario == "idle" {
		bossPath = ""
	}
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "private")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--root", root, "--namespace", "go-start-e2e", "--enable-fake-devin", "--enable-fake-codex", "--event-stdin")
	in, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	replies := bufio.NewReader(out)
	inject := func(event any) {
		t.Helper()
		payload, e := json.Marshal(map[string]any{"sessionId": "00000000-0000-4000-8000-000000000042", "event": event})
		if e != nil {
			t.Fatal(e)
		}
		if _, e = fmt.Fprintln(in, string(payload)); e != nil {
			t.Fatal(e)
		}
		line, e := replies.ReadString('\n')
		if e != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("fixture injection: %q %v", line, e)
		}
	}
	type socket struct {
		path string
		info os.FileInfo
	}
	var sockets []socket
	defer func() {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
		for _, s := range sockets {
			if info, e := os.Lstat(s.path); e == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(s.info, info) {
				_ = os.Remove(s.path)
			}
		}
	}()
	deadline := time.Now().Add(15 * time.Second)
	for {
		endpoint, e := runtimeipc.ReadEndpoint(root)
		if e == nil {
			paths := []string{endpoint.Socket}
			if endpoint.EmergencySocket != nil {
				paths = append(paths, *endpoint.EmergencySocket)
			}
			for _, path := range paths {
				if info, e := os.Lstat(path); e == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, socket{path, info})
				}
			}
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("runtime fixture did not start")
		}
		time.Sleep(10 * time.Millisecond)
	}
	raw, err := os.ReadFile(filepath.Join(root, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct {
		Controller string `json:"controller"`
	}
	if json.Unmarshal(raw, &identity) != nil || identity.Controller == "" {
		t.Fatal("invalid fixture identity")
	}
	dataRoot := t.TempDir()
	db := seedHydrationDetail(t, dataRoot, true, false, false, false, func(detail map[string]any) {
		if scenario == "idle" {
			detail["queued_messages"] = []any{}
			detail["provider_cursor"] = map[string]any{"provider": "codex", "threadId": "fixture-thread"}
		}
	})
	if bossPath != "" {
		if err = db.Close(); err != nil {
			t.Fatal(err)
		}
		db, err = sql.Open("sqlite3", filepath.Join(dataRoot, "app.db")+"?_journal_mode=WAL&_busy_timeout=5000&_synchronous=FULL")
		if err != nil {
			t.Fatal(err)
		}
	}
	defer db.Close()
	configuration := `{"type":"configuration","configuration":{"provider":"` + provider + `","options":{"mode":"ask"}},"auto_route":false}`
	if _, err = db.Exec(`UPDATE sessions SET provider=?,task_configuration=? WHERE id=?`, provider, configuration, fixtureID); err != nil {
		t.Fatal(err)
	}
	if bossPath != "" {
		if _, err = db.Exec(`UPDATE sessions SET boss_managed=1 WHERE id=?`, fixtureID); err != nil {
			t.Fatal(err)
		}
	}
	if failActivation {
		if _, err = db.Exec(`CREATE TABLE go_stable_daemon_routes (task_id TEXT PRIMARY KEY, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, host_session_id TEXT NOT NULL, generation INTEGER NOT NULL, daemon_runtime_id TEXT NOT NULL, state TEXT NOT NULL)`); err != nil {
			t.Fatal(err)
		}
		if _, err = db.Exec(`CREATE TRIGGER reject_activation BEFORE UPDATE ON go_stable_daemon_routes WHEN NEW.state='active' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
			t.Fatal(err)
		}
	}
	projectPath := t.TempDir()
	if strings.HasPrefix(bossPath, "scheduler") {
		if _, err = db.Exec(`UPDATE projects SET path=? WHERE id=?`, projectPath, fixtureProject); err != nil {
			t.Fatal(err)
		}
		if _, err = db.Exec(`UPDATE sessions SET model='fixture',task_configuration=json_set(task_configuration,'$.configuration.options.model','fixture') WHERE id=?`, fixtureID); err != nil {
			t.Fatal(err)
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	manager := storage.NewStableRuntimeManager(live, &runtimeipc.ControllerRegistry{})
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	exits := make(chan RuntimePumpExit, 1)
	backend := &StableRuntimeBackend{Hub: hub, Sessions: live, Start: &StableStartConfig{Manager: manager, Root: root, Credential: identity.Controller, Hello: runtimeipc.CurrentHello(), Context: ctx, OnExit: func(_, _ string, exit RuntimePumpExit) { exits <- exit }}}
	var descriptorDir, helper string
	if agentAdmission {
		helper = os.Getenv("GODDARD_AGENT_CLI_BINARY")
		if helper == "" {
			t.Skip("set GODDARD_AGENT_CLI_BINARY to the real agent helper")
		}
		descriptorDir = filepath.Join(t.TempDir(), "agent")
		backend.Fallback = &AgentReadBackend{Sessions: live}
		backend.Start.CertifyAgentRead = true
		backend.Maps = &ProjectMaps{DB: db}
		backend.Start.AgentLaunch = func(_ context.Context, task string) (*storage.StableAgentLaunch, error) {
			if task != fixtureID {
				t.Fatalf("wrong agent task: %s", task)
			}
			return &storage.StableAgentLaunch{HelperPath: helper, DescriptorDir: descriptorDir, DeveloperInstructions: "Use the scoped agent helper."}, nil
		}
	}
	ingressErrors := make(chan error, 2)
	backend.Start.PersistentCodex = scenario == "idle"
	backend.Start.IngressBackend = backend
	backend.Start.OnIngressExit = func(_, _ string, err error) { ingressErrors <- err }
	if strings.HasPrefix(bossPath, "scheduler") {
		testBossSchedulerRuntime(t, ctx, db, dataRoot, projectPath, backend, bossPath != "scheduler" && bossPath != "scheduler-computer", bossPath == "scheduler-host-receipt", bossPath == "scheduler-restart", bossPath == "scheduler-computer")
		return
	}
	if bossPath != "" {
		const runtime = "00000000-0000-4000-8000-000000000042"
		const supervisor = "00000000-0000-4000-8000-000000000012"
		checkScope := fixtureMCP(t, backend, nil)
		rejected := errors.New("fixture denied Boss authority")
		opts := storage.StableAdmissionOptions{Provider: provider, Binary: "/fixture/provider", CWD: t.TempDir(), Mode: "ask"}
		opts.BossAuthorize = func(context.Context, *sql.Conn) error { return rejected }
		if err = backend.StartBossRuntime(ctx, fixtureID, runtime, opts); !errors.Is(err, rejected) {
			t.Fatalf("launch fence bypassed authorization: %v", err)
		}
		checkScope(401)
		authorize := func(context.Context, *sql.Conn) error { return nil }
		opts.BossAuthorize = authorize
		if err = backend.StartBossRuntime(ctx, fixtureID, runtime, opts); err != nil {
			t.Fatal(err)
		}
		checkScope(404) // Authorized, with no upstream in this fixture.
		if _, err = backend.SubmitBossDispatchPrompt(ctx, fixtureID, runtime, "rejected dispatch", supervisor, storage.BossDispatchIdentity{Generation: 1}, func(context.Context, *sql.Conn) error { return rejected }); !errors.Is(err, rejected) {
			t.Fatalf("prompt fence bypassed authorization: %v", err)
		}
		accepted, err := backend.SubmitBossDispatchPrompt(ctx, fixtureID, runtime, "accepted dispatch", supervisor, storage.BossDispatchIdentity{Generation: 1}, authorize)
		if err != nil {
			t.Fatal(err)
		}
		conn, err := db.Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer conn.Close()
		if _, err = conn.ExecContext(ctx, `BEGIN`); err != nil {
			t.Fatal(err)
		}
		defer conn.ExecContext(context.Background(), `ROLLBACK`)
		if err = accepted.VerifyInTransaction(ctx, conn); err != nil {
			t.Fatal(err)
		}
		saved, err := storage.FindBossDispatchSubmission(ctx, conn, fixtureID, accepted.Dispatch)
		if err != nil || saved == nil || saved.Submission.SubmitCommandID != accepted.Command {
			t.Fatalf("dispatch receipt was not correlated: %v", err)
		}
		changed := accepted.Dispatch
		changed.TicketDigest[0] ^= 1
		if _, err = storage.FindBossDispatchSubmission(ctx, conn, fixtureID, changed); err == nil {
			t.Fatal("reticketed generation reused an earlier submission")
		}
		backend.Unbind(fixtureID, runtime)
		checkScope(401)

		return
	}
	// Exercise both helper outcomes through the real runtime route, using only
	// a text protocol peer for computer requests.
	computerFixture := !agentAdmission && !failActivation
	if computerFixture {
		settings := evaluationFixture(t, `{"computer_use_enabled":true,"computer_use_experiment_enabled":true}`)
		settings.ComputerRuntime = backend
		backend.Fallback = settings
		backend.Start.ComputerUseExperiment = settings.ComputerUseExperiment
		peer := testTextKernel(t)
		backend.Start.launchComputer = func(_ context.Context, cwd string) (*computerKernel, string, error) {
			if provider == "codex" {
				return nil, "", errors.New("fixture helper unavailable")
			}
			peer.cwd = cwd
			return peer, "fixture-skill", nil
		}
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: &HydrationBackend{Fallback: backend}}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Capabilities: transport.HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	client, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	_ = client.SetReadDeadline(time.Now().Add(10 * time.Second))
	if err = client.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-token", "clientId": "00000000-0000-4000-8000-000000000041"}); err != nil {
		t.Fatal(err)
	}
	var item map[string]any
	if err = client.ReadJSON(&item); err != nil {
		t.Fatal(err)
	}
	const runtime = "00000000-0000-4000-8000-000000000042"
	opts := map[string]any{"provider": provider, "binary": "/fixture/provider", "cwd": t.TempDir(), "mode": "ask", "computerUseEnabled": computerFixture}
	if agentAdmission {
		if err := os.WriteFile(filepath.Join(opts["cwd"].(string), "entry.go"), []byte("package main\nfunc locateEntry() {}\n"), 0600); err != nil {
			t.Fatal(err)
		}
	}
	var observed []map[string]any
	send := func(id, runtimeID string, command map[string]any) map[string]any {
		t.Helper()
		if e := client.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureID, "runtimeId": runtimeID, "command": command}); e != nil {
			t.Fatal(e)
		}
		for {
			var got map[string]any
			if e := client.ReadJSON(&got); e != nil {
				t.Fatal(e)
			}
			if got["type"] == "event" {
				observed = append(observed, got)
			}
			if got["type"] == "response" && got["requestId"] == id {
				return got
			}
		}
	}
	started := send("00000000-0000-4000-8000-000000000043", runtime, map[string]any{"type": "start", "options": opts})
	outcome := started["outcome"].(map[string]any)
	if failActivation {
		if outcome["status"] != "error" {
			t.Fatalf("activation failure accepted: %+v", started)
		}
		conn, err := db.Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		storedRuntime, err := storage.LoadActiveDaemonRoute(ctx, conn, fixtureID)
		_ = conn.Close()
		if err != nil || storedRuntime != "" {
			t.Fatalf("failed activation exposed route: %q %v", storedRuntime, err)
		}
		backend.mu.Lock()
		current := backend.routes[fixtureID]
		backend.mu.Unlock()
		if current != nil {
			t.Fatal("failed startup left a live route")
		}
		return
	}
	if outcome["status"] != "ok" || outcome["payload"].(map[string]any)["type"] != "started" {
		t.Fatalf("start: %+v", started)
	}
	if computerFixture {
		response := send("00000000-0000-4000-8000-000000000162", runtime, map[string]any{"type": "agentComputerUse", "code": "fixture"})
		outcome := response["outcome"].(map[string]any)
		if provider == "codex" {
			if outcome["status"] != "error" {
				t.Fatal("unavailable helper allowed execution")
			}
		} else if outcome["status"] != "ok" || outcome["payload"].(map[string]any)["result"] != float64(1) {
			t.Fatalf("computer request: %+v", outcome)
		}
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	storedRuntime, err := storage.LoadActiveDaemonRoute(ctx, conn, fixtureID)
	_ = conn.Close()
	if err != nil || storedRuntime != runtime {
		t.Fatalf("durable daemon route = %q, want %q: %v", storedRuntime, runtime, err)
	}
	if scenario == "idle" {
		backend.mu.Lock()
		route := backend.routes[fixtureID]
		backend.mu.Unlock()
		if route == nil {
			t.Fatal("missing runtime")
		}
		reap := func(now time.Time, seconds uint64, shed bool, want int) {
			t.Helper()
			// A pass may skip a busy route while the startup pump drains events.
			deadline := time.Now().Add(3 * time.Second)
			for {
				if err := backend.reapIdle(ctx, now, seconds, shed); err != nil {
					t.Fatal(err)
				}
				if want != 0 || backend.RuntimeCount() == 0 || time.Now().After(deadline) {
					break
				}
				time.Sleep(10 * time.Millisecond)
			}
			if got := backend.RuntimeCount(); got != want {
				t.Fatalf("live runtimes = %d, want %d, eligible %t", got, want, backend.Sessions.RuntimeEvictable(fixtureID, true))
			}
		}
		reap(time.Now(), 1800, false, 1)
		reap(time.Now().Add(time.Hour), 0, true, 1)
		route.mu.Lock()
		last := route.lastActive
		route.lastActive = time.Now()
		route.mu.Unlock()
		if err := backend.reapIdleRoute(ctx, fixtureID, route, last); !errors.Is(err, storage.ErrRuntimeWorkUnsettled) {
			t.Fatalf("stale activity check: %v", err)
		}
		reap(time.Now(), 1800, true, 0)
		var links int
		if err := db.QueryRowContext(ctx, "SELECT count(*) FROM stable_runtime_links WHERE session_id=?", fixtureID).Scan(&links); err != nil || links != 0 {
			t.Fatalf("remaining stable links %d: %v", links, err)
		}
		restarted := send("00000000-0000-4000-8000-000000000096", "00000000-0000-4000-8000-000000000097", map[string]any{"type": "start", "options": opts})
		if restarted["outcome"].(map[string]any)["status"] != "ok" {
			t.Fatalf("restart after eviction: %+v", restarted)
		}
		reap(time.Now().Add(time.Hour), 1800, false, 0)
		return
	}
	if agentAdmission {
		cli := exec.CommandContext(ctx, helper, "read")
		cli.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + t.TempDir(), "GODDARD_RUNTIME_INGRESS=" + filepath.Join(descriptorDir, "ingress.json"), "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=10000000-0000-4000-8000-000000000033"}
		output, err := cli.Output()
		if err != nil || !strings.Contains(string(output), "visible prompt") {
			t.Fatalf("agent CLI after start: %s %v", output, err)
		}
		conn, err := db.Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		retained, err := storage.LoadActiveDaemonRoute(ctx, conn, fixtureID)
		_ = conn.Close()
		if err != nil || retained != runtime {
			t.Fatalf("agent read lost clean route: %q %v", retained, err)
		}
		// Only read is certified free of durable effects. Maps may log
		// an evaluation and therefore use ordinary ingress accounting.
		lookup := exec.CommandContext(ctx, helper, "map", "--text", "locateEntry", "--intent", "locate")
		lookup.Env = append([]string{}, cli.Env...)
		lookup.Env[len(lookup.Env)-1] = "GODDARD_RUNTIME_REQUEST_ID=10000000-0000-4000-8000-000000000034"
		if out, e := lookup.CombinedOutput(); e != nil || !strings.Contains(string(out), "entry.go:2") || !strings.Contains(string(out), "local fallback") {
			t.Fatalf("map via agent CLI: %s %v", out, e)
		}
		return
	}
	backend.mu.Lock()
	startedOwner := backend.routes[fixtureID].owner.(*storage.ManagedStableAttachment)
	backend.mu.Unlock()
	if _, err := startedOwner.StartIngressService(ctx, runtime, func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage { return nil }); err == nil {
		t.Fatal("runtime start did not supervise ingress")
	}
	initial := send("00000000-0000-4000-8000-000000000091", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask"}})
	if payload, ok := initial["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != true {
		t.Fatalf("initial launch options: %+v", initial)
	}
	inject(map[string]any{"kind": "configActivated", "revision": 1, "boundary": "immediate", "effective": map[string]any{"provider": provider, "model": "effective-model", "effort": "high", "options": map[string]any{"codexThreadId": "thread-1"}}})
	for {
		var event map[string]any
		if err = client.ReadJSON(&event); err != nil {
			t.Fatal(err)
		}
		if event["type"] == "event" && event["event"].(map[string]any)["kind"] == "configActivated" {
			payload := event["event"].(map[string]any)["payload"].(map[string]any)
			if payload["provider"] != provider || payload["model"] != "effective-model" || payload["revision"] != float64(1) {
				t.Fatalf("activation: %+v", event)
			}
			break
		}
	}
	conn, err = db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	storedRuntime, err = storage.LoadActiveDaemonRoute(ctx, conn, fixtureID)
	_ = conn.Close()
	if err != nil || storedRuntime != runtime {
		t.Fatalf("committed host event lost daemon route: %q %v", storedRuntime, err)
	}
	confirmed := send("00000000-0000-4000-8000-000000000092", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask"}})
	if payload, ok := confirmed["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["type"] != "optionsApplied" || payload["applied"] != true {
		t.Fatalf("confirmed options: %+v", confirmed)
	}
	observed = nil
	completed := make(chan map[string]any, 1)
	go func() {
		completed <- send("00000000-0000-4000-8000-000000000093", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask", "model": "changed-model"}})
	}()
	select {
	case result := <-completed:
		if payload, ok := result["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != true {
			t.Fatalf("accepted options: %+v", result)
		}
	case <-ctx.Done():
		t.Fatal("accepted settings did not return before activation")
	}
	repeated := send("00000000-0000-4000-8000-000000000095", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask", "model": "changed-model"}})
	if payload, ok := repeated["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != true {
		t.Fatalf("repeated accepted options: %+v", repeated)
	}
	var configIntents int
	deadline = time.Now().Add(3 * time.Second)
	for {
		err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_config_intents WHERE task_id=? AND revision=2 AND resolved=0 AND json_extract(receipt_json,'$.disposition.state')='providerAccepted'`, fixtureID).Scan(&configIntents)
		if err == nil && configIntents == 1 {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("configuration intent: %d %v", configIntents, err)
		}
		time.Sleep(10 * time.Millisecond)
	}
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_config_intents WHERE task_id=?`, fixtureID).Scan(&configIntents); err != nil || configIntents != 1 {
		t.Fatalf("repeated options dispatched another command: %d %v", configIntents, err)
	}
	var activation, selectedModel string
	if err = db.QueryRowContext(ctx, `SELECT config_activation,COALESCE(model,'') FROM sessions WHERE id=?`, fixtureID).Scan(&activation, &selectedModel); err != nil || activation != `{"generation":1,"revision":1}` || selectedModel != "" {
		t.Fatalf("activation persistence: %q model=%q err=%v", activation, selectedModel, err)
	}
	unsupported := send("00000000-0000-4000-8000-000000000096", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask", "model": "changed-model", "serviceTier": "fast"}})
	if payload, ok := unsupported["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != false {
		t.Fatalf("unsupported options: %+v", unsupported)
	}
	go func() {
		completed <- send("00000000-0000-4000-8000-000000000097", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask", "model": "changed-model"}})
	}()
	select {
	case result := <-completed:
		t.Fatalf("failed options did not invalidate cached settings: %+v", result)
	case <-time.After(100 * time.Millisecond):
	}
	{
		inject(map[string]any{"kind": "configActivated", "revision": 2, "boundary": "immediate", "effective": map[string]any{"provider": provider, "model": "changed-model", "effort": "high", "options": map[string]any{"codexThreadId": "thread-1"}}})
		select {
		case result := <-completed:
			if payload, ok := result["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != true {
				t.Fatalf("activated options: %+v", result)
			}
		case <-ctx.Done():
			t.Fatal("invalidated settings did not observe activation")
		}
		sawActivation := false
		for _, item := range observed {
			event, _ := item["event"].(map[string]any)
			if event["kind"] == "configActivated" {
				sawActivation = true
			}
		}
		for !sawActivation {
			var item map[string]any
			if err = client.ReadJSON(&item); err != nil {
				t.Fatal(err)
			}
			if item["type"] == "event" {
				event, _ := item["event"].(map[string]any)
				sawActivation = event["kind"] == "configActivated"
			}
		}
		confirmed = send("00000000-0000-4000-8000-000000000094", runtime, map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask", "model": "changed-model"}})
		if payload, ok := confirmed["outcome"].(map[string]any)["payload"].(map[string]any); !ok || payload["applied"] != true {
			t.Fatalf("activated options: %+v", confirmed)
		}
		if err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_config_intents WHERE task_id=? AND revision=2 AND resolved=1 AND activation_verified=1`, fixtureID).Scan(&configIntents); err != nil || configIntents != 1 {
			t.Fatalf("resolved configuration intent: %d %v", configIntents, err)
		}
	}
	var hostSession string
	if err = db.QueryRowContext(ctx, `SELECT runtime_session_id FROM stable_runtime_links WHERE session_id=?`, fixtureID).Scan(&hostSession); err != nil || hostSession != runtime {
		t.Fatalf("admission: %q %v", hostSession, err)
	}
	// A rejected replacement must not retire the current event route.
	opts["computerUseEnabled"] = true
	rejected := send("00000000-0000-4000-8000-000000000044", "00000000-0000-4000-8000-000000000045", map[string]any{"type": "start", "options": opts})
	if rejected["outcome"].(map[string]any)["status"] != "error" {
		t.Fatalf("unsupported start: %+v", rejected)
	}
	attached := send("00000000-0000-4000-8000-000000000046", "00000000-0000-0000-0000-000000000000", map[string]any{"type": "attachSession"})
	if attached["outcome"].(map[string]any)["payload"].(map[string]any)["runtimeId"] != runtime {
		t.Fatalf("failed start retired runtime: %+v", attached)
	}
	approvalID, option, denied := "approval-1", "allow", "deny"
	var approvalSubject any = map[string]any{"toolCall": map[string]any{"toolCallId": "tool-1", "title": "Run command"}, "options": []any{map[string]any{"optionId": "allow", "name": "Allow", "kind": "allow_once"}, map[string]any{"optionId": "deny", "name": "Deny", "kind": "reject_once"}}}
	if provider == "codex" {
		approvalID, option, denied = "42", "accept", "decline"
		approvalSubject = map[string]any{"id": 42, "method": "item/commandExecution/requestApproval", "params": map[string]any{"command": "git status"}}
	}
	inject(map[string]any{"kind": "requestOpened", "requestId": approvalID, "class": "approval", "subject": approvalSubject, "deadlineMs": nil})
	for {
		var event map[string]any
		if err = client.ReadJSON(&event); err != nil {
			t.Fatal(err)
		}
		if event["type"] == "event" && event["event"].(map[string]any)["kind"] == "permission" {
			payload := event["event"].(map[string]any)["payload"].(map[string]any)
			if payload["requestId"] != approvalID {
				t.Fatalf("approval identity: %+v", event)
			}
			if provider == "codex" {
				first := payload["options"].([]any)[0].(map[string]any)
				if payload["title"] != "Command approval" || first["id"] != "accept" || first["labelI18n"].(map[string]any)["key"] != "permission.allow_once" {
					t.Fatalf("Codex approval: %+v", event)
				}
			}
			break
		}
	}
	var savedStatus string
	if err = db.QueryRowContext(ctx, `SELECT status FROM sessions WHERE id=?`, fixtureID).Scan(&savedStatus); err != nil || savedStatus != "waiting" {
		t.Fatalf("permission checkpoint: %q %v", savedStatus, err)
	}
	// Simulate daemon shutdown while leaving the Rust host and provider alive.
	backend.mu.Lock()
	previous := backend.routes[fixtureID].owner.(*storage.ManagedStableAttachment)
	backend.mu.Unlock()
	backend.Unbind(fixtureID, runtime)
	select {
	case exit := <-exits:
		if exit.Err != nil || exit.Terminated {
			t.Fatalf("old pump exit: %+v", exit)
		}
	case <-ctx.Done():
		t.Fatal("old pump did not stop")
	}
	if err = previous.Close(); err != nil {
		t.Fatal(err)
	}
	live2, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	registry2 := &runtimeipc.ControllerRegistry{}
	backend.Sessions = live2
	backend.Start.Manager = storage.NewStableRuntimeManager(live2, registry2)
	opts["computerUseEnabled"] = false
	opts["mode"] = "fullAccess"
	const nextRuntime = "00000000-0000-4000-8000-000000000048"
	mismatch := send("00000000-0000-4000-8000-000000000049", nextRuntime, map[string]any{"type": "start", "options": opts})
	if mismatch["outcome"].(map[string]any)["status"] != "error" {
		t.Fatalf("mismatched policy attached: %+v", mismatch)
	}
	opts["mode"] = "ask"
	observed = nil
	restarted := send("00000000-0000-4000-8000-000000000050", nextRuntime, map[string]any{"type": "start", "options": opts})
	if restarted["outcome"].(map[string]any)["status"] != "ok" {
		t.Fatalf("reattach start: %+v", restarted)
	}
	restored := false
	for _, event := range observed {
		if event["event"].(map[string]any)["kind"] == "permission" {
			restored = true
		}
	}
	for !restored {
		var event map[string]any
		if err = client.ReadJSON(&event); err != nil {
			t.Fatal(err)
		}
		if event["type"] == "event" && event["event"].(map[string]any)["kind"] == "permission" {
			restored = true
		}
	}
	answer := send("00000000-0000-4000-8000-000000000052", nextRuntime, map[string]any{"type": "respond", "requestId": approvalID, "optionId": option})
	if answer["outcome"].(map[string]any)["status"] != "ok" {
		t.Fatalf("approval answer: %+v", answer)
	}
	again := send("00000000-0000-4000-8000-000000000053", nextRuntime, map[string]any{"type": "respond", "requestId": approvalID, "optionId": denied})
	if again["outcome"].(map[string]any)["status"] != "error" {
		t.Fatalf("duplicate answer accepted: %+v", again)
	}
	inject(map[string]any{"kind": "requestAnswered", "requestId": approvalID})
	inject(map[string]any{"kind": "requestOpened", "requestId": "generic-approval", "class": "approval", "subject": map[string]any{"title": "Continue?", "detail": "Generic request", "options": []any{map[string]any{"id": "proceed", "label": "Proceed"}}}, "deadlineMs": nil})
	for {
		var event map[string]any
		if err = client.ReadJSON(&event); err != nil {
			t.Fatal(err)
		}
		if event["type"] != "event" {
			continue
		}
		projected := event["event"].(map[string]any)
		if projected["kind"] == "permission" {
			payload := projected["payload"].(map[string]any)
			if payload["requestId"] == "generic-approval" {
				options := payload["options"].([]any)
				if payload["title"] != "Continue?" || len(options) != 1 || options[0].(map[string]any)["id"] != "proceed" {
					t.Fatalf("generic approval: %+v", event)
				}
				break
			}
		}
	}
	genericAnswer := send("00000000-0000-4000-8000-000000000091", nextRuntime, map[string]any{"type": "respond", "requestId": "generic-approval", "optionId": "proceed"})
	if genericAnswer["outcome"].(map[string]any)["status"] != "ok" {
		t.Fatalf("generic approval answer: %+v", genericAnswer)
	}
	inject(map[string]any{"kind": "requestAnswered", "requestId": "generic-approval"})
	var autoSubject any = map[string]any{"toolCall": map[string]any{"toolCallId": "tool-auto", "title": "Read task", "kind": "execute", "rawInput": map[string]any{"command": "goddard-agent read task"}}, "options": []any{map[string]any{"optionId": "once", "name": "Allow", "kind": "allow_once"}}}
	if provider == "codex" {
		autoSubject = map[string]any{"id": 44, "method": "item/commandExecution/requestApproval", "params": map[string]any{"command": "goddard-agent read task"}}
	}
	inject(map[string]any{"kind": "requestOpened", "requestId": "auto-1", "class": "approval", "subject": autoSubject, "deadlineMs": nil})
	if provider == "devin" {
		inject(map[string]any{"kind": "requestOpened", "requestId": "tool-unknown", "class": "tool", "subject": map[string]any{}, "deadlineMs": nil})
	}
	var inputSubject any = map[string]any{"requestedSchema": map[string]any{"properties": map[string]any{"count": map[string]any{"type": "integer", "title": "Count"}}}}
	if provider == "codex" {
		inputSubject = map[string]any{"id": 43, "method": "item/tool/requestUserInput", "params": map[string]any{"questions": []any{map[string]any{"id": "count", "header": "Count", "question": "How many?"}}}}
	}
	inject(map[string]any{"kind": "requestOpened", "requestId": "input-1", "class": "input", "subject": inputSubject, "deadlineMs": nil})
	toolError := false
	for {
		var event map[string]any
		if err = client.ReadJSON(&event); err != nil {
			t.Fatal(err)
		}
		if event["type"] == "event" {
			projected := event["event"].(map[string]any)
			if projected["kind"] == "error" && projected["payload"] == "provider tool is waiting for the unqualified product bridge" {
				toolError = true
			}
			if projected["kind"] == "permission" && projected["payload"].(map[string]any)["requestId"] == "auto-1" {
				t.Fatalf("read-only approval was presented to user: %+v", event)
			}
			if projected["kind"] == "userInputRequested" {
				break
			}
		}
	}
	if provider == "devin" && !toolError {
		t.Fatal("unsupported Devin tool did not report the bridge error")
	}
	autoController, err := registry2.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	assertAccepted := func(id string) {
		t.Helper()
		checkStream, err := autoController.OpenStream(ctx)
		if err != nil {
			t.Fatal(err)
		}
		request, err := checkStream.PendingRequest(ctx, autoController.Grant().Epoch, runtimeipc.SessionRef{SessionID: runtime, Generation: 1}, id)
		_ = checkStream.Close()
		if err != nil || request == nil {
			t.Fatalf("automatic approval snapshot: %+v %v", request, err)
		}
		var answerState struct {
			State string `json:"state"`
		}
		if err := json.Unmarshal(request.Answer, &answerState); err != nil || answerState.State != "accepted" {
			t.Fatalf("automatic approval was not delivered: %s %v", request.Answer, err)
		}
	}
	assertAccepted("auto-1")
	backend.mu.Lock()
	activeOwner := backend.routes[fixtureID].owner.(*storage.ManagedStableAttachment)
	backend.mu.Unlock()
	if activeOwner.RecoveryControlsReady() {
		t.Fatal("unconsumed automatic answer allowed recovery")
	}
	inject(map[string]any{"kind": "requestAnswered", "requestId": "auto-1"})
	for !activeOwner.RecoveryControlsReady() {
		select {
		case <-ctx.Done():
			t.Fatal("committed answer did not release recovery fence")
		case <-time.After(10 * time.Millisecond):
		}
	}
	if provider == "codex" {
		// A read in the explanation must never let an archive bypass the user.
		open := func(id string, params map[string]any) {
			subject := map[string]any{"id": id, "method": "item/commandExecution/requestApproval", "params": params}
			inject(map[string]any{"kind": "requestOpened", "requestId": id, "class": "approval", "subject": subject, "deadlineMs": nil})
		}
		open("read-1", map[string]any{"command": "goddard-agent history search --text 'earlier work'"})
		open("write-1", map[string]any{"command": "goddard-agent archive task", "reason": "goddard-agent read task"})
		for {
			var event map[string]any
			if err := client.ReadJSON(&event); err != nil {
				t.Fatal(err)
			}
			if event["type"] != "event" {
				continue
			}
			projected := event["event"].(map[string]any)
			if projected["kind"] != "permission" {
				continue
			}
			if projected["payload"].(map[string]any)["requestId"] != "write-1" {
				t.Fatalf("unexpected permission: %+v", projected)
			}
			break
		}
		assertAccepted("read-1")
		inject(map[string]any{"kind": "requestAnswered", "requestId": "read-1"})
		decline := send("00000000-0000-4000-8000-000000000123", nextRuntime, map[string]any{"type": "respond", "requestId": "write-1", "optionId": "decline"})
		if decline["outcome"].(map[string]any)["status"] != "ok" {
			t.Fatalf("archive decline: %+v", decline)
		}
		inject(map[string]any{"kind": "requestAnswered", "requestId": "write-1"})
	}
	input := send("00000000-0000-4000-8000-000000000054", nextRuntime, map[string]any{"type": "respondUserInput", "requestId": "input-1", "answers": []any{map[string]any{"questionId": "count", "answers": []string{"42"}}}})
	if input["outcome"].(map[string]any)["status"] != "ok" {
		t.Fatalf("input answer: %+v", input)
	}
	if activeOwner.RecoveryControlsReady() {
		t.Fatal("unconsumed user answer allowed recovery")
	}
	inject(map[string]any{"kind": "requestAnswered", "requestId": "input-1"})
	for !activeOwner.RecoveryControlsReady() {
		select {
		case <-ctx.Done():
			t.Fatal("committed user answer did not release recovery fence")
		case <-time.After(10 * time.Millisecond):
		}
	}
	if provider == "devin" {
		inject(map[string]any{"kind": "requestOpened", "requestId": "empty-input", "class": "input", "subject": map[string]any{"requestedSchema": map[string]any{"type": "object", "properties": map[string]any{}}}, "deadlineMs": nil})
		for {
			var event map[string]any
			if err = client.ReadJSON(&event); err != nil {
				t.Fatal(err)
			}
			if event["type"] != "event" {
				continue
			}
			projected := event["event"].(map[string]any)
			if projected["kind"] == "userInputRequested" {
				payload := projected["payload"].(map[string]any)
				if payload["requestId"] == "empty-input" {
					if questions, ok := payload["questions"].([]any); !ok || len(questions) != 0 {
						t.Fatalf("empty input: %+v", event)
					}
					break
				}
			}
		}
		emptyAnswer := send("00000000-0000-4000-8000-000000000055", nextRuntime, map[string]any{"type": "respondUserInput", "requestId": "empty-input", "answers": []any{}})
		if emptyAnswer["outcome"].(map[string]any)["status"] != "ok" {
			t.Fatalf("empty input answer: %+v", emptyAnswer)
		}
		inject(map[string]any{"kind": "requestAnswered", "requestId": "empty-input"})
	}
	if provider == "codex" {
		const hostTurn = "00000000-0000-4000-8000-000000000056"
		native := func(method string, params map[string]any) {
			params["threadId"] = "thread-1"
			inject(map[string]any{"kind": "turnDelta", "turnId": hostTurn, "delta": map[string]any{"method": method, "params": params}})
		}
		reopenReasoningOwner := func() {
			t.Helper()
			backend.Unbind(fixtureID, nextRuntime)
			select {
			case exit := <-exits:
				if exit.Err != nil || exit.Terminated {
					t.Fatalf("reasoning owner pump exit: %+v", exit)
				}
			case <-ctx.Done():
				t.Fatal("reasoning owner pump did not stop")
			}
			if err := activeOwner.Close(); err != nil {
				t.Fatal(err)
			}
			freshLive, err := storage.LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			freshManager := storage.NewStableRuntimeManager(freshLive, registry2)
			activeOwner, err = freshManager.Reattach(ctx, fixtureID, root, identity.Controller, runtimeipc.CurrentHello())
			if err != nil {
				t.Fatalf("reasoning owner reattach: %v", err)
			}
			t.Cleanup(func() { _ = activeOwner.Close() })
			backend.Sessions = freshLive
			backend.Start.Manager = freshManager
			if err = backend.Bind(fixtureID, nextRuntime, activeOwner); err != nil {
				t.Fatal(err)
			}
			freshPump, err := backend.StartRuntimeEvents(ctx, fixtureID, nextRuntime)
			if err != nil {
				t.Fatal(err)
			}
			go func() { exits <- <-freshPump }()
		}
		native("turn/started", map[string]any{"turn": map[string]any{"id": "native-turn"}})
		// The native notification can precede the canonical association.
		// Replace the controller in that window and require its cursor to survive.
		for {
			var nativeTurn string
			err := db.QueryRowContext(ctx, `SELECT json_extract(cursor_json,'$.nativeTurn') FROM go_stable_codex_text_cursors WHERE task_id=? AND turn_id=?`, fixtureID, hostTurn).Scan(&nativeTurn)
			if err == nil && nativeTurn == "native-turn" {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("unassociated native turn not checkpointed: %q %v", nativeTurn, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		reopenReasoningOwner()
		// A foreign native turn would be accepted if replacement forgot the
		// previously observed native identity.
		native("item/agentMessage/delta", map[string]any{"turnId": "foreign-native", "itemId": "foreign", "delta": "must-not-appear"})
		inject(map[string]any{"kind": "turnStarted", "turnId": hostTurn, "deliveryId": "00000000-0000-4000-8000-000000000057"})
		native("turn/plan/updated", map[string]any{"turnId": "native-turn", "plan": []any{}})
		native("item/reasoning/summaryPartAdded", map[string]any{"turnId": "native-turn", "itemId": "reason"})
		native("serverRequest/resolved", map[string]any{"requestId": 43})
		native("thread/name/updated", map[string]any{"threadName": "Provider title"})
		native("thread/goal/updated", map[string]any{"goal": map[string]any{"objective": "Finish task", "status": "active", "tokenBudget": 500}})
		native("account/rateLimits/updated", map[string]any{"rateLimits": map[string]any{"planType": "plus", "primary": map[string]any{"usedPercent": 37.5, "windowDurationMins": 300, "resetsAt": 12345}}})
		native("error", map[string]any{"turnId": "native-turn", "error": map[string]any{"message": "retry 1", "additionalDetails": "disconnected"}, "willRetry": true})
		native("error", map[string]any{"turnId": "native-turn", "error": map[string]any{"message": "retry 2", "additionalDetails": "disconnected"}, "willRetry": true})
		native("warning", map[string]any{"message": "Transport fallback"})
		native("thread/tokenUsage/updated", map[string]any{"tokenUsage": map[string]any{"last": map[string]any{"totalTokens": 321}}})
		native("thread/tokenUsage/updated", map[string]any{"tokenUsage": map[string]any{"modelContextWindow": 4096}})
		tool := map[string]any{"id": "mcp-1", "type": "mcpToolCall", "server": "desktop", "tool": "js", "arguments": map[string]any{"title": "List apps", "code": "list()"}}
		native("item/started", map[string]any{"turnId": "native-turn", "item": tool})
		tool["result"] = map[string]any{"content": []any{map[string]any{"type": "text", "text": "one app"}}}
		native("item/completed", map[string]any{"turnId": "native-turn", "item": tool})
		command := map[string]any{"id": "command-1", "type": "commandExecution", "command": "pwd", "cwd": "/tmp", "status": "inProgress", "commandActions": []any{map[string]any{"type": "listFiles", "path": "/tmp"}}}
		native("item/started", map[string]any{"turnId": "native-turn", "item": command})
		native("item/commandExecution/outputDelta", map[string]any{"turnId": "native-turn", "itemId": "command-1", "delta": "/tmp\n"})
		command["status"], command["aggregatedOutput"], command["exitCode"] = "completed", "/tmp\n", 0
		native("item/completed", map[string]any{"turnId": "native-turn", "item": command})
		fileChange := map[string]any{"id": "patch-1", "type": "fileChange", "status": "inProgress", "changes": []any{map[string]any{"path": "src/app.rs", "kind": map[string]any{"type": "update"}, "diff": "@@ -1 +1 @@\n-old\n+new"}}}
		native("item/started", map[string]any{"turnId": "native-turn", "item": fileChange})
		fileChange["status"] = "completed"
		native("item/completed", map[string]any{"turnId": "native-turn", "item": fileChange})
		patchCommand := map[string]any{"id": "patch-command", "type": "commandExecution", "command": "apply_patch <<'PATCH'\n*** Begin Patch\n*** Update File: src/a.go\n@@\n-old\n+new\n*** End Patch\nPATCH", "cwd": "/tmp", "status": "inProgress"}
		native("item/started", map[string]any{"turnId": "native-turn", "item": patchCommand})
		patchCommand["status"] = "completed"
		patchCommand["aggregatedOutput"] = `{"stdout":"patched"}`
		native("item/completed", map[string]any{"turnId": "native-turn", "item": patchCommand})
		search := map[string]any{"id": "search-1", "type": "webSearch", "action": map[string]any{"type": "search", "query": "cats"}}
		native("item/started", map[string]any{"turnId": "native-turn", "item": search})
		search["results"] = []any{map[string]any{"ref_id": "r1", "url": "https://example.test/cats"}}
		native("item/completed", map[string]any{"turnId": "native-turn", "item": search})
		native("item/agentMessage/delta", map[string]any{"turnId": "native-turn", "itemId": "a", "delta": "alpha"})
		native("item/agentMessage/delta", map[string]any{"turnId": "native-turn", "itemId": "b", "delta": "beta \ue200ci"})
		for {
			var buffer string
			err := db.QueryRowContext(ctx, `SELECT json_extract(cursor_json,'$.buffer') FROM go_stable_codex_text_cursors WHERE task_id=? AND turn_id=?`, fixtureID, hostTurn).Scan(&buffer)
			if err == nil && buffer == "\ue200ci" {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("partial citation not checkpointed: %q %v", buffer, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		reopenReasoningOwner()
		native("item/agentMessage/delta", map[string]any{"turnId": "native-turn", "itemId": "b", "delta": "te\ue202r1\ue201"})
		native("item/reasoning/textDelta", map[string]any{"turnId": "native-turn", "itemId": "r", "contentIndex": 0, "delta": "first"})
		for {
			var index string
			err := db.QueryRowContext(ctx, `SELECT section_index FROM go_stable_codex_reasoning_cursors WHERE task_id=? AND turn_id=?`, fixtureID, hostTurn).Scan(&index)
			if err == nil && index == "0" {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("active reasoning cursor not checkpointed: %q %v", index, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		for i := 0; i < 2; i++ {
			native("item/reasoning/textDelta", map[string]any{"turnId": "native-turn", "itemId": "r", "contentIndex": 0, "delta": "\n"})
		}
		for {
			var count int
			err := db.QueryRowContext(ctx, `SELECT newlines FROM go_stable_historical_reasoning_pending WHERE task_id=? AND turn_id=?`, fixtureID, hostTurn).Scan(&count)
			if err == nil && count == 2 {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("active reasoning boundary not checkpointed: %d %v", count, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		var preGoal string
		if err := db.QueryRowContext(ctx, `SELECT coalesce(json_extract(data,'$.thread_goal.objective'),'MISSING') FROM session_details WHERE session_id=?`, fixtureID).Scan(&preGoal); err != nil || preGoal != "Finish task" {
			t.Fatalf("goal before reattach: %q %v", preGoal, err)
		}
		reopenReasoningOwner()
		native("item/reasoning/textDelta", map[string]any{"turnId": "native-turn", "itemId": "r", "contentIndex": 0, "delta": "continued"})
		native("item/reasoning/textDelta", map[string]any{"turnId": "native-turn", "itemId": "r", "contentIndex": 1, "delta": "second"})
		native("error", map[string]any{"message": "stream closed", "willRetry": false})
		inject(map[string]any{"kind": "turnCompleted", "turnId": hostTurn, "result": map[string]any{"status": "done"}})
		var textParts, reasoningParts []string
		starts := 0
		usages := 0
		activities := 0
		commands, background, changes, patches, patchBackground, searches, titles, planUsage, goals, retries, warnings, errorsSeen := 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
		for {
			var event map[string]any
			if err = client.ReadJSON(&event); err != nil {
				t.Fatal(err)
			}
			if event["type"] != "event" {
				continue
			}
			wire := event["event"].(map[string]any)
			switch wire["kind"] {
			case "turnStarted":
				starts++
			case "usageUpdated":
				usages++
				payload := wire["payload"].(map[string]any)
				if (usages == 1 && (payload["contextTokens"] != float64(321) || payload["contextWindow"] != nil)) || (usages == 2 && (payload["contextTokens"] != nil || payload["contextWindow"] != float64(4096))) {
					t.Fatalf("usage update: %+v", wire)
				}
			case "autoTitleUpdated":
				titles++
				if wire["payload"] != "Provider title" {
					t.Fatalf("provider title: %+v", wire)
				}
			case "goalUpdated":
				goals++
				payload := wire["payload"].(map[string]any)
				if payload["objective"] != "Finish task" || payload["status"] != "active" || payload["tokenBudget"] != float64(500) {
					t.Fatalf("provider goal: %+v", wire)
				}
			case "error":
				errorsSeen++
				if wire["payload"] != "stream closed" {
					t.Fatalf("terminal error: %+v", wire)
				}
			case "planUsageUpdated":
				planUsage++
				payload := wire["payload"].(map[string]any)
				windows := payload["windows"].([]any)
				window := windows[0].(map[string]any)
				if payload["planLabel"] != "Plus" || len(windows) != 1 || window["label"] != "5-hour limit" || window["percent"] != 37.5 || window["resetsAt"] != float64(12345) {
					t.Fatalf("plan usage: %+v", wire)
				}
			case "richActivity":
				payload := wire["payload"].(map[string]any)
				if payload["source_id"] == "mcp-1" {
					activities++
					if payload["title"] != "List apps" || payload["tool_name"] != "js" || payload["mcp_server"] != "desktop" || payload["complete"] != (activities == 2) || (activities == 2 && payload["output"] != "one app") {
						t.Fatalf("MCP activity: %+v", wire)
					}
				} else if payload["source_id"] == "command-1" {
					commands++
					if payload["kind"] != "fileList" || payload["title"] != "List files" || payload["display_target"] != "/tmp" || payload["complete"] != (commands == 2) || (commands == 2 && payload["output"] != "/tmp\n\nExit code: 0") {
						t.Fatalf("command activity: %+v", wire)
					}
				} else if payload["source_id"] == "patch-1" {
					changes++
					files := payload["file_changes"].([]any)
					file := files[0].(map[string]any)
					if payload["kind"] != "fileChange" || payload["complete"] != (changes == 2) || len(files) != 1 || file["path"] != "src/app.rs" || file["additions"] != float64(1) || file["deletions"] != float64(1) {
						t.Fatalf("file change: %+v", wire)
					}
				} else if payload["source_id"] == "patch-command" {
					patches++
					files := payload["file_changes"].([]any)
					file := files[0].(map[string]any)
					if payload["kind"] != "fileChange" || payload["complete"] != (patches == 2) || (patches == 2 && payload["output"] != "patched") || len(files) != 1 || file["path"] != "src/a.go" || file["diff"] != "@@\n-old\n+new\n" {
						t.Fatalf("patch command: %+v", wire)
					}
				} else if payload["source_id"] == "search-1" {
					searches++
					if payload["kind"] != "search" || payload["title"] != "Search for cats" || payload["display_target"] != "cats" || payload["complete"] != (searches == 2) {
						t.Fatalf("search activity: %+v", wire)
					}
				} else if payload["source_id"] == "codex-retry:native-turn" {
					retries++
					if payload["complete"] != false || payload["detail"] != fmt.Sprintf("retry %d: disconnected", retries) {
						t.Fatalf("retry activity: %+v", wire)
					}
				} else if payload["source_id"] == "codex-warning:thread-1" {
					warnings++
					if payload["title"] != "Transport fallback" || payload["complete"] != true {
						t.Fatalf("warning activity: %+v", wire)
					}
				} else {
					t.Fatalf("unexpected activity: %+v", wire)
				}
			case "backgroundWork":
				payload := wire["payload"].(map[string]any)
				if payload["key"].(map[string]any)["providerId"] == "patch-command" {
					patchBackground++
					if payload["type"] != "upsert" || (patchBackground == 2 && payload["output"] != `{"stdout":"patched"}`) {
						t.Fatalf("patch work: %+v", wire)
					}
					continue
				}
				background++
				if background == 2 && (payload["type"] != "outputDelta" || payload["delta"] != "/tmp\n") {
					t.Fatalf("command output: %+v", wire)
				}
				if background != 2 && payload["type"] != "upsert" {
					t.Fatalf("command work: %+v", wire)
				}
			case "textDelta":
				textParts = append(textParts, wire["payload"].(string))
			case "reasoningDelta":
				reasoningParts = append(reasoningParts, wire["payload"].(string))
			case "turnFinished":
				if starts != 1 || usages != 2 || activities != 2 || commands != 2 || changes != 2 || patches != 2 || patchBackground != 2 || background != 3 || searches != 2 || titles != 1 || planUsage != 1 || goals != 1 || retries != 2 || warnings != 1 || errorsSeen != 1 || strings.Join(textParts, "") != "alpha\n\nbeta [1](https://example.test/cats)" || strings.Join(reasoningParts, "") != "first\n\ncontinued\n\nsecond" {
					t.Fatalf("native stream: starts=%d usages=%d activities=%d commands=%d changes=%d patches=%d patchBackground=%d background=%d searches=%d text=%q reasoning=%q", starts, usages, activities, commands, changes, patches, patchBackground, background, searches, textParts, reasoningParts)
				}
				var count int
				var title string
				if err = db.QueryRowContext(ctx, `SELECT title FROM sessions WHERE id=?`, fixtureID).Scan(&title); err != nil || title != "Task" {
					t.Fatalf("explicit title changed: %q %v", title, err)
				}
				if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND content=?`, fixtureID, "alpha\n\nbeta [1](https://example.test/cats)").Scan(&count); err != nil || count != 1 {
					t.Fatalf("native transcript: count=%d err=%v", count, err)
				}
				var tokens, window int
				if err = db.QueryRowContext(ctx, `SELECT json_extract(data,'$.context_usage.tokens'),json_extract(data,'$.context_usage.window') FROM session_details WHERE session_id=?`, fixtureID).Scan(&tokens, &window); err != nil || tokens != 321 || window != 4096 {
					t.Fatalf("native context usage: tokens=%d window=%d err=%v", tokens, window, err)
				}
				var goal string
				if err = db.QueryRowContext(ctx, `SELECT json_extract(data,'$.thread_goal.objective') FROM session_details WHERE session_id=?`, fixtureID).Scan(&goal); err != nil || goal != "Finish task" {
					t.Fatalf("persisted goal: %q %v", goal, err)
				}
				var detail string
				if err = db.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, fixtureID).Scan(&detail); err != nil || strings.Count(detail, `"source_id":"mcp-1"`) != 1 || !strings.Contains(detail, `"output":"one app"`) {
					t.Fatalf("persisted MCP activity: %s err=%v", detail, err)
				}
				if strings.Count(detail, `"source_id":"command-1"`) != 1 || !strings.Contains(detail, `"output":"/tmp\n\nExit code: 0"`) {
					t.Fatalf("persisted command activity: %s", detail)
				}
				if strings.Count(detail, `"source_id":"patch-1"`) != 1 || !strings.Contains(detail, `"path":"src/app.rs"`) {
					t.Fatalf("persisted file change: %s", detail)
				}
				if strings.Count(detail, `"source_id":"patch-command"`) != 1 || !strings.Contains(detail, `"path":"src/a.go"`) || !strings.Contains(detail, `"output":"patched"`) {
					t.Fatalf("persisted patch command: %s", detail)
				}
				if strings.Count(detail, `"source_id":"search-1"`) != 1 {
					t.Fatalf("persisted search activity: %s", detail)
				}
				if strings.Count(detail, `"source_id":"codex-retry:native-turn"`) != 1 || !strings.Contains(detail, `"detail":"retry 2: disconnected"`) {
					t.Fatalf("persisted retry activity: %s", detail)
				}
				if err = db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND content=?`, fixtureID, "stream closed").Scan(&count); err != nil || count != 1 {
					t.Fatalf("persisted terminal error: count=%d %v", count, err)
				}
				goto codexFinished
			}
		}
	codexFinished:
		var savedThread, savedNative, savedItem, savedIndex string
		if err := db.QueryRowContext(ctx, `SELECT thread_id,native_turn_id,item_id,section_index FROM go_stable_codex_reasoning_cursors WHERE task_id=? AND turn_id=?`, fixtureID, hostTurn).Scan(&savedThread, &savedNative, &savedItem, &savedIndex); err != nil || savedThread != "thread-1" || savedNative != "native-turn" || savedItem != "r" || savedIndex != "1" {
			t.Fatalf("saved Codex reasoning cursor: %q %q %q %q %v", savedThread, savedNative, savedItem, savedIndex, err)
		}
		// Late search references and a split citation must remain bound to the
		// settled turn across another owner replacement.
		reopenReasoningOwner()
		search["results"] = []any{map[string]any{"ref_id": "r2", "url": "https://example.test/late"}}
		native("item/completed", map[string]any{"turnId": "native-turn", "item": search})
		native("item/agentMessage/delta", map[string]any{"turnId": "native-turn", "itemId": "b", "delta": " late \ue200ci"})
		for {
			var buffer string
			err := db.QueryRowContext(ctx, `SELECT json_extract(cursor_json,'$.buffer') FROM go_stable_codex_text_cursors WHERE task_id=? AND turn_id=?`, fixtureID, hostTurn).Scan(&buffer)
			if err == nil && buffer == "\ue200ci" {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("late citation boundary not checkpointed: %q %v", buffer, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		reopenReasoningOwner()
		native("item/agentMessage/delta", map[string]any{"turnId": "native-turn", "itemId": "b", "delta": "te\ue202r2\ue201"})
		for {
			var count int
			err := db.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=? AND instr(content,'[2](https://example.test/late)')>0`, fixtureID).Scan(&count)
			if err == nil && count == 1 {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("late citation not restored: %d %v", count, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		// The late reasoning cursor also comes from the checkpoint.
		native("item/reasoning/textDelta", map[string]any{"turnId": "native-turn", "itemId": "r", "contentIndex": 1, "delta": "late reasoning"})
		native("item/reasoning/textDelta", map[string]any{"turnId": "native-turn", "itemId": "r", "contentIndex": 2, "delta": "later section"})
		for {
			var detail, index string
			err := db.QueryRowContext(ctx, `SELECT d.data,c.section_index FROM session_details d JOIN go_stable_codex_reasoning_cursors c ON c.task_id=d.session_id WHERE d.session_id=? AND c.turn_id=?`, fixtureID, hostTurn).Scan(&detail, &index)
			if err == nil && index == "2" && strings.Contains(detail, `late reasoning\n\nlater section`) {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("late Codex reasoning not checkpointed: index=%q err=%v", index, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		var priorCursor int64
		if err := db.QueryRowContext(ctx, `SELECT applied_seq FROM stable_runtime_links WHERE session_id=?`, fixtureID).Scan(&priorCursor); err != nil {
			t.Fatal(err)
		}
		historicalSub, err := hub.Subscribe(transport.Admission{HistoricalTranscriptInvalidation: true}, "")
		if err != nil {
			t.Fatal(err)
		}
		defer hub.Unsubscribe(historicalSub)
		tool["result"] = map[string]any{"content": []any{map[string]any{"type": "text", "text": "late app result"}}}
		native("item/completed", map[string]any{"turnId": "native-turn", "item": tool})
		for {
			var detail string
			var cursor int64
			err := db.QueryRowContext(ctx, `SELECT d.data,l.applied_seq FROM session_details d JOIN stable_runtime_links l ON l.session_id=d.session_id WHERE d.session_id=?`, fixtureID).Scan(&detail, &cursor)
			if err == nil && cursor > priorCursor && strings.Contains(detail, `"output":"late app result"`) && strings.Count(detail, `"source_id":"mcp-1"`) == 1 {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("late MCP completion not checkpointed: cursor=%d detail=%s err=%v", cursor, detail, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		for {
			select {
			case event := <-historicalSub.Messages:
				if event.Event.Kind == "transcriptInvalidated" {
					if string(event.Event.Payload) != "null" {
						t.Fatalf("late MCP invalidation: %+v", event)
					}
					goto observedLateMCP
				}
			case <-ctx.Done():
				t.Fatal("late MCP invalidation was not published")
			}
		}
	observedLateMCP:
		var payloadCount int
		if err := db.QueryRowContext(ctx, `SELECT count(*) FROM transcript_payloads WHERE session_id=? AND field='output' AND content=?`, fixtureID, []byte("late app result")).Scan(&payloadCount); err != nil || payloadCount != 1 {
			t.Fatalf("late MCP indexed payload: %d %v", payloadCount, err)
		}
		if err := db.QueryRowContext(ctx, `SELECT applied_seq FROM stable_runtime_links WHERE session_id=?`, fixtureID).Scan(&priorCursor); err != nil {
			t.Fatal(err)
		}
		fileChange["changes"] = []any{map[string]any{"path": "src/app.rs", "kind": map[string]any{"type": "update"}, "diff": "@@ -1 +1 @@\n-old\n+late-file-result\n"}}
		native("item/completed", map[string]any{"turnId": "native-turn", "item": fileChange})
		for {
			var detail string
			var cursor int64
			err := db.QueryRowContext(ctx, `SELECT d.data,l.applied_seq FROM session_details d JOIN stable_runtime_links l ON l.session_id=d.session_id WHERE d.session_id=?`, fixtureID).Scan(&detail, &cursor)
			if err == nil && cursor > priorCursor && strings.Contains(detail, "+late-file-result") && strings.Count(detail, `"source_id":"patch-1"`) == 1 {
				break
			}
			if ctx.Err() != nil {
				t.Fatalf("late file completion not checkpointed: cursor=%d err=%v", cursor, err)
			}
			time.Sleep(10 * time.Millisecond)
		}
		for {
			select {
			case event := <-historicalSub.Messages:
				if event.Event.Kind == "transcriptInvalidated" {
					if string(event.Event.Payload) != "null" {
						t.Fatalf("late file invalidation: %+v", event)
					}
					goto observedLateFile
				}
			case <-ctx.Done():
				t.Fatal("late file invalidation was not published")
			}
		}
	observedLateFile:
		if err := db.QueryRowContext(ctx, `SELECT count(*) FROM transcript_payloads WHERE session_id=? AND field='file_changes' AND CAST(content AS TEXT) LIKE '%+late-file-result%'`, fixtureID).Scan(&payloadCount); err != nil || payloadCount != 1 {
			t.Fatalf("late file indexed payload: %d %v", payloadCount, err)
		}
		commandSub, err := hub.Subscribe(transport.Admission{}, "")
		if err != nil {
			t.Fatal(err)
		}
		defer hub.Unsubscribe(commandSub)
		for _, tc := range []struct {
			source string
			item   map[string]any
			marker string
		}{
			{"command-1", map[string]any{"id": "command-1", "type": "commandExecution", "command": "pwd", "cwd": "/tmp", "status": "completed", "aggregatedOutput": "late command result\n", "exitCode": 0}, "late command result"},
			{"command-late", map[string]any{"id": "command-late", "type": "commandExecution", "command": "printf late", "status": "completed", "aggregatedOutput": "new late command\n", "exitCode": 0}, "new late command"},
		} {
			if err := db.QueryRowContext(ctx, `SELECT applied_seq FROM stable_runtime_links WHERE session_id=?`, fixtureID).Scan(&priorCursor); err != nil {
				t.Fatal(err)
			}
			native("item/completed", map[string]any{"turnId": "native-turn", "item": tc.item})
			for {
				var detail string
				var cursor int64
				err := db.QueryRowContext(ctx, `SELECT d.data,l.applied_seq FROM session_details d JOIN stable_runtime_links l ON l.session_id=d.session_id WHERE d.session_id=?`, fixtureID).Scan(&detail, &cursor)
				if err == nil && cursor > priorCursor && strings.Contains(detail, tc.marker) && strings.Count(detail, `"source_id":"`+tc.source+`"`) == 1 {
					break
				}
				if ctx.Err() != nil {
					t.Fatalf("late command %s not checkpointed: %v", tc.source, err)
				}
				time.Sleep(10 * time.Millisecond)
			}
			for {
				select {
				case event := <-commandSub.Messages:
					if event.Event.Kind == "backgroundWork" && strings.Contains(string(event.Event.Payload), `"providerId":"`+tc.source+`"`) && strings.Contains(string(event.Event.Payload), tc.marker) {
						if !strings.Contains(string(event.Event.Payload), `"status":"completed"`) {
							t.Fatalf("late command background: %s", event.Event.Payload)
						}
						goto observedLateCommand
					}
				case <-ctx.Done():
					t.Fatal("late command background was not published")
				}
			}
		observedLateCommand:
			if err := db.QueryRowContext(ctx, `SELECT count(*) FROM transcript_payloads WHERE session_id=? AND field='output' AND CAST(content AS TEXT) LIKE ?`, fixtureID, "%"+tc.marker+"%").Scan(&payloadCount); err != nil || payloadCount != 1 {
				t.Fatalf("late command indexed output: %d %v", payloadCount, err)
			}
		}
		for _, tc := range []struct {
			source, field string
			first, second map[string]any
			expected      string
		}{
			{"new-mcp", "output", map[string]any{"id": "new-mcp", "type": "mcpToolCall", "tool": "search", "result": map[string]any{"content": []any{map[string]any{"type": "text", "text": "first late search"}}}}, map[string]any{"id": "new-mcp", "type": "mcpToolCall", "tool": "search", "result": map[string]any{"content": []any{map[string]any{"type": "text", "text": "second late search"}}}}, "second late search"},
			{"new-file", "file_changes", map[string]any{"id": "new-file", "type": "fileChange", "changes": []any{map[string]any{"path": "late.go", "kind": "update", "diff": "@@ -1 +1 @@\n-old\n+first\n"}}}, map[string]any{"id": "new-file", "type": "fileChange", "changes": []any{map[string]any{"path": "late.go", "kind": "update", "diff": "@@ -1 +1 @@\n-old\n+second-late-file\n"}}}, "second-late-file"},
		} {
			var firstID string
			for i, value := range []map[string]any{tc.first, tc.second} {
				if err := db.QueryRowContext(ctx, `SELECT applied_seq FROM stable_runtime_links WHERE session_id=?`, fixtureID).Scan(&priorCursor); err != nil {
					t.Fatal(err)
				}
				native("item/completed", map[string]any{"turnId": "native-turn", "item": value})
				for {
					var id string
					var cursor int64
					err := db.QueryRowContext(ctx, `SELECT json_extract(a.value,'$.id'), l.applied_seq FROM session_details d JOIN stable_runtime_links l ON l.session_id=d.session_id, json_each(d.data,'$.transcript_blocks') b, json_each(b.value,'$.content.data') a WHERE d.session_id=? AND json_extract(a.value,'$.source_id')=?`, fixtureID, tc.source).Scan(&id, &cursor)
					if err == nil && cursor > priorCursor {
						if i == 0 {
							firstID = id
						} else if id != firstID {
							t.Fatalf("late %s identity changed: %q to %q", tc.source, firstID, id)
						}
						break
					}
					if ctx.Err() != nil {
						t.Fatalf("late %s not checkpointed: %v", tc.source, err)
					}
					time.Sleep(10 * time.Millisecond)
				}
			}
			var count int
			if err := db.QueryRowContext(ctx, `SELECT count(*) FROM session_details d, json_each(d.data,'$.transcript_blocks') b, json_each(b.value,'$.content.data') a WHERE d.session_id=? AND json_extract(a.value,'$.source_id')=?`, fixtureID, tc.source).Scan(&count); err != nil || count != 1 {
				t.Fatalf("late %s duplicated: %d %v", tc.source, count, err)
			}
			if err := db.QueryRowContext(ctx, `SELECT count(*) FROM transcript_payloads WHERE session_id=? AND entry_id=? AND field=? AND CAST(content AS TEXT) LIKE ?`, fixtureID, firstID, tc.field, "%"+tc.expected+"%").Scan(&count); err != nil || count != 1 {
				t.Fatalf("late %s indexed payload: %d %v", tc.source, count, err)
			}
		}
	}

	if err = db.QueryRowContext(ctx, `SELECT runtime_session_id FROM stable_runtime_links WHERE session_id=?`, fixtureID).Scan(&hostSession); err != nil || hostSession != runtime {
		t.Fatalf("replaced surviving host: %q %v", hostSession, err)
	}
	controller, err := registry2.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	stream, err := controller.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	receipt, err := stream.Command(ctx, nextRuntime)
	_ = stream.Close()
	if err != nil || receipt != nil {
		t.Fatalf("reattach created a second admission: %+v %v", receipt, err)
	}
	attached = send("00000000-0000-4000-8000-000000000051", runtime, map[string]any{"type": "attachSession"})
	if attached["outcome"].(map[string]any)["payload"].(map[string]any)["runtimeId"] != nextRuntime {
		t.Fatalf("reattached daemon runtime: %+v", attached)
	}
	inject(map[string]any{"kind": "terminated", "reason": map[string]any{"kind": "requested"}})
	select {
	case exit := <-exits:
		if exit.Err != nil || !exit.Terminated {
			t.Fatalf("pump exit: %+v", exit)
		}
	case <-ctx.Done():
		t.Fatal("pump did not retire runtime")
	}
	attached = send("00000000-0000-4000-8000-000000000047", nextRuntime, map[string]any{"type": "attachSession"})
	if attached["outcome"].(map[string]any)["payload"].(map[string]any)["runtimeId"] != nil {
		t.Fatalf("terminated runtime retained: %+v", attached)
	}
	select {
	case err := <-ingressErrors:
		t.Fatalf("unexpected ingress supervisor failure: %v", err)
	default:
	}
}

func testBossSchedulerRuntime(t *testing.T, ctx context.Context, db *sql.DB, dataRoot, project string, backend *StableRuntimeBackend, interrupt, missingReceipt, restart, computer bool) {
	t.Helper()
	const supervisor = "20000000-0000-4000-8000-000000000010"
	projectJSON, err := json.Marshal(project)
	if err != nil {
		t.Fatal(err)
	}
	raw := json.RawMessage(`{"revision":1,"identity":{"id":"` + supervisor + `"},"employees":[{"sessionId":"` + fixtureID + `","supervisorId":"` + supervisor + `","state":"queued","jobTitle":"Fixture dispatch","ticket":{"generation":1,"sequence":1,"provider":"codex","model":"fixture","project":` + string(projectJSON) + `,"prompt":"scheduler launch"}}]}`)
	var checkScope func(int) string
	var originalToken string
	if restart {
		raw = json.RawMessage(strings.Replace(string(raw), `"state":"queued"`, `"permissions":{"integrationIds":["remote"]},"state":"queued"`, 1))
		checkScope = fixtureMCP(t, backend, db)
	}
	if computer {
		raw = json.RawMessage(strings.Replace(string(raw), `"state":"queued"`, `"permissions":{"computerUse":true},"state":"queued"`, 1))
		settings := evaluationFixture(t, `{"computer_use_enabled":true,"computer_use_experiment_enabled":true}`)
		settings.ComputerRuntime = backend
		settings.ComputerUsePrincipal = func(context.Context, string) (bool, error) { return false, nil }
		backend.Fallback = settings
		peer := testTextKernel(t)
		backend.Start.launchComputer = func(context.Context, string) (*computerKernel, string, error) { return peer, "fixture-skill", nil }
		backend.Start.SavedComputerUse = settings.SavedComputerUse
		backend.Start.EmployeeComputer = func(ctx context.Context, task string) (*storage.StableAgentLaunch, func(context.Context) error, error) {
			snapshot, _, err := boss.ReadSnapshot(ctx, db)
			if err != nil {
				return nil, nil, err
			}
			grant, err := boss.EmployeeComputerAuthority(db, snapshot, task)
			return &storage.StableAgentLaunch{HelperPath: os.Getenv("GODDARD_AGENT_CLI_BINARY"), DescriptorDir: filepath.Join(dataRoot, "employee", task), DeveloperInstructions: "Fixture employee."}, grant, err
		}
	}
	if _, err = boss.SaveSnapshot(ctx, db, nil, raw); err != nil {
		t.Fatal(err)
	}
	if interrupt {
		if _, err = db.Exec(`CREATE TRIGGER interrupt_boss_confirmation BEFORE UPDATE ON boss_coordinator WHEN NEW.revision=3 BEGIN SELECT RAISE(ABORT,'interrupted Boss confirmation'); END`); err != nil {
			t.Fatal(err)
		}
	}
	owner, err := storage.OpenDataDirectoryOwner(dataRoot, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	gate, err := boss.NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	broker, err := resourcebroker.New(filepath.Join(dataRoot, "broker"))
	if err != nil {
		t.Fatal(err)
	}
	type outcome struct {
		result     boss.QueuedDispatchResult
		acceptance BossPromptAcceptance
		err        error
	}
	settled, failures := make(chan outcome, 1), make(chan error, 4)
	workerCtx, stop := context.WithCancel(ctx)
	defer stop()
	cfg := BossSchedulerConfig{
		DB: db, Gate: gate, Broker: broker,
		Select: func(context.Context, boss.QueuedEmployeeCandidate) (string, bool, error) {
			return "/fixture/provider", false, nil
		},
		Validate: func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return nil },
		Settle: func(_ context.Context, _ *boss.PromptAuthorityLease, result boss.QueuedDispatchResult, acceptance BossPromptAcceptance, err error) error {
			settled <- outcome{result, acceptance, err}
			return nil
		},
		Reconcile: func(context.Context) error { return nil },
		Finish:    func(context.Context) error { return nil },
		NextCheck: func(context.Context) time.Duration { return time.Hour },
		Report:    func(err error) { failures <- err },
	}
	worker, err := backend.StartBossDispatchScheduler(workerCtx, cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { stop(); <-worker.Done() }()
	var completed outcome
	select {
	case completed = <-settled:
		if !completed.result.Admission.Dispatching || completed.acceptance.Command == "" {
			t.Fatalf("queued dispatch result=%+v err=%v", completed.result, completed.err)
		}
		if interrupt {
			if completed.err == nil || !strings.Contains(completed.err.Error(), "interrupted Boss confirmation") || !completed.result.Launch.NeedsReconciliation {
				t.Fatalf("confirmation interruption result=%+v err=%v", completed.result, completed.err)
			}
		} else if completed.err != nil || !completed.result.Launch.Working {
			t.Fatalf("queued dispatch result=%+v err=%v", completed.result, completed.err)
		}
	case err := <-failures:
		t.Fatal(err)
	case <-ctx.Done():
		t.Fatal(ctx.Err())
	}
	if interrupt {
		stop()
		<-worker.Done()
		if _, err = db.Exec(`DROP TRIGGER interrupt_boss_confirmation`); err != nil {
			t.Fatal(err)
		}
		if missingReceipt {
			if _, err = db.Exec(`UPDATE go_stable_submission_intents SET receipt_json=NULL,state='attempting' WHERE task_id=? AND submit_command_id=?`, fixtureID, completed.acceptance.Command); err != nil {
				t.Fatal(err)
			}
		}
		var opts *storage.StableAdmissionOptions
		if restart {
			backend.mu.Lock()
			route := backend.routes[fixtureID]
			backend.mu.Unlock()
			if route == nil {
				t.Fatal("fixture has no runtime to reconnect")
			}
			originalToken = checkScope(404)
			backend.Unbind(fixtureID, completed.acceptance.Runtime)
			checkScope(401)
			owner := route.owner.(*storage.ManagedStableAttachment)
			if err = owner.Close(); err != nil {
				t.Fatal(err)
			}
			live, err := storage.LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			start := *backend.Start
			start.Manager = storage.NewStableRuntimeManager(live, &runtimeipc.ControllerRegistry{})
			backend = &StableRuntimeBackend{Hub: hub, Sessions: live, Start: &start}
			start.IngressBackend = backend
			checkScope = fixtureMCP(t, backend, db)
			model := "fixture"
			opts = &storage.StableAdmissionOptions{Provider: "codex", Mode: "ask", CWD: project, Binary: "/fixture/provider", Model: &model,
				BossAuthorize: func(context.Context, *sql.Conn) error { return nil }}
		}
		recoveryCtx, stopRecovery := context.WithCancel(ctx)
		defer stopRecovery()
		cycleDone, recoveryErrors := make(chan struct{}, 1), make(chan error, 1)
		cfg.Recovery = func(_ context.Context, candidate boss.QueuedEmployeeCandidate) (*storage.StableAdmissionOptions, *boss.ChainWorkspaceEvidence, error) {
			if candidate.SessionID != fixtureID || candidate.Generation != 1 {
				return nil, nil, fmt.Errorf("unexpected recovery candidate %s generation %d", candidate.SessionID, candidate.Generation)
			}
			return opts, nil, nil
		}
		cfg.Finish = func(context.Context) error { cycleDone <- struct{}{}; return nil }
		cfg.Report = func(err error) { recoveryErrors <- err }
		recoveryWorker, err := backend.StartBossDispatchScheduler(recoveryCtx, cfg)
		if err != nil {
			t.Fatal(err)
		}
		defer func() { stopRecovery(); <-recoveryWorker.Done() }()
		select {
		case err = <-recoveryErrors:
			t.Fatal(err)
		case <-cycleDone:
		case <-ctx.Done():
			t.Fatal(ctx.Err())
		}
		conn, err := db.Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer conn.Close()
		list, err := storage.ListStableSubmissionIntents(ctx, conn, fixtureID)
		if err != nil || len(list) != 1 || list[0].Submission.SubmitCommandID != completed.acceptance.Command {
			t.Fatalf("recovery changed the submitted command: count=%d err=%v", len(list), err)
		}
	}
	stored, revision, err := boss.ReadSnapshot(ctx, db)
	if err != nil || !strings.Contains(string(stored), `"state":"working"`) {
		t.Fatalf("Boss dispatch was not confirmed: %s %v", stored, err)
	}
	if restart && checkScope(404) != originalToken {
		t.Fatal("recovery changed provider credential")
	}
	if computer {
		backend.mu.Lock()
		route := backend.routes[fixtureID]
		backend.mu.Unlock()
		if route == nil || route.computer == nil {
			t.Fatal("missing employee computer kernel")
		}
		request := transport.Request{SessionID: fixtureID, RuntimeID: route.runtime, Command: json.RawMessage(`{"type":"agentComputerUse","code":"fixture"}`), StableIngress: true, DeferredIngress: true}
		ingress := employeeAgentIngress{backend: backend, task: fixtureID, runtime: route.runtime, authorize: route.computer.authorize}
		if out, err := ingress.Handle(ctx, request, fixtureID); err != nil || !strings.Contains(string(out), `"result":1`) {
			t.Fatalf("employee computer request %s %v", out, err)
		}
		unrelated := request
		unrelated.Command = json.RawMessage(`{"type":"agentReadSession"}`)
		if _, err := ingress.Handle(ctx, unrelated, fixtureID); err == nil || err.Error() != "employee computer access is unavailable" {
			t.Fatal("unrelated agent command allowed")
		}
		blocked := request
		blocked.Command = json.RawMessage(`{"type":"agentComputerUse","code":"wait"}`)
		done := make(chan error, 1)
		go func() { _, err := ingress.Handle(ctx, blocked, fixtureID); done <- err }()
		for {
			if _, err := os.Stat(filepath.Join(route.computer.cwd, "started")); err == nil {
				break
			}
			select {
			case err := <-done:
				t.Fatalf("operation ended early %v", err)
			case <-ctx.Done():
				t.Fatal(ctx.Err())
			case <-time.After(time.Millisecond):
			}
		}
		current := strings.Replace(string(stored), `"computerUse":true`, `"computerUse":false`, 1)
		current = strings.Replace(current, fmt.Sprintf(`"revision":%d`, revision), fmt.Sprintf(`"revision":%d`, revision+1), 1)
		if _, err = boss.SaveSnapshot(ctx, db, &revision, json.RawMessage(current)); err != nil {
			t.Fatal(err)
		}
		select {
		case err := <-done:
			if !errors.Is(err, errComputerUnavailable) {
				t.Fatalf("revoked request returned %v", err)
			}
		case <-time.After(4 * time.Second):
			t.Fatal("running script survived grant revocation")
		}
		if _, err := backend.Handle(ctx, request, fixtureID); err == nil {
			t.Fatal("revoked grant usable by existing kernel")
		}
	}

}
