//go:build darwin || linux

package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type countedIngressBackend struct {
	next  transport.RequestBackend
	calls atomic.Int32
}

func (b *countedIngressBackend) Handle(ctx context.Context, request transport.Request, task string) (json.RawMessage, error) {
	b.calls.Add(1)
	return b.next.Handle(ctx, request, task)
}

// This runs the real CLI and Rust host against the Go ingress and scratch
// implementations. All credentials, files, and processes belong to the test.
func TestStableIngressCLIThroughGoScratch(t *testing.T) {
	testStableIngressCLIThroughGoScratch(t, "")
}

func TestStableIngressCLIQuestionPersistenceFailure(t *testing.T) {
	testStableIngressCLIThroughGoScratch(t, "receipt")
}

func TestStableIngressCLIQuestionIntentFailure(t *testing.T) {
	testStableIngressCLIThroughGoScratch(t, "intent")
}

func TestStableIngressCLIQuestionAnswer(t *testing.T) {
	testStableIngressCLIThroughGoScratch(t, "answer")
}

func testStableIngressCLIThroughGoScratch(t *testing.T, failureMode string) {
	t.Helper()
	hostBinary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	agentBinary := os.Getenv("GODDARD_AGENT_CLI_BINARY")
	if hostBinary == "" || agentBinary == "" {
		t.Skip("set runtime fixture and agent CLI binary paths")
	}
	root := filepath.Join(t.TempDir(), "runtime")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	host := exec.Command(hostBinary, "--root", root, "--namespace", "go-cli-fixture", "--enable-fake-codex", "--event-stdin")
	hostInput, err := host.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	hostOutput, err := host.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	hostReplies := bufio.NewReader(hostOutput)
	inject := func(event string) {
		t.Helper()
		if _, err := fmt.Fprintln(hostInput, event); err != nil {
			t.Fatal(err)
		}
		line, err := hostReplies.ReadString('\n')
		if err != nil || strings.TrimSpace(line) != `{"accepted":true}` {
			t.Fatalf("host event injection: %q %v", line, err)
		}
	}
	if err := host.Start(); err != nil {
		t.Fatal(err)
	}
	type socket struct {
		path string
		info os.FileInfo
	}
	var sockets []socket
	defer func() {
		_ = host.Process.Kill()
		_ = host.Wait()
		for _, s := range sockets {
			if info, e := os.Lstat(s.path); e == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(info, s.info) {
				_ = os.Remove(s.path)
			}
		}
	}()
	deadline := time.Now().Add(15 * time.Second)
	for {
		endpoint, err := runtimeipc.ReadEndpoint(root)
		if err == nil {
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
	data, err := os.ReadFile(filepath.Join(root, "identity.json"))
	if err != nil {
		t.Fatal(err)
	}
	var identity struct {
		Controller string `json:"controller"`
	}
	if json.Unmarshal(data, &identity) != nil || identity.Controller == "" {
		t.Fatal("invalid runtime fixture identity")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	configuration := `{"type":"configuration","configuration":{"provider":"codex","options":{"mode":"ask"}},"auto_route":false}`
	if _, err := db.Exec(`UPDATE sessions SET task_configuration=?,agent_rename_allowed=1 WHERE id=?`, configuration, fixtureID); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	registry := &runtimeipc.ControllerRegistry{}
	manager := storage.NewStableRuntimeManager(live, registry)
	const runtime = "10000000-0000-4000-8000-000000000001"
	agentDir := filepath.Join(t.TempDir(), "agent")
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	reportCleanup := func(err error) { t.Errorf("resource cleanup: %v", err) }
	if err = manager.ConfigureResourceBroker(ctx, broker, reportCleanup); err != nil {
		t.Fatal(err)
	}
	const inheritedID = "10000000-0000-4000-8000-000000000020"
	if _, err = broker.Operate(fixtureID, "", resourcebroker.Operation{Action: "acquire", ID: inheritedID, Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "inherited", HolderPID: uint32(os.Getpid()), WaitSeconds: 60}); err != nil {
		t.Fatal(err)
	}
	opts := storage.StableAdmissionOptions{Provider: "codex", Mode: "ask", CWD: t.TempDir(), Binary: "/fixture/codex", Agent: true, AgentLaunch: &storage.StableAgentLaunch{HelperPath: agentBinary, DescriptorDir: agentDir, DeveloperInstructions: "Use goddard-agent for scoped commands.", ReconcileClaims: storage.BrokerAgentClaims(broker)}}
	attachment, err := manager.Admit(ctx, fixtureID, runtime, root, identity.Controller, runtimeipc.CurrentHello(), opts, 1)
	if err != nil {
		t.Fatalf("managed admission: %v", err)
	}
	defer attachment.Close()
	if err = attachment.PrepareDaemonRoute(ctx, runtime); err != nil {
		t.Fatal(err)
	}
	if err = attachment.ActivateDaemonRoute(ctx, runtime); err != nil {
		t.Fatal(err)
	}
	inherited, err := broker.Operate(fixtureID, "", resourcebroker.Operation{Action: "lease_status", ID: inheritedID})
	if err != nil || len(inherited.Reservations) != 1 || inherited.Reservations[0].OwnerPID == nil || *inherited.Reservations[0].OwnerPID != uint32(host.Process.Pid) {
		t.Fatalf("inherited resource was not anchored: %+v %v", inherited, err)
	}
	if err = attachment.EnableFreshResourceOwner(ctx, broker, uint32(os.Getpid())); err == nil || !strings.Contains(err.Error(), "does not match connected runtime peer") {
		t.Fatalf("foreign process enabled resource owner: %v", err)
	}
	if err = attachment.EnableFreshResourceOwner(ctx, broker, uint32(host.Process.Pid)); err != nil {
		t.Fatalf("fresh resource owner: %v", err)
	}
	if err = attachment.EnableFreshResourceOwner(ctx, broker, uint32(host.Process.Pid)); err == nil {
		t.Fatal("duplicate fresh resource owner accepted")
	}
	owner, err := registry.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	stream, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Close()
	inventory, err := stream.Reconcile(ctx, owner.Grant().Epoch)
	if err != nil {
		t.Fatal(err)
	}
	session := runtimeipc.SessionRef{SessionID: runtime, Generation: 1}
	var hostInventory struct {
		Sessions []struct {
			Claims  []runtimeipc.ResourceClaim `json:"claims"`
			Session runtimeipc.SessionRef      `json:"session"`
			Launch  struct {
				Agent struct {
					Env    map[string]string `json:"env"`
					CLIDir string            `json:"cliDir"`
				} `json:"agent"`
				DeveloperInstructions string `json:"developerInstructions"`
			} `json:"launch"`
		} `json:"sessions"`
	}
	if json.Unmarshal(inventory, &hostInventory) != nil || len(hostInventory.Sessions) != 1 {
		t.Fatal("invalid admitted launch inventory")
	}
	var claim struct {
		Reservations []string `json:"reservations"`
	}
	if len(hostInventory.Sessions[0].Claims) != 1 || json.Unmarshal(hostInventory.Sessions[0].Claims[0].Detail, &claim) != nil || len(claim.Reservations) != 1 || claim.Reservations[0] != inheritedID {
		t.Fatal("admission did not publish the verified inherited reservation")
	}
	if _, err = broker.Operate(fixtureID, "", resourcebroker.Operation{Action: "release", ID: inheritedID}); err != nil {
		t.Fatal(err)
	}
	launch := hostInventory.Sessions[0].Launch
	if hostInventory.Sessions[0].Session != session || launch.Agent.Env["GODDARD_TASK_ID"] != fixtureID || launch.Agent.Env["GODDARD_RUNTIME_INGRESS"] != filepath.Join(agentDir, "ingress.json") || launch.Agent.CLIDir == "" || launch.DeveloperInstructions == "" || len(launch.Agent.Env) != 2 {
		t.Fatal("agent launch did not retain scoped environment")
	}
	scratchRoot := t.TempDir()
	scratchBackend := &countedIngressBackend{next: &ScratchBackend{Store: storage.NewScratchStore(scratchRoot, live)}}
	metadata := &FixtureMetadataBackend{Sessions: live, Fallback: scratchBackend}
	backend := &ResourcesBackend{Resolve: manager.LeaseResourceOwner, IngressManager: manager, IsBoss: func(string) bool { return false }, Fallback: &AgentReadBackend{Sessions: live, Fallback: &AgentSearchBackend{DB: db, Sessions: live, ToolsEnabled: func() bool { return true }, Fallback: &AgentHistoryBackend{DB: db, Sessions: live, ToolsEnabled: func() bool { return true }, Fallback: metadata}}}}
	askHub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	metadata.Hub = askHub
	askBackend := &StableRuntimeBackend{Hub: askHub, Sessions: live, Fallback: backend, AgentAskEnabled: func() bool { return true }}
	metadata.BindRuntime(askBackend)
	metadata.ArchiveAuthority = ArchiveAuthority(db, askBackend.AgentAskEnabled)
	if err = askBackend.Bind(fixtureID, runtime, attachment); err != nil {
		t.Fatal(err)
	}
	execute := func(ctx context.Context, task, runtime string, forwarded runtimeipc.ForwardedRequest) json.RawMessage {
		if forwarded.DeferredExecution {
			return transport.ExecuteDeferredAgentIngress(ctx, askBackend, task, runtime, forwarded.RequestID, forwarded.Subject)
		}
		return transport.ExecuteAgentIngress(ctx, askBackend, task, runtime, forwarded.RequestID, forwarded.Subject)
	}
	done, err := attachment.StartIngressService(ctx, runtime, execute)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := attachment.StartIngressService(ctx, runtime, execute); err == nil {
		t.Fatal("duplicate ingress worker accepted")
	}
	// A failed tree deletion must wait for an in-flight agent resource call and
	// leave the live owner usable. The attachment deliberately has no UI route.
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	removalBackend := &StableRuntimeBackend{Hub: hub, Sessions: live, ResourceManager: manager}
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER fail_resource_task_delete BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	_, _, _, releaseRemovalLease, err := manager.LeaseResourceOwner(ctx, fixtureID, runtime)
	if err != nil {
		t.Fatal(err)
	}
	removalStarted, removalDone := make(chan struct{}), make(chan error, 1)
	go func() {
		close(removalStarted)
		removalDone <- removalBackend.RemoveSessionTreeAndDetachRuntimes(ctx, fixtureID)
	}()
	<-removalStarted
	select {
	case err = <-removalDone:
		releaseRemovalLease()
		t.Fatalf("task removal passed an in-flight resource operation: %v", err)
	case <-time.After(30 * time.Millisecond):
	}
	releaseRemovalLease()
	if err = <-removalDone; err == nil || !strings.Contains(err.Error(), "injected") {
		t.Fatalf("failed task removal: %v", err)
	}
	if _, err = db.ExecContext(ctx, `DROP TRIGGER fail_resource_task_delete`); err != nil {
		t.Fatal(err)
	}
	_, _, _, verifyLease, err := manager.LeaseResourceOwner(ctx, fixtureID, runtime)
	if err != nil {
		t.Fatalf("failed deletion retired the resource owner: %v", err)
	}
	verifyLease()
	defer attachment.Close()
	cliHome := t.TempDir()
	runCLI := func(requestID, name string) []byte {
		t.Helper()
		cli := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), "scratch", name)
		cli.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=" + requestID}
		output, err := cli.Output()
		if err != nil {
			var exit *exec.ExitError
			if errors.As(err, &exit) {
				t.Fatalf("agent CLI failed: %s", exit.Stderr)
			}
			t.Fatal(err)
		}
		return output
	}
	const firstRequest = "10000000-0000-4000-8000-000000000003"
	output := runCLI(firstRequest, "fixtures")
	expected := filepath.Join(scratchRoot, "scratch", fixtureID, "fixtures")
	if strings.TrimSpace(string(output)) != "path: "+expected {
		t.Fatalf("unexpected CLI result: %s", output)
	}
	if _, err = os.Stat(expected); err != nil {
		t.Fatal(err)
	}
	if again := runCLI(firstRequest, "fixtures"); string(again) != string(output) || scratchBackend.calls.Load() != 1 {
		t.Fatalf("CLI replay changed result or executed again: calls=%d", scratchBackend.calls.Load())
	}
	// The real helper reads its own hydrated transcript through the host ingress.
	readCLI := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), "read")
	readCLI.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=90000000-0000-4000-8000-000000000030"}
	readOutput, err := readCLI.Output()
	if err != nil {
		t.Fatalf("agent read failed: %v", err)
	}
	if !strings.Contains(string(readOutput), "taskId: "+fixtureID) || !strings.Contains(string(readOutput), "visible prompt") || strings.Contains(string(readOutput), "visible & literal") {
		t.Fatal("agent read did not preserve transcript visibility")
	}
	// Search follows the same real helper and host ingress path.
	searchCLI := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), "search", "visible")
	searchCLI.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=90000000-0000-4000-8000-000000000031"}
	searchOutput, err := searchCLI.Output()
	if err != nil || !strings.Contains(string(searchOutput), fixtureID) || !strings.Contains(string(searchOutput), "visible prompt") {
		t.Fatalf("agent search: %s %v", searchOutput, err)
	}
	historyCLI := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), "history", "search", "--text", "visible")
	historyCLI.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=90000000-0000-4000-8000-000000000032"}
	historyOutput, err := historyCLI.Output()
	if err != nil || !strings.Contains(string(historyOutput), fixtureID) || !strings.Contains(string(historyOutput), "visible prompt") {
		t.Fatalf("agent history search: %s %v", historyOutput, err)
	}
	renameSub, err := askHub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	renameCLI := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), "rename", "CLI renamed task")
	renameCLI.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=90000000-0000-4000-8000-000000000034"}
	if output, err := renameCLI.CombinedOutput(); err != nil {
		t.Fatalf("agent rename: %s %v", output, err)
	}
	select {
	case message := <-renameSub.Messages:
		if message.Type != "taskStateChanged" {
			t.Fatalf("rename notification: %+v", message)
		}
	case <-ctx.Done():
		t.Fatal("rename task state notification missing")
	}
	askHub.Unsubscribe(renameSub)
	var renamed string
	var grant int
	if err = db.QueryRow(`SELECT title,agent_rename_allowed FROM sessions WHERE id=?`, fixtureID).Scan(&renamed, &grant); err != nil || renamed != "CLI renamed task" || grant != 0 {
		t.Fatalf("agent rename persistence: %q %d %v", renamed, grant, err)
	}
	if failureMode == "" {
		sub, err := askHub.Subscribe(transport.Admission{}, "")
		if err != nil {
			t.Fatal(err)
		}
		defer askHub.Unsubscribe(sub)
		pending := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), "rename", "Approved through host")
		pending.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=90000000-0000-4000-8000-000000000035"}
		type permissionResult struct {
			output []byte
			err    error
		}
		finished := make(chan permissionResult, 1)
		go func() { output, err := pending.CombinedOutput(); finished <- permissionResult{output, err} }()
		var card struct {
			RequestID string `json:"requestId"`
		}
		select {
		case event := <-sub.Messages:
			if event.Event.Kind != "permission" || json.Unmarshal(event.Event.Payload, &card) != nil || !strings.HasPrefix(card.RequestID, "agent-rename-") {
				t.Fatalf("rename card: %+v", event)
			}
		case <-ctx.Done():
			t.Fatal("rename card was not published")
		}
		response, _ := json.Marshal(map[string]string{"type": "respond", "requestId": card.RequestID, "optionId": "once"})
		if _, err := askBackend.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: response}, ""); err != nil {
			t.Fatal(err)
		}
		select {
		case got := <-finished:
			if got.err != nil {
				t.Fatalf("interactive agent rename: %s %v", got.output, got.err)
			}
		case <-ctx.Done():
			t.Fatal("interactive agent rename did not finish")
		}
		if err = db.QueryRow(`SELECT title,agent_rename_allowed FROM sessions WHERE id=?`, fixtureID).Scan(&renamed, &grant); err != nil || renamed != "Approved through host" || grant != 0 {
			t.Fatalf("approved rename persistence: %q %d %v", renamed, grant, err)
		}
		// A scoped archive proposal must wait for a separate desktop decision.
		for n, option := range []string{"deny", "archive"} {
			for len(sub.Messages) > 0 {
				<-sub.Messages
			}
			archive := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), "archive", fixtureID, "--reason", "done")
			archive.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, []string{"GODDARD_RUNTIME_REQUEST_ID=90000000-0000-4000-8000-000000000036", "GODDARD_RUNTIME_REQUEST_ID=90000000-0000-4000-8000-000000000037"}[n]}
			go func() { output, err := archive.CombinedOutput(); finished <- permissionResult{output, err} }()
			select {
			case event := <-sub.Messages:
				if event.Event.Kind != "permission" || json.Unmarshal(event.Event.Payload, &card) != nil || !strings.HasPrefix(card.RequestID, "agent-archive-") {
					t.Fatalf("archive card: %+v", event)
				}
			case got := <-finished:
				t.Fatalf("archive returned before approval: %s %v", got.output, got.err)
			case <-ctx.Done():
				t.Fatal("archive card was not published")
			}
			response, _ = json.Marshal(map[string]string{"type": "respond", "requestId": card.RequestID, "optionId": option})
			if _, err := askBackend.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: response}, ""); err != nil {
				t.Fatal(err)
			}
			select {
			case got := <-finished:
				if option == "archive" && got.err != nil {
					t.Fatalf("approved archive: %s %v", got.output, got.err)
				}
				if option == "deny" && (got.err == nil || !strings.Contains(string(got.output), "declined")) {
					t.Fatalf("archive denial: %s %v", got.output, got.err)
				}
			case <-ctx.Done():
				t.Fatal("archive response did not reach agent")
			}
			var archived bool
			if err := db.QueryRowContext(ctx, "SELECT archived_at IS NOT NULL FROM sessions WHERE id=?", fixtureID).Scan(&archived); err != nil || archived != (option == "archive") {
				t.Fatalf("archive after %s: %v %v", option, archived, err)
			}
		}
		// Restore the fixture before starting its next provider turn.
		restore := json.RawMessage(`{"type":"updateTaskMetadata","updates":[{"session_id":"` + fixtureID + `","edit":{"type":"archive","archived_at":null}}]}`)
		if _, err := metadata.Handle(ctx, transport.Request{Command: restore}, ""); err != nil {
			t.Fatal(err)
		}
	}
	// The actual agent CLI and Rust host carry an ask while an unrelated
	// forwarded command completes through the same controller.
	askSub, err := askHub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer askHub.Unsubscribe(askSub)
	// Subscription replays the settled rename before the newly injected turn.
	for len(askSub.Messages) > 0 {
		<-askSub.Messages
	}
	const askTurn = "10000000-0000-4000-8000-000000000028"
	inject(`{"sessionId":"` + runtime + `","event":{"kind":"turnStarted","turnId":"` + askTurn + `","deliveryId":"10000000-0000-4000-8000-000000000029"}}`)
	for {
		_, err := attachment.RecoveryWorkingTurn(ctx)
		if errors.Is(err, storage.ErrWorkingTurnEventsPending) {
			break
		}
		if ctx.Err() != nil {
			t.Fatalf("host turn did not become pending: %v", err)
		}
		time.Sleep(10 * time.Millisecond)
	}
	// Keep the supervised-pump gate open without running a competing poller,
	// so the CLI request itself must catch up the real host's pending event.
	askBackend.routes[fixtureID].pump = &runtimeEventPump{ctx: ctx}
	askCLI := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), "ask", "--json", `{"questions":[{"question":"Proceed?"}]}`)
	askCLI.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=10000000-0000-4000-8000-000000000025"}
	type askResult struct {
		output []byte
		err    error
	}
	askDone := make(chan askResult, 1)
	go func() { output, err := askCLI.CombinedOutput(); askDone <- askResult{output, err} }()
	select {
	case started := <-askSub.Messages:
		if started.Event.Kind != "turnStarted" {
			t.Fatalf("unexpected turn event: %+v", started)
		}
	case <-ctx.Done():
		t.Fatal("host turn was not caught up")
	}
	askBackend.routes[fixtureID].mu.Lock()
	askBackend.routes[fixtureID].pump = nil
	askBackend.routes[fixtureID].mu.Unlock()
	var askID, askQuestionID string
	select {
	case opened := <-askSub.Messages:
		if opened.Event.Kind != "userInputRequested" {
			t.Fatalf("unexpected ask event: %+v", opened)
		}
		var payload struct {
			RequestID string `json:"requestId"`
			Questions []struct {
				ID string `json:"id"`
			} `json:"questions"`
		}
		if json.Unmarshal(opened.Event.Payload, &payload) != nil || payload.RequestID == "" || len(payload.Questions) != 1 {
			t.Fatal("invalid ask card")
		}
		askID = payload.RequestID
		askQuestionID = payload.Questions[0].ID
	case result := <-askDone:
		t.Fatalf("agent ask returned before the card: %s %v", result.output, result.err)
	case <-ctx.Done():
		t.Fatal("agent ask did not reach the desktop")
	}
	var savedTurn, savedCard string
	if err := db.QueryRowContext(ctx, `SELECT turn_id,card_id FROM go_stable_ask_cards WHERE request_id=?`, "10000000-0000-4000-8000-000000000025").Scan(&savedTurn, &savedCard); err != nil || savedTurn != askTurn || savedCard != askID {
		t.Fatalf("question admission was not bound before publication: %v", err)
	}
	if got := runCLI("10000000-0000-4000-8000-000000000026", "while-asking"); !strings.Contains(string(got), "while-asking") {
		t.Fatalf("parallel command: %s", got)
	}
	answerCommand := map[string]any{"type": "cancelUserInput", "requestId": askID}
	expectedOutcome := `"cancelled"`
	if failureMode == "answer" {
		answerCommand = map[string]any{"type": "respondUserInput", "requestId": askID, "answers": []any{map[string]any{"questionId": askQuestionID, "answers": []string{`A < B & "C"`}}}}
		expectedOutcome = `"answers"`
	}
	answer, _ := json.Marshal(answerCommand)
	if _, err = askBackend.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: answer}, ""); err != nil {
		t.Fatal(err)
	}
	select {
	case result := <-askDone:
		if result.err != nil {
			t.Fatalf("agent ask result: %s %v", result.output, result.err)
		}
	case <-ctx.Done():
		t.Fatal("agent ask did not settle")
	}
	var savedOutcome, receiptOutcome, intentOutcome string
	if err := db.QueryRowContext(ctx, `SELECT a.outcome_json,r.outcome,i.outcome_json FROM go_stable_ask_answers a JOIN stable_runtime_receipts r ON r.request_id=a.request_id JOIN go_stable_ask_answer_intents i ON i.request_id=a.request_id WHERE a.request_id=?`, "10000000-0000-4000-8000-000000000025").Scan(&savedOutcome, &receiptOutcome, &intentOutcome); err != nil || savedOutcome != receiptOutcome || savedOutcome != intentOutcome || !strings.Contains(savedOutcome, expectedOutcome) {
		t.Fatalf("question result and receipt were not saved together: %v", err)
	}
	if failureMode == "receipt" || failureMode == "intent" {
		select {
		case settled := <-askSub.Messages:
			if settled.Event.Kind != "requestSettled" {
				t.Fatalf("first question settlement: %+v", settled)
			}
		case <-ctx.Done():
			t.Fatal("first question did not settle")
		}
		trigger := `CREATE TRIGGER reject_cli_ask_answer BEFORE INSERT ON go_stable_ask_answers BEGIN SELECT RAISE(FAIL,'injected'); END`
		if failureMode == "intent" {
			trigger = `CREATE TRIGGER reject_cli_ask_answer BEFORE INSERT ON go_stable_ask_answer_intents BEGIN SELECT RAISE(FAIL,'injected'); END`
		}
		if _, err := db.ExecContext(ctx, trigger); err != nil {
			t.Fatal(err)
		}
		failedAskCLI := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), "ask", "--json", `{"questions":[{"question":"Retry?"}]}`)
		failedAskCLI.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=10000000-0000-4000-8000-000000000030"}
		failedAskDone := make(chan askResult, 1)
		go func() { output, err := failedAskCLI.CombinedOutput(); failedAskDone <- askResult{output, err} }()
		var failedID string
		select {
		case opened := <-askSub.Messages:
			var payload struct {
				RequestID string `json:"requestId"`
			}
			if opened.Event.Kind != "userInputRequested" || json.Unmarshal(opened.Event.Payload, &payload) != nil || payload.RequestID == "" {
				t.Fatalf("second question: %+v", opened)
			}
			failedID = payload.RequestID
		case result := <-failedAskDone:
			t.Fatalf("second ask returned early: %s %v", result.output, result.err)
		case <-ctx.Done():
			t.Fatal("second question did not open")
		}
		failedAnswer, _ := json.Marshal(map[string]any{"type": "cancelUserInput", "requestId": failedID})
		if _, err := askBackend.Handle(ctx, transport.Request{SessionID: fixtureID, RuntimeID: runtime, Command: failedAnswer}, ""); err == nil {
			t.Fatal("failed persistence acknowledged")
		}
		select {
		case event := <-askSub.Messages:
			t.Fatalf("failed persistence emitted settlement: %+v", event)
		default:
		}
		if failureMode == "intent" {
			select {
			case result := <-failedAskDone:
				t.Fatalf("agent received an unrecorded answer: %s %v", result.output, result.err)
			default:
			}
			var intentCount int
			if err := db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_ask_answer_intents WHERE request_id=?`, "10000000-0000-4000-8000-000000000030").Scan(&intentCount); err != nil || intentCount != 0 {
				t.Fatalf("failed intent persisted: %d %v", intentCount, err)
			}
			if _, err := db.ExecContext(ctx, `DROP TRIGGER reject_cli_ask_answer`); err != nil {
				t.Fatal(err)
			}
			return
		}
		select {
		case result := <-failedAskDone:
			if result.err == nil || !strings.Contains(string(result.output), "uncertain") {
				t.Fatalf("failed persistence host outcome: %s %v", result.output, result.err)
			}
		case <-ctx.Done():
			t.Fatal("failed question did not return uncertainty")
		}
		var failedReceipt string
		var failedAnswers int
		if err := db.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, "10000000-0000-4000-8000-000000000030").Scan(&failedReceipt); err != nil || !strings.Contains(failedReceipt, `"uncertain"`) {
			t.Fatalf("failed answer receipt: %v", err)
		}
		if err := db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_ask_answers WHERE request_id=?`, "10000000-0000-4000-8000-000000000030").Scan(&failedAnswers); err != nil || failedAnswers != 0 {
			t.Fatalf("failed answer persisted: %d %v", failedAnswers, err)
		}
		var failedIntent string
		if err := db.QueryRowContext(ctx, `SELECT outcome_json FROM go_stable_ask_answer_intents WHERE request_id=?`, "10000000-0000-4000-8000-000000000030").Scan(&failedIntent); err != nil || !strings.Contains(failedIntent, `"cancelled"`) {
			t.Fatalf("failed answer intent was not retained: %v", err)
		}
		inventory, err := stream.Reconcile(ctx, owner.Grant().Epoch)
		if err != nil {
			t.Fatal(err)
		}
		var pending struct {
			Sessions []struct {
				PendingIngress []string `json:"pendingIngress"`
			} `json:"sessions"`
		}
		if json.Unmarshal(inventory, &pending) != nil || len(pending.Sessions) != 1 {
			t.Fatal("invalid host inventory after uncertain answer")
		}
		found := false
		for _, id := range pending.Sessions[0].PendingIngress {
			if id == "10000000-0000-4000-8000-000000000030" {
				found = true
			}
		}
		if !found {
			t.Fatal("uncertain answer disappeared from host reconciliation inventory")
		}
		if _, err := db.ExecContext(ctx, `DROP TRIGGER reject_cli_ask_answer`); err != nil {
			t.Fatal(err)
		}
		return
	}
	inject(`{"sessionId":"` + runtime + `","event":{"kind":"turnCompleted","turnId":"` + askTurn + `","result":{"turn":{"status":"completed"}}}}`)
	for {
		if _, err = askBackend.PollRuntime(ctx, fixtureID, runtime); err != nil {
			t.Fatal(err)
		}
		working, err := attachment.RecoveryWorkingTurn(ctx)
		hubWorking, _, _ := askHub.AgentTurnObservation(fixtureID, runtime)
		if err == nil && !working && !hubWorking {
			break
		}
		if ctx.Err() != nil {
			t.Fatalf("host turn did not finish: %v", err)
		}
		time.Sleep(10 * time.Millisecond)
	}
	resourceCLI := func(requestID string, args ...string) []byte {
		t.Helper()
		cli := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), args...)
		cli.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=" + requestID}
		out, err := cli.Output()
		if err != nil {
			var exit *exec.ExitError
			if errors.As(err, &exit) {
				t.Fatalf("resource CLI failed: %s", exit.Stderr)
			}
			t.Fatal(err)
		}
		return out
	}
	if _, err = db.ExecContext(ctx, `UPDATE go_stable_resource_turns SET phase='invalid' WHERE task_id=?`, fixtureID); err != nil {
		t.Fatal(err)
	}
	failedCLI := exec.CommandContext(ctx, filepath.Join(launch.Agent.CLIDir, "goddard-agent"), "resource", "acquire", "--json", `{"resources":{"native_builds":1},"purpose":"fixture","wait_seconds":2}`, "--output", "json")
	failedCLI.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + launch.Agent.Env["GODDARD_RUNTIME_INGRESS"], "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=10000000-0000-4000-8000-000000000024"}
	if out, e := failedCLI.CombinedOutput(); e == nil || !strings.Contains(string(out), "resource preflight requires reconciliation") {
		t.Fatalf("persistent preflight failure was not reported: %s %v", out, e)
	}
	if _, err = db.ExecContext(ctx, `UPDATE go_stable_resource_turns SET phase='idle' WHERE task_id=?`, fixtureID); err != nil {
		t.Fatal(err)
	}
	statusBefore, err := broker.Operate(fixtureID, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(statusBefore.Reservations) != 0 {
		t.Fatalf("failed preflight acquired a reservation: %+v %v", statusBefore, err)
	}
	acquired := resourceCLI("10000000-0000-4000-8000-000000000021", "resource", "acquire", "--json", `{"resources":{"native_builds":1},"purpose":"fixture","wait_seconds":2}`, "--output", "json")
	var resource struct {
		ID       string `json:"id"`
		Borrowed bool   `json:"borrowed"`
	}
	if json.Unmarshal(acquired, &resource) != nil || resource.ID == "" || resource.Borrowed {
		t.Fatalf("invalid acquisition result: %s", acquired)
	}
	status, err := broker.Operate(fixtureID, "", resourcebroker.Operation{Action: "lease_status", ID: resource.ID})
	if err != nil || len(status.Reservations) != 1 || status.Reservations[0].OwnerPID == nil || *status.Reservations[0].OwnerPID != uint32(host.Process.Pid) {
		t.Fatalf("resource was not anchored: %+v %v", status, err)
	}
	resourceCLI("10000000-0000-4000-8000-000000000022", "resource", "release", resource.ID, "--output", "json")
	status, err = broker.Operate(fixtureID, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 0 {
		t.Fatalf("resource release did not settle: %+v %v", status, err)
	}
	if _, err := os.Stat(launch.Agent.Env["GODDARD_RUNTIME_INGRESS"]); err != nil {
		t.Fatal("agent descriptor was lost", err)
	}
	if err := attachment.Close(); err != nil {
		t.Fatal(err)
	}
	if err := <-done; !errors.Is(err, context.Canceled) {
		t.Fatalf("ingress worker did not stop on detach: %v", err)
	}
	route := manager.IngressRoute(owner, execute)
	if _, _, execute, _ := route(ctx, runtimeipc.ForwardedRequest{Session: session}, false); execute != nil {
		t.Fatal("detached runtime still accepts agent ingress")
	}
	if _, err := manager.Reattach(ctx, fixtureID, root, identity.Controller, runtimeipc.CurrentHello()); err == nil {
		t.Fatal("agent lease reattached without restoration")
	}
	descriptorPath := launch.Agent.Env["GODDARD_RUNTIME_INGRESS"]
	original, err := os.ReadFile(descriptorPath)
	if err != nil {
		t.Fatal(err)
	}
	foreignGrant, err := stream.IssueGrant(ctx, owner.Grant().Epoch, session, 60000)
	if err != nil {
		t.Fatal(err)
	}
	var swapped map[string]json.RawMessage
	if json.Unmarshal(original, &swapped) != nil {
		t.Fatal("invalid descriptor fixture")
	}
	swapped["grant"], err = json.Marshal(foreignGrant)
	if err != nil {
		t.Fatal(err)
	}
	substituted, err := json.Marshal(swapped)
	if err != nil {
		t.Fatal(err)
	}
	corrupt := strings.Replace(string(original), `"version":1`, `"version":2`, 1)
	if corrupt == string(original) {
		t.Fatal("descriptor fixture missing version")
	}
	if err = os.WriteFile(descriptorPath, []byte(corrupt), 0600); err != nil {
		t.Fatal(err)
	}
	live2, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	manager2 := storage.NewStableRuntimeManager(live2, &runtimeipc.ControllerRegistry{})
	if err = manager2.ConfigureResourceBroker(ctx, broker, reportCleanup); err != nil {
		t.Fatal(err)
	}
	const replacement = "10000000-0000-4000-8000-000000000005"
	if _, _, err = manager2.StartOrReattach(ctx, fixtureID, replacement, root, identity.Controller, runtimeipc.CurrentHello(), opts, 2); err == nil {
		t.Fatal("invalid original grant descriptor attached")
	}
	if err = os.WriteFile(descriptorPath, substituted, 0600); err != nil {
		t.Fatal(err)
	}
	if _, _, err = manager2.StartOrReattach(ctx, fixtureID, replacement, root, identity.Controller, runtimeipc.CurrentHello(), opts, 2); err == nil {
		t.Fatal("substituted valid grant attached")
	}
	if err = os.WriteFile(descriptorPath, original, 0600); err != nil {
		t.Fatal(err)
	}
	reattached, wasReattached, err := manager2.StartOrReattach(ctx, fixtureID, replacement, root, identity.Controller, runtimeipc.CurrentHello(), opts, 2)
	if err != nil || !wasReattached {
		t.Fatalf("agent reattachment: %v", err)
	}
	defer reattached.Close()
	if err = reattached.EnableFreshResourceOwner(ctx, broker, uint32(host.Process.Pid)); err == nil {
		t.Fatal("reattachment accepted fresh-only resource setup")
	}
	var failCleanup atomic.Bool
	if err = reattached.EnableResourceLifecycle(ctx, broker.CancelScope, func(task, id string) error {
		if failCleanup.Load() {
			return errors.New("injected resource cleanup failure")
		}
		return broker.CancelPrepared(task, id)
	}); err != nil {
		t.Fatalf("resource lifecycle reattachment: %v", err)
	}
	if err = reattached.BindResourceOwner(ctx, broker, uint32(os.Getpid())); err == nil || !strings.Contains(err.Error(), "does not match connected runtime peer") {
		t.Fatalf("foreign process bound reattached resource owner: %v", err)
	}
	if err = reattached.BindResourceOwner(ctx, broker, uint32(host.Process.Pid)); err != nil {
		t.Fatalf("resource owner reattachment: %v", err)
	}
	backend.Resolve = manager2.LeaseResourceOwner
	backend.IngressManager = manager2
	after, err := os.ReadFile(descriptorPath)
	if err != nil || string(after) != string(original) {
		t.Fatal("reattachment changed the original grant")
	}
	done2, err := reattached.StartIngressService(ctx, replacement, execute)
	if err != nil {
		t.Fatal(err)
	}
	if again := runCLI(firstRequest, "fixtures"); string(again) != string(output) || scratchBackend.calls.Load() != 2 {
		t.Fatal("reattached CLI replay reexecuted")
	}
	newOutput := runCLI("10000000-0000-4000-8000-000000000006", "after")
	if strings.TrimSpace(string(newOutput)) != "path: "+filepath.Join(scratchRoot, "scratch", fixtureID, "after") || scratchBackend.calls.Load() != 3 {
		t.Fatal("reattached CLI did not execute new request")
	}
	againResource := resourceCLI("10000000-0000-4000-8000-000000000023", "resource", "acquire", "--json", `{"resources":{"native_builds":1},"purpose":"reattached","wait_seconds":2}`, "--output", "json")
	resource = struct {
		ID       string `json:"id"`
		Borrowed bool   `json:"borrowed"`
	}{}
	if json.Unmarshal(againResource, &resource) != nil || resource.ID == "" {
		t.Fatalf("reattached acquisition: %s", againResource)
	}
	for i := 0; i < 20; i++ {
		page, err := reattached.Poll(ctx, 0, 10, 10000, func() (string, error) { return "10000000-0000-4000-8000-000000000099", nil })
		if err != nil {
			t.Fatalf("drain before stop: %v", err)
		}
		if !page.Committed {
			break
		}
		if i == 19 {
			t.Fatal("runtime did not drain")
		}
	}
	if _, err = db.ExecContext(ctx, `CREATE TRIGGER fail_agent_link_retirement BEFORE DELETE ON stable_runtime_links BEGIN SELECT RAISE(FAIL,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	failCleanup.Store(true)
	stopReceipt, stopErr := reattached.StopProviderSessionForSwitch(ctx, "10000000-0000-4000-8000-000000000007")
	if stopErr == nil || !strings.Contains(stopErr.Error(), "injected resource cleanup failure") || !strings.Contains(string(stopReceipt.Disposition), `"kind":"completed"`) {
		t.Fatalf("resource cleanup failure: %v", stopErr)
	}
	var candidates int
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_resource_candidates WHERE task_id=?`, fixtureID).Scan(&candidates); err != nil || candidates == 0 {
		t.Fatalf("failed cleanup lost its evidence: %d %v", candidates, err)
	}
	failCleanup.Store(false)
	if err = reattached.ReplayStoppedProviderSwitch(ctx, 10, 10000, func() (string, error) { return "10000000-0000-4000-8000-000000000097", nil }, func([]storage.StableDriverEvent) {}); err == nil || !strings.Contains(err.Error(), "injected") {
		t.Fatalf("injected retirement failure: %v", err)
	}
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_resource_candidates WHERE task_id=?`, fixtureID).Scan(&candidates); err != nil || candidates != 0 {
		t.Fatalf("termination did not clean resource candidates: %d %v", candidates, err)
	}
	status, err = broker.Operate(fixtureID, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 0 {
		t.Fatalf("termination retained agent reservation: %+v %v", status, err)
	}
	if _, err = os.Lstat(descriptorPath); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("confirmed stop left the agent descriptor")
	}
	var proofCount int
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_agent_retirements WHERE task_id=?`, fixtureID).Scan(&proofCount); err != nil || proofCount != 1 {
		t.Fatal("failed retirement lost recovery evidence")
	}
	if err = reattached.Close(); err != nil {
		t.Fatal(err)
	}
	if err = <-done2; !errors.Is(err, context.Canceled) {
		t.Fatalf("reattached service did not stop: %v", err)
	}
	if _, err = db.ExecContext(ctx, `DROP TRIGGER fail_agent_link_retirement`); err != nil {
		t.Fatal(err)
	}
	live3, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	registry3 := &runtimeipc.ControllerRegistry{}
	manager3 := storage.NewStableRuntimeManager(live3, registry3)
	recovered, didReattach, err := manager3.StartOrReattach(ctx, fixtureID, "10000000-0000-4000-8000-000000000008", root, identity.Controller, runtimeipc.CurrentHello(), opts, 3)
	if err != nil || !didReattach || !recovered.SwitchRecoveryPending() {
		t.Fatalf("stopped agent retirement recovery: %v", err)
	}
	defer recovered.Close()
	if err = recovered.ReplayStoppedProviderSwitch(ctx, 11, 11000, func() (string, error) { return "10000000-0000-4000-8000-000000000098", nil }, func([]storage.StableDriverEvent) {}); err == nil {
		t.Fatal("watched retirement succeeded without resource recovery")
	}
	if err = recovered.EnableResourceLifecycle(ctx, broker.CancelScope, broker.CancelPrepared); err != nil {
		t.Fatalf("recover resource lifecycle: %v", err)
	}
	if err = recovered.ReplayStoppedProviderSwitch(ctx, 11, 11000, func() (string, error) { return "10000000-0000-4000-8000-000000000098", nil }, func([]storage.StableDriverEvent) {}); !errors.Is(err, storage.ErrSwitchReplayChanged) {
		t.Fatalf("stopped agent replay: %v", err)
	}
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_agent_retirements WHERE task_id=?`, fixtureID).Scan(&proofCount); err != nil || proofCount != 0 {
		t.Fatal("completed retirement retained recovery evidence")
	}
	// A released claim with the original descriptor still present represents a
	// lost release response. Reconciliation may finish cleanup without issuing
	// a second release or deleting unrelated evidence.
	owner3, err := registry3.Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	stream3, err := owner3.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer stream3.Close()
	const separateRuntime = "10000000-0000-4000-8000-000000000010"
	separateRef := runtimeipc.SessionRef{SessionID: separateRuntime, Generation: 1}
	action := json.RawMessage(`{"op":"admitSession","sessionId":"` + separateRuntime + `","adapter":"codex","launch":{"binary":"/fixture/codex","cwd":"/tmp","approvalPolicy":"untrusted","sandbox":"read-only"},"requested":{"provider":"codex","options":null}}`)
	if _, err = owner3.Execute(ctx, "10000000-0000-4000-8000-000000000011", nil, action); err != nil {
		t.Fatal(err)
	}
	separate, err := runtimeipc.PrepareAgentIngress(root, filepath.Join(t.TempDir(), "agent"), agentBinary, fixtureID, "", "")
	if err != nil {
		t.Fatal(err)
	}
	if err = runtimeipc.ProvisionAgentIngress(ctx, stream3, owner3.Grant().Epoch, root, fixtureID, separateRef, separate, nil, false); err != nil {
		t.Fatal(err)
	}
	evidence, err := runtimeipc.AgentEvidence(root, fixtureID, separateRef, separate)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = owner3.Execute(ctx, "10000000-0000-4000-8000-000000000012", &separateRef, json.RawMessage(`{"op":"stopSession"}`)); err != nil {
		t.Fatal(err)
	}
	backup := separate.Descriptor + ".fixture-backup"
	if err = os.Rename(separate.Descriptor, backup); err != nil {
		t.Fatal(err)
	}
	if err = runtimeipc.RetireAgentIngress(ctx, stream3, owner3.Grant().Epoch, root, fixtureID, separate, evidence); err == nil {
		t.Fatal("missing descriptor allowed claim retirement")
	}
	if err = os.Rename(backup, separate.Descriptor); err != nil {
		t.Fatal(err)
	}
	if err = stream3.ReleaseClaim(ctx, owner3.Grant().Epoch, evidence.ClaimID); err != nil {
		t.Fatal(err)
	}
	if err = runtimeipc.RetireAgentIngress(ctx, stream3, owner3.Grant().Epoch, root, fixtureID, separate, evidence); err != nil {
		t.Fatalf("reconcile lost release response: %v", err)
	}
	if err = runtimeipc.RetireAgentIngress(ctx, stream3, owner3.Grant().Epoch, root, fixtureID, separate, evidence); err != nil {
		t.Fatalf("repeat confirmed cleanup: %v", err)
	}
	if _, err = os.Lstat(separate.Descriptor); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("reconciled descriptor remains")
	}
}
