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
	host := exec.Command(hostBinary, "--root", root, "--namespace", "go-cli-fixture", "--enable-fake-adapter")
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
	owner, err := (&runtimeipc.ControllerRegistry{}).Get(ctx, root, identity.Controller, runtimeipc.CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	stream, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Close()
	if _, err = stream.Reconcile(ctx, owner.Grant().Epoch); err != nil {
		t.Fatal(err)
	}
	const runtime = "10000000-0000-4000-8000-000000000001"
	const requestID = "10000000-0000-4000-8000-000000000002"
	session := runtimeipc.SessionRef{SessionID: runtime, Generation: 1}
	receipt, err := owner.Execute(ctx, requestID, nil, json.RawMessage(`{"op":"admitSession","sessionId":"`+runtime+`","adapter":"fake","launch":null,"requested":{"options":null}}`))
	if err != nil || !json.Valid(receipt.Disposition) {
		t.Fatalf("host admission: %v", err)
	}
	prepared, err := runtimeipc.PrepareAgentIngress(root, filepath.Join(t.TempDir(), "agent"), agentBinary, fixtureID, "", "")
	if err != nil {
		t.Fatal(err)
	}
	if err = runtimeipc.ProvisionAgentIngress(ctx, stream, owner.Grant().Epoch, root, fixtureID, session, prepared, nil, false); err != nil {
		t.Fatal(err)
	}
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	scratchRoot := t.TempDir()
	backend := &countedIngressBackend{next: &ScratchBackend{Store: storage.NewScratchStore(scratchRoot, live)}}
	route := func(request runtimeipc.ForwardedRequest) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func()) {
		if request.Session != session {
			return "", runtimeipc.SessionRef{}, nil, nil
		}
		return fixtureID, session, func(ctx context.Context, forwarded runtimeipc.ForwardedRequest) json.RawMessage {
			return transport.ExecuteAgentIngress(ctx, backend, fixtureID, runtime, forwarded.RequestID, forwarded.Subject)
		}, func() {}
	}
	serviceCtx, stopService := context.WithCancel(ctx)
	done := make(chan error, 1)
	go func() { done <- storage.RunStableIngressService(serviceCtx, owner, db, route) }()
	defer func() { stopService(); <-done }()
	cliHome := t.TempDir()
	runCLI := func() []byte {
		t.Helper()
		cli := exec.CommandContext(ctx, filepath.Join(prepared.HelperDir, "goddard-agent"), "scratch", "fixtures")
		cli.Env = []string{"PATH=/usr/bin:/bin", "HOME=" + cliHome, "GODDARD_RUNTIME_INGRESS=" + prepared.Descriptor, "GODDARD_TASK_ID=" + fixtureID, "GODDARD_RUNTIME_REQUEST_ID=10000000-0000-4000-8000-000000000003"}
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
	output := runCLI()
	expected := filepath.Join(scratchRoot, "scratch", fixtureID, "fixtures")
	if strings.TrimSpace(string(output)) != "path: "+expected {
		t.Fatalf("unexpected CLI result: %s", output)
	}
	if _, err = os.Stat(expected); err != nil {
		t.Fatal(err)
	}
	if again := runCLI(); string(again) != string(output) || backend.calls.Load() != 1 {
		t.Fatalf("CLI replay changed result or executed again: calls=%d", backend.calls.Load())
	}
}
