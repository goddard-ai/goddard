//go:build darwin || linux

package runtimeipc

import (
	"context"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestEnsureHostStartsAndReusesRustRuntime(t *testing.T) {
	binary := os.Getenv("GODDARD_RUNTIME_FIXTURE_BINARY")
	if binary == "" {
		t.Skip("set GODDARD_RUNTIME_FIXTURE_BINARY to the Rust runtime fixture")
	}
	root := filepath.Join(t.TempDir(), "nested", "runtime")
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	started, err := EnsureHost(ctx, root, "goddard", binary)
	if started.Spawned != nil {
		t.Cleanup(func() { _ = started.Spawned.Kill() })
	}
	if err != nil {
		t.Fatal(err)
	}
	if started.Spawned == nil || started.Controller == "" || started.Endpoint.PID != uint32(started.Spawned.Pid) {
		t.Fatal("host startup did not return the spawned host")
	}
	type socket struct {
		path string
		info os.FileInfo
	}
	var sockets []socket
	paths := []string{started.Endpoint.Socket}
	if started.Endpoint.EmergencySocket != nil {
		paths = append(paths, *started.Endpoint.EmergencySocket)
	}
	for _, path := range paths {
		if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSocket != 0 {
			sockets = append(sockets, socket{path, info})
		}
	}
	t.Cleanup(func() {
		_ = started.Spawned.Kill()
		for _, s := range sockets {
			if info, err := os.Lstat(s.path); err == nil && os.SameFile(s.info, info) && info.Mode()&os.ModeSocket != 0 {
				_ = os.Remove(s.path)
			}
		}
	})
	registry := &ControllerRegistry{}
	owner, err := registry.Get(ctx, root, started.Controller, CurrentHello())
	if err != nil {
		t.Fatal(err)
	}
	reused, err := EnsureHost(ctx, root, "goddard", "/nonexistent/runtime-host")
	if err != nil || reused.Spawned != nil || reused.Endpoint.Instance != started.Endpoint.Instance {
		t.Fatalf("host reuse: %+v %v", reused.Endpoint, err)
	}
	stream, err := owner.OpenStream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Close()
	if _, err := stream.Reconcile(ctx, owner.Grant().Epoch); err != nil {
		t.Fatalf("readiness probe changed control epoch: %v", err)
	}
}

func TestEnsureHostRejectsUnsafeNamespace(t *testing.T) {
	root := filepath.Join(t.TempDir(), "public")
	if err := os.Mkdir(root, 0755); err != nil {
		t.Fatal(err)
	}
	result, err := EnsureHost(context.Background(), root, "goddard", "/nonexistent/runtime-host")
	if err == nil || result.Spawned != nil {
		t.Fatalf("unsafe root accepted: %v", err)
	}
}

func TestHostCredentialsRequirePrivateRegularFile(t *testing.T) {
	root := t.TempDir()
	identity := filepath.Join(root, "identity.json")
	data := []byte(`{"namespace":"goddard","controller":"controller-secret","emergency":"emergency-secret"}`)
	if err := os.WriteFile(identity, data, 0600); err != nil {
		t.Fatal(err)
	}
	if _, _, err := readHostCredentials(root, "goddard"); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(identity, 0644); err != nil {
		t.Fatal(err)
	}
	if _, _, err := readHostCredentials(root, "goddard"); err == nil {
		t.Fatal("public credentials accepted")
	}
	if err := os.Rename(identity, filepath.Join(root, "actual")); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink("actual", identity); err != nil {
		t.Fatal(err)
	}
	if _, _, err := readHostCredentials(root, "goddard"); err == nil {
		t.Fatal("symlinked credentials accepted")
	}
}
