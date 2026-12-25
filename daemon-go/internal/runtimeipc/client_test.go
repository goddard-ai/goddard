//go:build darwin || linux

package runtimeipc

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

type lostCommandReply struct{ *Client }

func (c lostCommandReply) Execute(ctx context.Context, envelope ActionEnvelope) (CommandReceipt, error) {
	if _, err := c.Client.Execute(ctx, envelope); err != nil {
		return CommandReceipt{}, err
	}
	return CommandReceipt{}, io.ErrUnexpectedEOF
}

func TestFrameBoundariesAndTornFrames(t *testing.T) {
	var buffer bytes.Buffer
	if err := writeFrame(&buffer, map[string]any{"op": "status"}); err != nil {
		t.Fatal(err)
	}
	payload, err := readFrame(&buffer)
	if err != nil || string(payload) != `{"op":"status"}` {
		t.Fatalf("frame %s %v", payload, err)
	}
	if _, err = readFrame(bytes.NewReader([]byte{0, 0})); !errors.Is(err, io.ErrUnexpectedEOF) {
		t.Fatalf("torn prefix: %v", err)
	}
	var prefix [4]byte
	binary.BigEndian.PutUint32(prefix[:], MaxFrameBytes+1)
	if _, err = readFrame(bytes.NewReader(prefix[:])); err == nil {
		t.Fatal("accepted oversized frame")
	}
	if err = writeFrame(io.Discard, strings.Repeat("x", MaxFrameBytes)); err == nil {
		t.Fatal("sent oversized frame")
	}
}

func TestPendingRequestSetRejectsMalformedSnapshots(t *testing.T) {
	const session = "10000000-0000-4000-8000-000000000001"
	const instance = "10000000-0000-4000-8000-000000000002"
	for _, tc := range []struct{ name, body string }{
		{"missing high water", `"session":{"sessionId":"` + session + `","generation":1},"openTurns":[],"requests":[]`},
		{"missing generation", `"session":{"sessionId":"` + session + `"},"highWater":0,"openTurns":[],"requests":[]`},
		{"missing requests", `"session":{"sessionId":"` + session + `","generation":1},"highWater":0,"openTurns":[]`},
		{"duplicate requests", `"session":{"sessionId":"` + session + `","generation":1},"highWater":0,"openTurns":[],"requests":[{"requestId":"a","answer":{"state":"pending"}},{"requestId":"a","answer":{"state":"pending"}}]`},
		{"duplicate turns", `"session":{"sessionId":"` + session + `","generation":1},"highWater":0,"openTurns":["` + session + `","` + session + `"],"requests":[]`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			dir, err := os.MkdirTemp("/tmp", "goddard-snapshot-test-")
			if err != nil {
				t.Fatal(err)
			}
			defer os.RemoveAll(dir)
			addr := &net.UnixAddr{Name: filepath.Join(dir, "socket"), Net: "unix"}
			listener, err := net.ListenUnix("unix", addr)
			if err != nil {
				t.Fatal(err)
			}
			defer listener.Close()
			done := make(chan error, 1)
			go func() {
				conn, err := listener.AcceptUnix()
				if err != nil {
					done <- err
					return
				}
				defer conn.Close()
				if _, err := readFrame(conn); err != nil {
					done <- err
					return
				}
				done <- writeFrame(conn, json.RawMessage(`{"response":"pendingRequestSet","snapshot":{"runtimeInstance":"`+instance+`","status":{"state":"live"},`+tc.body+`}}`))
			}()
			conn, err := net.DialUnix("unix", nil, addr)
			if err != nil {
				t.Fatal(err)
			}
			client := &Client{conn: conn, capabilities: []string{"pending-request-set-v1"}}
			defer client.Close()
			if _, err := client.PendingRequestSet(context.Background(), 1, SessionRef{SessionID: session, Generation: 1}); err == nil {
				t.Fatal("malformed snapshot accepted")
			}
			if err := <-done; err != nil {
				t.Fatal(err)
			}
		})
	}
}

func TestPendingRequestSetWorkingTurnsRequireCapabilityAndValidSubset(t *testing.T) {
	const session = "10000000-0000-4000-8000-000000000001"
	const instance = "10000000-0000-4000-8000-000000000002"
	const other = "10000000-0000-4000-8000-000000000003"
	for _, tc := range []struct {
		name, field                string
		advertised, valid, present bool
	}{
		{"legacy missing", "", false, true, false},
		{"legacy unadvertised field", `,"workingTurns":["` + session + `"]`, false, true, false},
		{"advertised missing", "", true, false, false},
		{"advertised null", `,"workingTurns":null`, true, false, false},
		{"not open", `,"workingTurns":["` + other + `"]`, true, false, false},
		{"duplicate", `,"workingTurns":["` + session + `","` + session + `"]`, true, false, false},
		{"valid", `,"workingTurns":["` + session + `"]`, true, true, true},
		{"valid empty", `,"workingTurns":[]`, true, true, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			dir, err := os.MkdirTemp("/tmp", "goddard-working-test-")
			if err != nil {
				t.Fatal(err)
			}
			defer os.RemoveAll(dir)
			addr := &net.UnixAddr{Name: filepath.Join(dir, "socket"), Net: "unix"}
			listener, err := net.ListenUnix("unix", addr)
			if err != nil {
				t.Fatal(err)
			}
			defer listener.Close()
			done := make(chan error, 1)
			go func() {
				conn, err := listener.AcceptUnix()
				if err != nil {
					done <- err
					return
				}
				defer conn.Close()
				if _, err = readFrame(conn); err != nil {
					done <- err
					return
				}
				done <- writeFrame(conn, json.RawMessage(`{"response":"pendingRequestSet","snapshot":{"runtimeInstance":"`+instance+`","status":{"state":"live"},"session":{"sessionId":"`+session+`","generation":1},"highWater":1,"openTurns":["`+session+`"],"requests":[]`+tc.field+`}}`))
			}()
			conn, err := net.DialUnix("unix", nil, addr)
			if err != nil {
				t.Fatal(err)
			}
			caps := []string{"pending-request-set-v1"}
			if tc.advertised {
				caps = append(caps, "pending-request-working-turns-v1")
			}
			client := &Client{conn: conn, capabilities: caps}
			defer client.Close()
			result, err := client.PendingRequestSet(context.Background(), 1, SessionRef{SessionID: session, Generation: 1})
			if (err == nil) != tc.valid || (result.WorkingTurns != nil) != tc.present {
				t.Fatalf("result=%+v err=%v", result, err)
			}
			if err := <-done; err != nil {
				t.Fatal(err)
			}
		})
	}
}

