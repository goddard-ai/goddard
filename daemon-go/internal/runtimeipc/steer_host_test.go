//go:build darwin || linux

package runtimeipc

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
	"testing"
	"time"
)

func TestGoSteerActionAgainstRustRuntime(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "runtime")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--root", root, "--namespace", "go-steer-fixture", "--enable-fake-adapter", "--event-stdin")
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	type socket struct {
		path string
		info os.FileInfo
	}
	var sockets []socket
	defer func() {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
		for _, entry := range sockets {
			if info, err := os.Lstat(entry.path); err == nil && info.Mode()&os.ModeSocket != 0 && os.SameFile(entry.info, info) {
				_ = os.Remove(entry.path)
			}
		}
	}()
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	for {
		endpoint, err := ReadEndpoint(root)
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
		if ctx.Err() != nil {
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
		t.Fatal("invalid runtime identity")
	}
	client, hello, err := DialController(ctx, root, identity.Controller, CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	grant, err := client.AcquireControl(ctx, CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	const session = "10000000-0000-4000-8000-000000000001"
	const turn = "10000000-0000-4000-8000-000000000002"
	const delivery = "10000000-0000-4000-8000-000000000003"
	const command = "10000000-0000-4000-8000-000000000004"
	env := ActionEnvelope{Namespace: hello.Namespace, RuntimeInstance: hello.RuntimeInstance, Epoch: grant.Epoch, RetryWindowID: grant.RetryWindowID, CommandID: "10000000-0000-4000-8000-000000000005", Action: json.RawMessage(`{"op":"admitSession","sessionId":"` + session + `","adapter":"fake","launch":null,"requested":{"options":null}}`)}
	if receipt, err := client.Execute(ctx, env); err != nil || !strings.Contains(string(receipt.Disposition), `"state":"terminal"`) {
		t.Fatalf("admit: %s %v", receipt.Disposition, err)
	}
	action, err := SteerAction(delivery, turn, "continue")
	if err != nil {
		t.Fatal(err)
	}
	env.Session = &SessionRef{SessionID: session, Generation: 1}
	env.Action = action
	env.CommandID = "10000000-0000-4000-8000-000000000006"
	if receipt, err := client.Execute(ctx, env); err != nil || !strings.Contains(string(receipt.Disposition), `"state":"rejected"`) {
		t.Fatalf("no-turn steer: %s %v", receipt.Disposition, err)
	}
	event, _ := json.Marshal(map[string]any{"sessionId": session, "event": map[string]any{"kind": "turnStarted", "turnId": turn, "deliveryId": delivery}})
	if _, err = fmt.Fprintln(stdin, string(event)); err != nil {
		t.Fatal(err)
	}
	if reply, err := bufio.NewReader(stdout).ReadString('\n'); err != nil || strings.TrimSpace(reply) != `{"accepted":true}` {
		t.Fatalf("fixture event: %q %v", reply, err)
	}
	env.CommandID = command
	first, err := client.Execute(ctx, env)
	if err != nil || !strings.Contains(string(first.Disposition), `"state":"providerAccepted"`) {
		t.Fatalf("steer: %s %v", first.Disposition, err)
	}
	grant, err = client.AcquireControl(ctx, CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	env.Epoch, env.RetryWindowID = grant.Epoch, grant.RetryWindowID
	again, err := client.Execute(ctx, env)
	if err != nil || again.CommandID != first.CommandID || string(again.Disposition) != string(first.Disposition) {
		t.Fatalf("replay: %s %v", again.Disposition, err)
	}
	env.Action, err = SteerAction(delivery, turn, "different")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = client.Execute(ctx, env); err == nil {
		t.Fatal("command identity accepted different input")
	}
	t.Run("compatibility_fence", func(t *testing.T) {
		const ownerID = "10000000-0000-4000-8000-000000000090"
		if !client.SupportsCapability(AgentSteerFenceCapability) {
			t.Skip("fixture host predates compatibility fencing")
		}
		compatible := CurrentHello()
		compatible.Capabilities = []string{AgentSteerFenceCapability}
		owner, e := client.AcquireControl(ctx, compatible)
		if e != nil {
			t.Fatal(e)
		}
		if e = client.SetCompatibilityFence(ctx, owner.Epoch, true, ownerID, 0); e != nil {
			t.Fatal(e)
		}
		controller, emergency, readErr := readHostCredentials(root, "go-steer-fixture")
		if readErr != nil || controller != identity.Controller || emergency == "" {
			t.Fatalf("guarded host identity: %v", readErr)
		}
		if revision, e := client.AdvanceCompatibilityFence(ctx, owner.Epoch, ownerID, 0); e != nil || revision != 1 {
			t.Fatalf("advance fence: %d %v", revision, e)
		}
		old, _, e := DialController(ctx, root, identity.Controller, CurrentHello())
		if e != nil {
			t.Fatal(e)
		}
		defer old.Close()
		_, e = old.AcquireControl(ctx, CurrentHello())
		var host *HostError
		if !errors.As(e, &host) || host.Code != "incompatible" {
			t.Fatalf("legacy controller acquired guarded host: %v", e)
		}
		replacement, e := old.AcquireControl(ctx, compatible)
		if e != nil {
			t.Fatal(e)
		}
		if e = client.SetCompatibilityFence(ctx, owner.Epoch, false, ownerID, 1); !errors.As(e, &host) || host.Code != "staleEpoch" {
			t.Fatalf("stale controller released fence: %v", e)
		}
		if e = old.SetCompatibilityFence(ctx, replacement.Epoch, false, "10000000-0000-4000-8000-000000000091", 1); !errors.As(e, &host) || host.Code != "incompatible" {
			t.Fatalf("foreign owner released fence: %v", e)
		}
		if e = old.SetCompatibilityFence(ctx, replacement.Epoch, false, ownerID, 0); !errors.As(e, &host) || host.Code != "incompatible" {
			t.Fatalf("stale revision released fence: %v", e)
		}
		if e = old.SetCompatibilityFence(ctx, replacement.Epoch, false, ownerID, 1); e != nil {
			t.Fatal(e)
		}
		if _, e = client.AcquireControl(ctx, CurrentHello()); e != nil {
			t.Fatalf("released host rejected legacy controller: %v", e)
		}
	})
}

func TestAgentSteerNegotiationFallsBackForOlderHosts(t *testing.T) {
	for _, caps := range [][]string{nil, {AgentSteerFenceCapability}, {"agent-steer-ready-v1"}, {AgentSteerCapability}} {
		if hello := AgentPromptHello(Hello{Capabilities: caps}); len(hello.Capabilities) != 0 {
			t.Fatalf("legacy host %v received steering requirements", caps)
		}
	}
	host := Hello{Capabilities: []string{AgentSteerFenceCapability, "agent-steer-ready-v1"}}
	owner := &SharedController{hello: AgentPromptHello(host)}
	service := &Client{capabilities: []string{AgentSteerCapability, AgentSteerFenceCapability}}
	if !owner.AgentSteering(service) {
		t.Fatal("negotiated service cannot steer")
	}
	owner.hello = AgentSteerGuardedHello()
	if owner.AgentSteering(service) {
		t.Fatal("legacy controller enabled steering from service advertisement")
	}
}
