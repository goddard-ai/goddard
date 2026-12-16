//go:build darwin || linux

package backend

import (
	"context"
	"encoding/json"
	"errors"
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
	hostBinary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	agentBinary := os.Getenv("GODDARD_AGENT_CLI_BINARY")
	if hostBinary == "" || agentBinary == "" {
		t.Skip("set runtime fixture and agent CLI binary paths")
	}
	root := filepath.Join(t.TempDir(), "runtime")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	host := exec.Command(hostBinary, "--root", root, "--namespace", "go-cli-fixture", "--enable-fake-codex")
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
	if _, err := db.Exec(`UPDATE sessions SET task_configuration=? WHERE id=?`, configuration, fixtureID); err != nil {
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
	inherited, err := broker.Operate(fixtureID, "", resourcebroker.Operation{Action: "lease_status", ID: inheritedID})
	if err != nil || len(inherited.Reservations) != 1 || inherited.Reservations[0].OwnerPID == nil || *inherited.Reservations[0].OwnerPID != uint32(host.Process.Pid) {
		t.Fatalf("inherited resource was not anchored: %+v %v", inherited, err)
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
	backend := &ResourcesBackend{Resolve: manager.LeaseResourceOwner, IngressManager: manager, IsBoss: func(string) bool { return false }, Fallback: scratchBackend}
	execute := func(ctx context.Context, task, runtime string, forwarded runtimeipc.ForwardedRequest) json.RawMessage {
		return transport.ExecuteAgentIngress(ctx, backend, task, runtime, forwarded.RequestID, forwarded.Subject)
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
	if err = reattached.BindResourceOwner(broker, uint32(host.Process.Pid)); err != nil {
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
	if again := runCLI(firstRequest, "fixtures"); string(again) != string(output) || scratchBackend.calls.Load() != 1 {
		t.Fatal("reattached CLI replay reexecuted")
	}
	newOutput := runCLI("10000000-0000-4000-8000-000000000006", "after")
	if strings.TrimSpace(string(newOutput)) != "path: "+filepath.Join(scratchRoot, "scratch", fixtureID, "after") || scratchBackend.calls.Load() != 2 {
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