func TestPendingRequestSetRequiresHostCapability(t *testing.T) {
	client := &Client{}
	_, err := client.PendingRequestSet(context.Background(), 1, SessionRef{SessionID: "10000000-0000-4000-8000-000000000001", Generation: 1})
	if err == nil || client.closed {
		t.Fatalf("unsupported host did not fail locally: %v", err)
	}
}

func TestHelloRequiresRecoveryAndIdentity(t *testing.T) {
	for _, tc := range []struct {
		name string
		body string
		want bool
	}{
		{"fresh", `{"hello":{"protocol":1,"namespace":"n","runtimeInstance":"id","recovery":{"state":"fresh"}}}`, true},
		{"interrupted", `{"hello":{"protocol":1,"namespace":"n","runtimeInstance":"id","recovery":{"state":"interrupted","sessions":0}}}`, true},
		{"missing protocol", `{"hello":{"namespace":"n","runtimeInstance":"id","recovery":{"state":"fresh"}}}`, false},
		{"missing recovery", `{"hello":{"protocol":1,"namespace":"n","runtimeInstance":"id"}}`, false},
		{"missing session count", `{"hello":{"protocol":1,"namespace":"n","runtimeInstance":"id","recovery":{"state":"interrupted"}}}`, false},
		{"unknown recovery", `{"hello":{"protocol":1,"namespace":"n","runtimeInstance":"id","recovery":{"state":"unknown"}}}`, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := validHello(json.RawMessage(tc.body)); got != tc.want {
				t.Fatalf("validHello = %v, want %v", got, tc.want)
			}
		})
	}
}

func TestSessionGrantFormattingDoesNotExposeToken(t *testing.T) {
	grant := SessionGrant{Token: "synthetic-secret"}
	for _, format := range []string{"%v", "%+v", "%#v"} {
		if strings.Contains(fmt.Sprintf(format, grant), grant.Token) {
			t.Fatal("formatted grant exposed its token")
		}
	}
}

func TestIngressDescriptorRejectsUnsafeEvidence(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "private")
	path := filepath.Join(dir, "ingress.json")
	descriptor := ingressDescriptor{Version: 1, Root: "/private/runtime", TaskID: "10000000-0000-4000-8000-000000000001", Grant: SessionGrant{GrantID: "10000000-0000-4000-8000-000000000002", SessionID: "10000000-0000-4000-8000-000000000003", Generation: 1, Token: "synthetic", ExpiresAtMS: 1}}
	if err := writeAgentDescriptor(path, descriptor); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(path, 0644); err != nil {
		t.Fatal(err)
	}
	if _, err := readAgentDescriptor(path); err == nil {
		t.Fatal("public descriptor accepted")
	}
	if err := os.Chmod(path, 0600); err != nil {
		t.Fatal(err)
	}
	raw, err := json.Marshal(descriptor)
	if err != nil {
		t.Fatal(err)
	}
	raw = bytes.Replace(raw, []byte(`"version":1`), []byte(`"version":1,"version":1`), 1)
	if err := os.WriteFile(path, raw, 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := readAgentDescriptor(path); err == nil {
		t.Fatal("duplicate descriptor field accepted")
	}
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(dir, "missing"), path); err != nil {
		t.Fatal(err)
	}
	if _, err := readAgentDescriptor(path); err == nil {
		t.Fatal("descriptor symlink accepted")
	}
}

func TestIssueGrantRejectsMalformedAndForeignResponses(t *testing.T) {
	const sessionID = "10000000-0000-4000-8000-000000000001"
	for _, tc := range []struct{ name, response string }{
		{"missing token", `{"response":"grant","grant":{"grantId":"10000000-0000-4000-8000-000000000002","sessionId":"10000000-0000-4000-8000-000000000001","generation":1,"expiresAtMs":42}}`},
		{"wrong session", `{"response":"grant","grant":{"grantId":"10000000-0000-4000-8000-000000000002","sessionId":"10000000-0000-4000-8000-000000000003","generation":1,"token":"synthetic","expiresAtMs":42}}`},
		{"wrong generation", `{"response":"grant","grant":{"grantId":"10000000-0000-4000-8000-000000000002","sessionId":"10000000-0000-4000-8000-000000000001","generation":2,"token":"synthetic","expiresAtMs":42}}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			dir, err := os.MkdirTemp("/tmp", "goddard-grant-test-")
			if err != nil {
				t.Fatal(err)
			}
			defer os.RemoveAll(dir)
			addr := &net.UnixAddr{Name: filepath.Join(dir, "socket"), Net: "unix"}
			listener, err := net.ListenUnix("unix", addr)
			if err != nil {
				t.Fatal(err)
			}
			defer listener.Close()
			done := make(chan error, 1)
			go func() {
				conn, err := listener.AcceptUnix()
				if err != nil {
					done <- err
					return
				}
				defer conn.Close()
				if _, err := readFrame(conn); err != nil {
					done <- err
					return
				}
				done <- writeFrame(conn, json.RawMessage(tc.response))
			}()
			conn, err := net.DialUnix("unix", nil, addr)
			if err != nil {
				t.Fatal(err)
			}
			client := &Client{conn: conn}
			defer client.Close()
			if _, err := client.IssueGrant(context.Background(), 1, SessionRef{SessionID: sessionID, Generation: 1}, 1000); err == nil {
				t.Fatal("invalid grant accepted")
			}
			if !client.closed {
				t.Fatal("invalid response did not close the connection")
			}
			if err := <-done; err != nil {
				t.Fatal(err)
			}
		})
	}
}

func TestServiceDrainRejectsIncompleteForwardedRequest(t *testing.T) {
	dir, err := os.MkdirTemp("/tmp", "goddard-service-test-")
	if err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(dir)
	addr := &net.UnixAddr{Name: filepath.Join(dir, "socket"), Net: "unix"}
	listener, err := net.ListenUnix("unix", addr)
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	done := make(chan error, 1)
	go func() {
		conn, err := listener.AcceptUnix()
		if err != nil {
			done <- err
			return
		}
		defer conn.Close()
		if _, err := readFrame(conn); err != nil {
			done <- err
			return
		}
		done <- writeFrame(conn, json.RawMessage(`{"response":"forwarded","requests":[{"requestId":"10000000-0000-4000-8000-000000000001","session":{"sessionId":"10000000-0000-4000-8000-000000000002","generation":1},"grantId":"10000000-0000-4000-8000-000000000003","class":"cli","deadlineMs":42}]}`))
	}()
	conn, err := net.DialUnix("unix", nil, addr)
	if err != nil {
		t.Fatal(err)
	}
	client := &Client{conn: conn}
	defer client.Close()
	if _, err := client.ServiceDrain(context.Background(), 1, 0); err == nil || !client.closed {
		t.Fatal("incomplete forwarded request accepted")
	}
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}

func TestServiceIngressInspectRejectsUnboundEvidence(t *testing.T) {
	const id = "10000000-0000-4000-8000-000000000001"
	const session = "10000000-0000-4000-8000-000000000002"
	const grant = "10000000-0000-4000-8000-000000000003"
	for _, tc := range []struct{ name, body string }{
		{"missing record", `{"unused":null}`},
		{"wrong session", `{"record":{"requestId":"` + id + `","session":{"sessionId":"` + grant + `","generation":1},"grantId":"` + grant + `","class":"cli","subject":{},"deadlineMs":3,"forwarded":true,"disposition":{"state":"forwarded"}}}`},
		{"missing forwarded", `{"record":{"requestId":"` + id + `","session":{"sessionId":"` + session + `","generation":1},"grantId":"` + grant + `","class":"cli","subject":{},"deadlineMs":3,"disposition":{"state":"forwarded"}}}`},
		{"missing result", `{"record":{"requestId":"` + id + `","session":{"sessionId":"` + session + `","generation":1},"grantId":"` + grant + `","class":"cli","subject":{},"deadlineMs":3,"forwarded":true,"disposition":{"state":"completed"}}}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			dir, err := os.MkdirTemp("/tmp", "goddard-inspect-test-")
			if err != nil {
				t.Fatal(err)
			}
			defer os.RemoveAll(dir)
			addr := &net.UnixAddr{Name: filepath.Join(dir, "socket"), Net: "unix"}
			listener, err := net.ListenUnix("unix", addr)
			if err != nil {
				t.Fatal(err)
			}
			defer listener.Close()
			done := make(chan error, 1)
			go func() {
				conn, err := listener.AcceptUnix()
				if err != nil {
					done <- err
					return
				}
				defer conn.Close()
				if _, err = readFrame(conn); err != nil {
					done <- err
					return
				}
				done <- writeFrame(conn, json.RawMessage(`{"response":"serviceIngress",`+tc.body[1:]))
			}()
			conn, err := net.DialUnix("unix", nil, addr)
			if err != nil {
				t.Fatal(err)
			}
			client := &Client{conn: conn, capabilities: []string{"service-ingress-inspect-v1"}}
			defer client.Close()
			if _, err := client.ServiceIngressInspect(context.Background(), 1, SessionRef{SessionID: session, Generation: 1}, id); err == nil || !client.closed {
				t.Fatal("unbound ingress evidence accepted")
			}
			if err := <-done; err != nil {
				t.Fatal(err)
			}
		})
	}
}

