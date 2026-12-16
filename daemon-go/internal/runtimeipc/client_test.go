//go:build darwin || linux

package runtimeipc

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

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
	if _, err = first.Reconcile(ctx, grant.Epoch); err == nil {
		t.Fatal("stale epoch accepted")
	} else {
		var host *HostError
		if !errors.As(err, &host) || host.Code != "staleEpoch" {
			t.Fatalf("stale epoch error: %v", err)
		}
	}
	if _, err = second.Reconcile(ctx, replacement.Epoch); err != nil {
		t.Fatal(err)
	}
}