func TestEndpointRequiresPrivateOwnedFiles(t *testing.T) {
	root := filepath.Join(t.TempDir(), "private")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	record := filepath.Join(root, "endpoint.json")
	endpoint := `{"namespace":"fixture","instance":"00000000-0000-4000-8000-000000000001","socket":"/tmp/fixture.sock","pid":1}`
	if err := os.WriteFile(record, []byte(endpoint), 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := ReadEndpoint(root); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(record, 0644); err != nil {
		t.Fatal(err)
	}
	if _, err := ReadEndpoint(root); err == nil {
		t.Fatal("accepted public endpoint")
	}
	if err := os.Remove(record); err != nil {
		t.Fatal(err)
	}
	target := filepath.Join(root, "target")
	if err := os.WriteFile(target, []byte(endpoint), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(target, record); err != nil {
		t.Fatal(err)
	}
	if _, err := ReadEndpoint(root); err == nil {
		t.Fatal("accepted endpoint symlink")
	}
}

func TestControllerAgainstRustRuntimeFixture(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "private")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--root", root, "--namespace", "go-ipc-fixture", "--enable-fake-adapter")
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	type ownedSocket struct {
		path string
		info os.FileInfo
	}
	var sockets []ownedSocket
	defer func() {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
		for _, socket := range sockets {
			if current, err := os.Lstat(socket.path); err == nil && current.Mode()&os.ModeSocket != 0 && os.SameFile(socket.info, current) {
				_ = os.Remove(socket.path)
			}
		}
	}()
	deadline := time.Now().Add(15 * time.Second)
	for {
		if endpoint, err := ReadEndpoint(root); err == nil {
			paths := []string{endpoint.Socket}
			if endpoint.EmergencySocket != nil {
				paths = append(paths, *endpoint.EmergencySocket)
			}
			for _, path := range paths {
				if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
					sockets = append(sockets, ownedSocket{path, info})
				}
			}
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("runtime fixture did not publish its endpoint")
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
	if err = json.Unmarshal(raw, &identity); err != nil || identity.Controller == "" {
		t.Fatal("invalid runtime fixture identity")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	if _, _, err = DialController(ctx, root, "wrong-credential", CurrentHello()); err == nil {
		t.Fatal("accepted wrong credential")
	} else {
		var host *HostError
		if !errors.As(err, &host) || host.Code != "unauthorized" {
			t.Fatalf("wrong credential error: %v", err)
		}
	}
	required := CurrentHello()
	required.Capabilities = []string{"reconfigure"}
	capabilityClient, _, err := DialController(ctx, root, identity.Controller, required)
	if err != nil {
		t.Fatalf("required supported capability: %v", err)
	}
	_ = capabilityClient.Close()
	required.Capabilities = []string{"nonexistent-fixture-capability"}
	if unexpected, _, err := DialController(ctx, root, identity.Controller, required); err == nil {
		_ = unexpected.Close()
		t.Fatal("Rust host accepted an unavailable capability")
	}
	first, hello, err := DialController(ctx, root, identity.Controller, CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	defer first.Close()
	if hello.Namespace != "go-ipc-fixture" || hello.Protocol != ProtocolVersion {
		t.Fatalf("invalid hello: %+v", hello)
	}
	grant, err := first.AcquireControl(ctx, CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	inventory, err := first.Reconcile(ctx, grant.Epoch)
	if err != nil || !json.Valid(inventory) {
		t.Fatalf("reconcile: %v", err)
	}
	const sessionID = "10000000-0000-4000-8000-000000000001"
	envelope := ActionEnvelope{
		Namespace: hello.Namespace, RuntimeInstance: hello.RuntimeInstance,
		Epoch: grant.Epoch, RetryWindowID: grant.RetryWindowID,
		CommandID: "10000000-0000-4000-8000-000000000002",
		Action:    json.RawMessage(`{"op":"admitSession","sessionId":"` + sessionID + `","adapter":"fake","launch":null,"requested":{"options":null}}`),
	}
	admission, err := first.Execute(ctx, envelope)
	if err != nil || !strings.Contains(string(admission.Disposition), `"state":"terminal"`) {
		t.Fatalf("admission: %s %v", admission.Disposition, err)
	}
	envelope.CommandID = "10000000-0000-4000-8000-000000000003"
	envelope.Session = &SessionRef{SessionID: sessionID, Generation: 1}
	wrongGeneration := SessionRef{SessionID: sessionID, Generation: 2}
	snapshotSupported := false
	for _, capability := range hello.Capabilities {
		if capability == "pending-request-set-v1" {
			snapshotSupported = true
			snapshot, snapshotErr := first.PendingRequestSet(ctx, grant.Epoch, *envelope.Session)
			if snapshotErr != nil || snapshot.RuntimeInstance != hello.RuntimeInstance || snapshot.Session != *envelope.Session || snapshot.Status != "live" || len(snapshot.Requests) != 0 {
				t.Fatalf("pending request set: %+v %v", snapshot, snapshotErr)
			}
			if _, snapshotErr = first.PendingRequestSet(ctx, grant.Epoch, wrongGeneration); snapshotErr == nil {
				t.Fatal("pending request set accepted a foreign generation")
			}
		}
	}
	if os.Getenv("GODDARD_REQUIRE_PENDING_SET") != "" && !snapshotSupported {
		t.Fatal("runtime fixture did not advertise pending request snapshots")
	}
	anchorEndpoint, err := ReadEndpoint(root)
	if err != nil {
		t.Fatal(err)
	}
	anchor, err := VerifyResourceAnchor(ctx, first, grant.Epoch, hello.RuntimeInstance, *envelope.Session, anchorEndpoint.PID)
	if err != nil || anchor.PID != anchorEndpoint.PID {
		t.Fatalf("valid resource anchor: %v", err)
	}
	if _, err = VerifyResourceAnchor(ctx, first, grant.Epoch, hello.RuntimeInstance, wrongGeneration, anchorEndpoint.PID); err == nil {
		t.Fatal("wrong-generation resource anchor accepted")
	}
	if _, err = VerifyResourceAnchor(ctx, first, grant.Epoch, "10000000-0000-4000-8000-000000000099", *envelope.Session, anchorEndpoint.PID); err == nil {
		t.Fatal("foreign-instance resource anchor accepted")
	}
	if _, err := first.IssueGrant(ctx, grant.Epoch, wrongGeneration, 60_000); err == nil {
		t.Fatal("grant issued to the wrong generation")
	} else {
		var host *HostError
		if !errors.As(err, &host) || host.Code != "generationMismatch" {
			t.Fatalf("wrong generation grant: %v", err)
		}
	}
	scoped, err := first.IssueGrant(ctx, grant.Epoch, *envelope.Session, 60_000)
	if err != nil || scoped.SessionID != sessionID || scoped.Generation != 1 || scoped.Token == "" || scoped.ExpiresAtMS == 0 {
		t.Fatal("session-scoped grant was not issued")
	}
	helper := filepath.Join(t.TempDir(), "agent")
	if err = os.WriteFile(helper, []byte("synthetic helper"), 0500); err != nil {
		t.Fatal(err)
	}
	prepared, err := PrepareAgentIngress(root, filepath.Join(t.TempDir(), "agent"), helper, sessionID, "", "")
	if err != nil {
		t.Fatal(err)
	}
	if prepared.Env["GODDARD_TASK_ID"] != sessionID || prepared.Env["GODDARD_RUNTIME_INGRESS"] != prepared.Descriptor {
		t.Fatal("invalid agent launch environment")
	}
	info, err := os.Stat(filepath.Join(prepared.HelperDir, "goddard-agent"))
	if err != nil || info.Mode().Perm() != 0500 {
		t.Fatal("helper was not pinned privately")
	}
	reservation := []string{"10000000-0000-4000-8000-000000000022"}
	if err = ProvisionAgentIngress(ctx, first, grant.Epoch, root, sessionID, *envelope.Session, prepared, reservation, false); err == nil {
		t.Fatal("provision accepted unverified reservation ownership")
	}
	if _, err = os.Lstat(prepared.Descriptor); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("rejected reservation provisioning wrote a descriptor")
	}
	if err = ProvisionAgentIngress(ctx, first, grant.Epoch, root, sessionID, *envelope.Session, prepared, nil, false); err != nil {
		t.Fatalf("provision: %v", err)
	}
	original, err := readAgentDescriptor(prepared.Descriptor)
	if err != nil {
		t.Fatal(err)
	}
	evidence, err := AgentEvidence(root, sessionID, *envelope.Session, prepared)
	if err != nil {
		t.Fatal(err)
	}
	if err = RetireAgentIngress(ctx, first, grant.Epoch, root, sessionID, prepared, evidence); err == nil {
		t.Fatal("live agent lease was retired")
	}
	if _, err = os.Stat(prepared.Descriptor); err != nil {
		t.Fatal("live agent descriptor was removed")
	}
	info, err = os.Stat(prepared.Descriptor)
	if err != nil || info.Mode().Perm() != 0600 {
		t.Fatal("descriptor was not private")
	}
	if err = ProvisionAgentIngress(ctx, first, grant.Epoch, root, sessionID, *envelope.Session, prepared, nil, true); err != nil {
		t.Fatalf("restore: %v", err)
	}
	restored, err := readAgentDescriptor(prepared.Descriptor)
	if err != nil || restored.Grant != original.Grant {
		t.Fatal("reattachment changed the grant")
	}
	leaseID, err := agentIngressClaimID(*envelope.Session)
	if err != nil {
		t.Fatal(err)
	}
	detail, err := json.Marshal(map[string]any{"grantId": original.Grant.GrantID, "reservations": []string{"10000000-0000-4000-8000-000000000022"}})
	if err != nil {
		t.Fatal(err)
	}
	lease := ResourceClaim{ClaimID: leaseID, Session: *envelope.Session, Resources: []string{"agent-ingress", "cli-helper"}, Detail: detail}
	if err = first.RegisterClaim(ctx, grant.Epoch, lease); err != nil {
		t.Fatal(err)
	}
	if err = ProvisionAgentIngress(ctx, first, grant.Epoch, root, sessionID, *envelope.Session, prepared, reservation, true); err == nil {
		t.Fatal("reattachment accepted unverified reservation ownership")
	}
	if err = ProvisionAgentIngress(ctx, first, grant.Epoch, root, sessionID, *envelope.Session, prepared, nil, true); err == nil {
		t.Fatal("reattachment discarded existing reservation evidence")
	}
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err = broker.Operate(sessionID, "", resourcebroker.Operation{Action: "acquire", ID: reservation[0], Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "claim handoff", HolderPID: uint32(os.Getpid()), WaitSeconds: 60}); err != nil {
		t.Fatal(err)
	}
	wrongDescriptor := original
	wrongDescriptor.Grant = scoped
	if err = writeAgentDescriptor(prepared.Descriptor, wrongDescriptor); err != nil {
		t.Fatal(err)
	}
	if _, err = ProvisionReconciledAgentIngress(ctx, first, grant.Epoch, root, sessionID, *envelope.Session, prepared, broker, true); err == nil {
		t.Fatal("substituted grant authorized broker handoff")
	}
	before, err := broker.Operate(sessionID, "", resourcebroker.Operation{Action: "lease_status", ID: reservation[0]})
	if err != nil || len(before.Reservations) != 1 || before.Reservations[0].OwnerPID != nil {
		t.Fatal("rejected grant changed broker ownership")
	}
	if err = writeAgentDescriptor(prepared.Descriptor, original); err != nil {
		t.Fatal(err)
	}
	endpointPath := filepath.Join(root, "endpoint.json")
	originalEndpoint, err := os.ReadFile(endpointPath)
	if err != nil {
		t.Fatal(err)
	}
	var altered Endpoint
	if err = json.Unmarshal(originalEndpoint, &altered); err != nil {
		t.Fatal(err)
	}
	if altered.PID == uint32(os.Getpid()) {
		t.Fatal("fixture host unexpectedly shares test process")
	}
	altered.PID = uint32(os.Getpid())
	fakeEndpoint, err := json.Marshal(altered)
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(endpointPath, fakeEndpoint, 0600); err != nil {
		t.Fatal(err)
	}
	_, tamperErr := ProvisionReconciledAgentIngress(ctx, first, grant.Epoch, root, sessionID, *envelope.Session, prepared, broker, true)
	if err = os.WriteFile(endpointPath, originalEndpoint, 0600); err != nil {
		t.Fatal(err)
	}
	if tamperErr == nil || !strings.Contains(tamperErr.Error(), "does not match connected peer") {
		t.Fatalf("mismatched runtime process accepted: %v", tamperErr)
	}
	before, err = broker.Operate(sessionID, "", resourcebroker.Operation{Action: "lease_status", ID: reservation[0]})
	if err != nil || len(before.Reservations) != 1 || before.Reservations[0].OwnerPID != nil {
		t.Fatal("mismatched process changed broker ownership")
	}
	anchored, err := ProvisionReconciledAgentIngress(ctx, first, grant.Epoch, root, sessionID, *envelope.Session, prepared, broker, true)
	if err != nil || len(anchored) != 1 || anchored[0] != reservation[0] {
		t.Fatalf("verified agent claim restoration: %v %v", anchored, err)
	}
	qualified, err := WithReconciledAgentReservations(evidence, anchored)
	if err != nil || !MatchesAgentReservations(qualified, anchored) || MatchesAgentReservations(evidence, anchored) {
		t.Fatal("grant evidence did not bind the reservation")
	}
	verifiedInventory, err := first.Reconcile(ctx, grant.Epoch)
	var verifiedClaims struct {
		Sessions []struct {
			Claims []ResourceClaim `json:"claims"`
		} `json:"sessions"`
	}
	if err != nil || json.Unmarshal(verifiedInventory, &verifiedClaims) != nil || len(verifiedClaims.Sessions) != 1 || len(verifiedClaims.Sessions[0].Claims) != 1 {
		t.Fatalf("missing reconciled host claim: %v", err)
	}
	var claimDetail struct {
		Reservations []string `json:"reservations"`
	}
	if json.Unmarshal(verifiedClaims.Sessions[0].Claims[0].Detail, &claimDetail) != nil || !MatchesAgentReservations(qualified, claimDetail.Reservations) {
		t.Fatal("host claim does not match reconciled evidence")
	}
	endpoint, err := ReadEndpoint(root)
	if err != nil {
		t.Fatal(err)
	}
	status, err := broker.Operate(sessionID, "", resourcebroker.Operation{Action: "lease_status", ID: reservation[0]})
	if err != nil || len(status.Reservations) != 1 || status.Reservations[0].OwnerPID == nil || *status.Reservations[0].OwnerPID != endpoint.PID {
		t.Fatal("claim was not anchored on the runtime host")
	}
	if err = broker.CancelPrepared(sessionID, reservation[0]); err != nil {
		t.Fatal(err)
	}
	anchored, err = ProvisionReconciledAgentIngress(ctx, first, grant.Epoch, root, sessionID, *envelope.Session, prepared, broker, true)
	if err != nil || len(anchored) != 0 {
		t.Fatalf("retired claim was not refreshed: %v %v", anchored, err)
	}
	detail, err = json.Marshal(map[string]any{"grantId": original.Grant.GrantID, "reservations": []string{}})
	if err != nil {
		t.Fatal(err)
	}
	lease.Detail = detail
	if err = first.RegisterClaim(ctx, grant.Epoch, lease); err != nil {
		t.Fatal(err)
	}
	substituted := original
	substituted.Grant = scoped
	if err = writeAgentDescriptor(prepared.Descriptor, substituted); err != nil {
		t.Fatal(err)
	}
	if err = ProvisionAgentIngress(ctx, first, grant.Epoch, root, sessionID, *envelope.Session, prepared, nil, true); err == nil {
		t.Fatal("substituted grant was accepted")
	}
	if err = writeAgentDescriptor(prepared.Descriptor, original); err != nil {
		t.Fatal(err)
	}
	claimKey, err := agentIngressClaimID(*envelope.Session)
	if err != nil || claimKey != "63601a27-07a8-5551-9dfd-64cd2df91503" {
		t.Fatal("incompatible agent claim identity")
	}
	if err = first.ReleaseClaim(ctx, grant.Epoch, claimKey); err != nil {
		t.Fatal(err)
	}
	pinned := filepath.Join(prepared.HelperDir, "goddard-agent")
	if err = os.Chmod(pinned, 0700); err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(pinned, []byte("changed helper"), 0700); err != nil {
		t.Fatal(err)
	}
	if _, err = PrepareAgentIngress(root, filepath.Dir(prepared.Descriptor), helper, sessionID, "", ""); err == nil {
		t.Fatal("changed pinned helper accepted")
	}
	const claimID = "10000000-0000-4000-8000-000000000020"
	claim := ResourceClaim{ClaimID: claimID, Session: *envelope.Session, Resources: []string{"synthetic:1"}, Detail: json.RawMessage(`{"purpose":"fixture"}`)}
	if err := first.RegisterClaim(ctx, grant.Epoch, claim); err != nil {
		t.Fatalf("register claim: %v", err)
	}
	service, _, err := DialService(ctx, root, identity.Controller, grant.Epoch, CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	defer service.Close()
	endpoint, err = ReadEndpoint(root)
	if err != nil {
		t.Fatal(err)
	}
	conn, err := net.DialUnix("unix", nil, &net.UnixAddr{Name: endpoint.Socket, Net: "unix"})
	if err != nil {
		t.Fatal(err)
	}
	agent := &Client{conn: conn}
	defer agent.Close()
	if _, err = agent.call(ctx, map[string]any{"namespace": endpoint.Namespace, "auth": map[string]any{"role": "agent", "grant": scoped}}, "ok"); err != nil {
		t.Fatal(err)
	}
	const ingressID = "10000000-0000-4000-8000-000000000021"
	request := map[string]any{"requestId": ingressID, "class": "cli", "subject": map[string]any{"command": "fixture"}, "deadlineMs": uint64(time.Now().Add(time.Minute).UnixMilli())}
	if _, err = agent.call(ctx, map[string]any{"op": "ingress", "request": request}, "ingress"); err != nil {
		t.Fatal(err)
	}
	forwarded, err := service.ServiceDrain(ctx, grant.Epoch, 0)
	if err != nil || len(forwarded) != 1 || forwarded[0].RequestID != ingressID || forwarded[0].Session != *envelope.Session || forwarded[0].GrantID != scoped.GrantID || forwarded[0].Class != "cli" {
		t.Fatalf("forwarded request: %v", err)
	}
	inspected, err := service.ServiceIngressInspect(ctx, grant.Epoch, *envelope.Session, ingressID)
	if err != nil || inspected == nil || !inspected.Forwarded || inspected.Request.RequestID != ingressID || inspected.Request.GrantID != scoped.GrantID || inspected.GrantAuthorized == nil || !*inspected.GrantAuthorized || inspected.GrantExpiresAtMS == nil || *inspected.GrantExpiresAtMS != scoped.ExpiresAtMS || !strings.Contains(string(inspected.Disposition), `"state":"forwarded"`) {
		t.Fatalf("inspected request: %+v %v", inspected, err)
	}
	foreign := *envelope.Session
	foreign.SessionID = "10000000-0000-4000-8000-000000000099"
	if inspected, err := service.ServiceIngressInspect(ctx, grant.Epoch, foreign, ingressID); err != nil || inspected != nil {
		t.Fatalf("foreign inspection: %+v %v", inspected, err)
	}
	redelivered, err := service.ServiceDrain(ctx, grant.Epoch, 0)
	if err != nil || len(redelivered) != 1 || redelivered[0].RequestID != ingressID || redelivered[0].DeadlineMS != forwarded[0].DeadlineMS {
		t.Fatalf("forwarded request was not preserved for reconciliation: %v", err)
	}
	record, err := service.ServiceResult(ctx, grant.Epoch, ingressID, json.RawMessage(`{"outcome":"completed","result":{"ok":true}}`))
	if err != nil || !strings.Contains(string(record), `"state":"completed"`) {
		t.Fatalf("service result: %v", err)
	}
	recordedOutcome, err := service.ServiceResult(ctx, grant.Epoch, ingressID, json.RawMessage(`{"outcome":"failed","detail":"contradiction"}`))
	if err != nil || !bytes.Equal(recordedOutcome, record) {
		t.Fatalf("terminal outcome changed: %v", err)
	}
	if requests, err := service.ServiceDrain(ctx, grant.Epoch, 0); err != nil || len(requests) != 0 {
		t.Fatalf("resolved request drained again: %v", err)
	}
	missing, err := first.PendingRequest(ctx, grant.Epoch, *envelope.Session, "missing-request")
	if err != nil || missing != nil {
		t.Fatalf("unknown pending request: %+v %v", missing, err)
	}
	envelope.Action = json.RawMessage(`{"op":"submit","deliveryId":"10000000-0000-4000-8000-000000000004","turnId":"10000000-0000-4000-8000-000000000005","input":{"prompt":"work"}}`)
	submitted, err := ExecuteWithRecovery(ctx, lostCommandReply{first}, func(ctx context.Context) (CommandConnection, Hello, error) {
		return DialController(ctx, root, identity.Controller, CurrentHello())
	}, envelope)
	if err != nil || string(submitted.Disposition) != `{"state":"providerAccepted"}` {
		t.Fatalf("submit: %s %v", submitted.Disposition, err)
	}
	recorded, err := first.Command(ctx, envelope.CommandID)
	if err != nil || recorded == nil || string(recorded.Disposition) != string(submitted.Disposition) {
		t.Fatalf("command recovery: %+v %v", recorded, err)
	}
	repeated, err := first.Execute(ctx, envelope)
	if err != nil || string(repeated.Disposition) != string(submitted.Disposition) {
		t.Fatalf("same command: %s %v", repeated.Disposition, err)
	}
	unknown, err := first.Command(ctx, "10000000-0000-4000-8000-000000000099")
	if err != nil || unknown != nil {
		t.Fatalf("unknown command: %+v %v", unknown, err)
	}
	envelope.CommandID = "10000000-0000-4000-8000-000000000006"
	envelope.Action = json.RawMessage(`{"op":"stopSession"}`)
	if _, err := first.Execute(ctx, envelope); err != nil {
		t.Fatalf("stop: %v", err)
	}
	cursor := EventCursor{SessionID: sessionID, Generation: 1}
	page, err := first.Events(ctx, grant.Epoch, cursor, 0)
	if err != nil || len(page.Events) == 0 || page.HighWater == 0 {
		t.Fatalf("events: %+v %v", page, err)
	}
	var last struct {
		Sequence uint64 `json:"sequence"`
	}
	if json.Unmarshal(page.Events[len(page.Events)-1], &last) != nil || last.Sequence == 0 {
		t.Fatal("missing event sequence")
	}
	second, _, err := DialController(ctx, root, identity.Controller, CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	defer second.Close()
	replacement, err := second.AcquireControl(ctx, CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	if replacement.Epoch <= grant.Epoch {
		t.Fatal("control epoch did not advance")
	}
	if _, err = service.ServiceDrain(ctx, grant.Epoch, 0); err == nil {
		t.Fatal("stale service accepted")
	} else {
		var host *HostError
		if !errors.As(err, &host) || host.Code != "staleEpoch" {
			t.Fatalf("stale service: %v", err)
		}
	}
	if _, err = first.Reconcile(ctx, grant.Epoch); err == nil {
		t.Fatal("stale epoch accepted")
	} else {
		var host *HostError
		if !errors.As(err, &host) || host.Code != "staleEpoch" {
			t.Fatalf("stale epoch error: %v", err)
		}
	}
	if _, err = first.PendingRequest(ctx, grant.Epoch, *envelope.Session, "missing-request"); err == nil {
		t.Fatal("stale pending request read accepted")
	} else {
		var host *HostError
		if !errors.As(err, &host) || host.Code != "staleEpoch" {
			t.Fatalf("stale pending request error: %v", err)
		}
	}
	if _, err = first.IssueGrant(ctx, grant.Epoch, *envelope.Session, 60_000); err == nil {
		t.Fatal("stale controller issued a grant")
	} else {
		var host *HostError
		if !errors.As(err, &host) || host.Code != "staleEpoch" {
			t.Fatalf("stale grant: %v", err)
		}
	}
	if err = first.ReleaseClaim(ctx, grant.Epoch, claimID); err == nil {
		t.Fatal("stale controller released a claim")
	} else {
		var host *HostError
		if !errors.As(err, &host) || host.Code != "staleEpoch" {
			t.Fatalf("stale claim release: %v", err)
		}
	}
	inventory, err = second.Reconcile(ctx, replacement.Epoch)
	if err != nil {
		t.Fatal(err)
	}
	var claimInventory struct {
		Sessions []struct {
			Claims []ResourceClaim `json:"claims"`
		} `json:"sessions"`
	}
	if json.Unmarshal(inventory, &claimInventory) != nil || len(claimInventory.Sessions) != 1 || len(claimInventory.Sessions[0].Claims) != 1 || claimInventory.Sessions[0].Claims[0].ClaimID != claimID {
		t.Fatal("claim did not survive controller replacement")
	}
	if err = second.ReleaseClaim(ctx, replacement.Epoch, claimID); err != nil {
		t.Fatalf("release claim: %v", err)
	}
	inventory, err = second.Reconcile(ctx, replacement.Epoch)
	claimInventory = struct {
		Sessions []struct {
			Claims []ResourceClaim `json:"claims"`
		} `json:"sessions"`
	}{}
	if err != nil || json.Unmarshal(inventory, &claimInventory) != nil || len(claimInventory.Sessions) != 1 || len(claimInventory.Sessions[0].Claims) != 0 {
		t.Fatal("released claim remains in inventory")
	}
	replayed, err := second.Events(ctx, replacement.Epoch, cursor, 0)
	if err != nil || len(replayed.Events) != len(page.Events) || !bytes.Equal(replayed.Events[len(replayed.Events)-1], page.Events[len(page.Events)-1]) {
		t.Fatalf("replay before acknowledgement: %+v %v", replayed, err)
	}
	cursor.Applied = last.Sequence
	if err := second.Acknowledge(ctx, replacement.Epoch, cursor); err != nil {
		t.Fatalf("acknowledge: %v", err)
	}
	page, err = second.Events(ctx, replacement.Epoch, cursor, 0)
	if err != nil || len(page.Events) != 0 {
		t.Fatalf("replay after acknowledged cursor: %+v %v", page, err)
	}
	registry := &ControllerRegistry{}
	type leaseResult struct {
		owner *SharedController
		err   error
	}
	leases := make(chan leaseResult, 2)
	for range 2 {
		go func() {
			owner, err := registry.Get(ctx, root, identity.Controller, CurrentHello())
			leases <- leaseResult{owner, err}
		}()
	}
	firstLease, secondLease := <-leases, <-leases
	owner, shared := firstLease.owner, secondLease.owner
	if firstLease.err != nil || secondLease.err != nil || owner != shared || owner == nil {
		t.Fatalf("concurrent task controllers were not shared: %v %v", firstLease.err, secondLease.err)
	}
	// A task handle must not reserve a host socket for its entire lifetime.
	// More handles than the host's ordinary connection limit can issue
	// concurrent reads without one task's retirement affecting the others.
	const taskCount = 12
	tasks := make([]*Client, taskCount)
	taskResults := make(chan error, taskCount)
	for i := range tasks {
		tasks[i] = owner.TaskStream()
		defer tasks[i].Close()
		go func(task *Client) {
			_, err := task.Reconcile(ctx, owner.Grant().Epoch)
			taskResults <- err
		}(tasks[i])
	}
	for range tasks {
		if err := <-taskResults; err != nil {
			t.Fatalf("concurrent task reconciliation: %v", err)
		}
	}
	if err := tasks[0].Close(); err != nil {
		t.Fatal(err)
	}
	if _, err := tasks[0].Reconcile(ctx, owner.Grant().Epoch); err == nil {
		t.Fatal("closed task handle remained usable")
	}
	if _, err := tasks[1].Reconcile(ctx, owner.Grant().Epoch); err != nil {
		t.Fatalf("closing a task affected another task: %v", err)
	}
	for range cap(owner.taskStreams) {
		owner.taskStreams <- struct{}{}
	}
	waitCtx, stopWait := context.WithCancel(ctx)
	waitResult := make(chan error, 1)
	go func() {
		_, err := tasks[1].Reconcile(waitCtx, owner.Grant().Epoch)
		waitResult <- err
	}()
	stopWait()
	if err := <-waitResult; !errors.Is(err, context.Canceled) {
		t.Fatalf("canceled task waiting for capacity: %v", err)
	}
	for range cap(owner.taskStreams) {
		<-owner.taskStreams
	}
	if _, err := tasks[1].Reconcile(ctx, owner.Grant().Epoch); err != nil {
		t.Fatalf("capacity wait cancellation fenced an unused handle: %v", err)
	}
	if _, err := registry.Get(ctx, root, "wrong-credential", CurrentHello()); err == nil {
		t.Fatal("registry accepted a different credential")
	}
	for _, item := range []struct{ session, command string }{
		{"10000000-0000-4000-8000-000000000010", "10000000-0000-4000-8000-000000000011"},
		{"10000000-0000-4000-8000-000000000012", "10000000-0000-4000-8000-000000000013"},
	} {
		action := json.RawMessage(`{"op":"admitSession","sessionId":"` + item.session + `","adapter":"fake","launch":null,"requested":{"options":null}}`)
		receipt, err := shared.Execute(ctx, item.command, nil, action)
		if err != nil || !strings.Contains(string(receipt.Disposition), `"state":"terminal"`) {
			t.Fatalf("shared controller admission: %s %v", receipt.Disposition, err)
		}
	}
	retirementSession := SessionRef{SessionID: "10000000-0000-4000-8000-000000000010", Generation: 1}
	retirementHelper := filepath.Join(t.TempDir(), "agent")
	if err = os.WriteFile(retirementHelper, []byte("retirement helper"), 0500); err != nil {
		t.Fatal(err)
	}
	retirementPrepared, err := PrepareAgentIngress(root, filepath.Join(t.TempDir(), "agent"), retirementHelper, retirementSession.SessionID, "", "")
	if err != nil {
		t.Fatal(err)
	}
	retirementStatus, err := broker.Operate(retirementSession.SessionID, "", resourcebroker.Operation{Action: "acquire", Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "retirement", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || retirementStatus.RequestID == nil {
		t.Fatalf("retirement reservation: %+v %v", retirementStatus, err)
	}
	retirementStream, err := shared.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer retirementStream.Close()
	retirementIDs, err := ProvisionReconciledAgentIngress(ctx, retirementStream, shared.Grant().Epoch, root, retirementSession.SessionID, retirementSession, retirementPrepared, broker, false)
	if err != nil || len(retirementIDs) != 1 || retirementIDs[0] != *retirementStatus.RequestID {
		t.Fatalf("retirement provisioning: %v %v", retirementIDs, err)
	}
	retirementEvidence, err := AgentEvidence(root, retirementSession.SessionID, retirementSession, retirementPrepared)
	if err != nil {
		t.Fatal(err)
	}
	retirementEvidence, err = WithReconciledAgentReservations(retirementEvidence, retirementIDs)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = shared.Execute(ctx, "10000000-0000-4000-8000-000000000016", &retirementSession, json.RawMessage(`{"op":"stopSession"}`)); err != nil {
		t.Fatal(err)
	}
	wrongEvidence := retirementEvidence
	wrongEvidence.ReservationCount = 0
	wrongEvidence.ReservationFingerprint = [32]byte{}
	if err = RetireAgentIngress(ctx, retirementStream, shared.Grant().Epoch, root, retirementSession.SessionID, retirementPrepared, wrongEvidence); err == nil {
		t.Fatal("retirement accepted mismatched reservation evidence")
	}
	if _, err = os.Stat(retirementPrepared.Descriptor); err != nil {
		t.Fatal("rejected retirement removed descriptor")
	}
	if err = RetireAgentIngress(ctx, retirementStream, shared.Grant().Epoch, root, retirementSession.SessionID, retirementPrepared, retirementEvidence); err != nil {
		t.Fatalf("anchored retirement: %v", err)
	}
	if err = broker.CancelPrepared(retirementSession.SessionID, retirementIDs[0]); err != nil {
		t.Fatal(err)
	}
	stream, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = stream.Reconcile(ctx, owner.Grant().Epoch); err != nil {
		t.Fatalf("shared reader lost authority: %v", err)
	}
	_ = stream.Close()
	if _, err = second.AcquireControl(ctx, CurrentHello()); err != nil {
		t.Fatal(err)
	}
	_, err = shared.Execute(ctx, "10000000-0000-4000-8000-000000000014", nil, json.RawMessage(`{"op":"admitSession","sessionId":"10000000-0000-4000-8000-000000000015","adapter":"fake","launch":null,"requested":{"options":null}}`))
	var fenced *HostError
	if !errors.As(err, &fenced) || fenced.Code != "staleEpoch" {
		t.Fatalf("replaced controller was not fenced: %v", err)
	}
	if _, err = owner.OpenStream(ctx); err == nil {
		t.Fatal("fenced controller opened a new stream")
	}
}

func TestDialControllerRequiresAdvertisedCapabilities(t *testing.T) {
	for _, tc := range []struct {
		name         string
		capabilities []string
		want         bool
	}{
		{"missing", []string{"reconfigure"}, false},
		{"present", []string{"reconfigure", "future-operation"}, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			root, err := os.MkdirTemp("/tmp", "goddard-hello-")
			if err != nil {
				t.Fatal(err)
			}
			defer os.RemoveAll(root)
			socket := filepath.Join(root, "s")
			listener, err := net.Listen("unix", socket)
			if err != nil {
				t.Fatal(err)
			}
			defer listener.Close()
			instance := "00000000-0000-4000-8000-000000000001"
			record, _ := json.Marshal(Endpoint{Namespace: "fixture", Instance: instance, Socket: socket, PID: uint32(os.Getpid())})
			if err = os.WriteFile(filepath.Join(root, "endpoint.json"), record, 0600); err != nil {
				t.Fatal(err)
			}
			done := make(chan error, 1)
			go func() {
				conn, err := listener.Accept()
				if err != nil {
					done <- err
					return
				}
				defer conn.Close()
				if _, err = readFrame(conn); err != nil {
					done <- err
					return
				}
				done <- writeFrame(conn, map[string]any{"response": "hello", "hello": map[string]any{"protocol": 1, "namespace": "fixture", "runtimeInstance": instance, "recovery": map[string]any{"state": "fresh"}, "capabilities": tc.capabilities}})
			}()
			hello := CurrentHello()
			hello.Capabilities = []string{"future-operation"}
			client, _, err := DialController(context.Background(), root, "synthetic", hello)
			if client != nil {
				client.Close()
			}
			if (err == nil) != tc.want {
				t.Fatalf("dial error %v, expected success %v", err, tc.want)
			}
			if err = <-done; err != nil {
				t.Fatal(err)
			}
		})
	}
}

func TestServiceIngressInspectRequiresAdvertisedGrantEvidence(t *testing.T) {
	dir, err := os.MkdirTemp("/tmp", "goddard-grant-inspect-")
	if err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(dir)
	addr := &net.UnixAddr{Name: filepath.Join(dir, "socket"), Net: "unix"}
	listener, err := net.ListenUnix("unix", addr)
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	done := make(chan error, 1)
	go func() {
		conn, err := listener.AcceptUnix()
		if err != nil {
			done <- err
			return
		}
		defer conn.Close()
		if _, err = readFrame(conn); err != nil {
			done <- err
			return
		}
		done <- writeFrame(conn, json.RawMessage(`{"response":"serviceIngress","record":null}`))
	}()
	conn, err := net.DialUnix("unix", nil, addr)
	if err != nil {
		t.Fatal(err)
	}
	client := &Client{conn: conn, capabilities: []string{"service-ingress-inspect-v1", "service-ingress-grant-v1"}}
	defer client.Close()
	session := SessionRef{SessionID: "10000000-0000-4000-8000-000000000001", Generation: 1}
	if _, err := client.ServiceIngressInspect(context.Background(), 1, session, "10000000-0000-4000-8000-000000000002"); err == nil || !client.closed {
		t.Fatal("missing advertised grant evidence accepted")
	}
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}
