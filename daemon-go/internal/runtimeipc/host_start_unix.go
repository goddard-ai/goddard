//go:build darwin || linux

package runtimeipc

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"sync"
	"syscall"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// HostStart identifies a verified host and its controller credential. Spawned
// is the launcher process, which may exit after starting a separate host. The
// host itself is not owned by the daemon's lifetime and must survive shutdown.
type HostStart struct {
	Root       string
	Controller string
	Endpoint   Endpoint
	Spawned    *os.Process
}

var hostStartMu sync.Mutex

// EnsureHost uses the emergency route to probe without acquiring a controller
// epoch. If no host answers, it starts one and waits for authenticated
// readiness. An error can still return Spawned: a timed-out launcher may have
// started a live host, and terminating it without reconciliation would destroy
// provider state.
func EnsureHost(ctx context.Context, root, namespace, binary string, providers HostExecutables) (HostStart, error) {
	var result HostStart
	if root == "" || namespace == "" {
		return result, errors.New("runtime root and namespace are required")
	}
	hostStartMu.Lock()
	defer hostStartMu.Unlock()
	if err := ctx.Err(); err != nil {
		return result, err
	}
	if err := os.MkdirAll(root, 0700); err != nil {
		return result, err
	}
	info, err := os.Lstat(root)
	if err != nil {
		return result, err
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || !info.IsDir() || int(stat.Uid) != os.Geteuid() || info.Mode().Perm()&0077 != 0 {
		return result, errors.New("invalid runtime namespace ownership")
	}
	root, err = filepath.EvalSymlinks(root)
	if err != nil {
		return result, err
	}
	root, err = filepath.Abs(root)
	if err != nil {
		return result, err
	}
	result.Root = root
	probe := func() bool {
		endpoint, e := ReadEndpoint(root)
		if e != nil || endpoint.Namespace != namespace {
			return false
		}
		controller, emergency, e := readHostCredentials(root, namespace)
		if e != nil {
			return false
		}
		probeCtx, cancel := context.WithTimeout(ctx, 500*time.Millisecond)
		defer cancel()
		if e = probeEmergency(probeCtx, endpoint, emergency); e != nil {
			return false
		}
		result.Endpoint, result.Controller = endpoint, controller
		return true
	}
	if probe() {
		return result, nil
	}
	if err := ctx.Err(); err != nil {
		return result, err
	}
	if binary == "" {
		binary = os.Getenv("WAKU_RUNTIME_HOST_BIN")
		if binary == "" {
			executable, e := os.Executable()
			if e != nil {
				return result, e
			}
			binary = filepath.Join(filepath.Dir(executable), "waku-runtime-host")
		}
	}
	file, err := os.Stat(binary)
	if err != nil || !file.Mode().IsRegular() {
		return result, errors.New("no live runtime host answers and no host binary is available")
	}
	cmd := exec.Command(binary, "--root", root, "--namespace", namespace)
	cmd.Stderr = os.Stderr
	cmd.Env = os.Environ()
	for key, path := range map[string]string{
		"WAKU_RUNTIME_ANTIGRAVITY_BINARY": providers.Antigravity,
		"WAKU_RUNTIME_AMP_BINARY":         providers.Amp,
		"WAKU_RUNTIME_PI_BINARY":          providers.Pi,
		"WAKU_RUNTIME_OHMYPI_BINARY":      providers.OhMyPi,
		"WAKU_RUNTIME_MUSE_BINARY":        providers.Muse,
		"WAKU_RUNTIME_OPENCODE_BINARY":    providers.OpenCode,
		"WAKU_RUNTIME_DEEPSEEK_BINARY":    providers.DeepSeek,
		"WAKU_RUNTIME_COPILOT_BINARY":     providers.Copilot,
		"WAKU_RUNTIME_CLAUDE_BINARY":      providers.Claude,
		"WAKU_RUNTIME_GO_BRIDGE":          providers.Bridge,
		"WAKU_RUNTIME_GROK_BINARY":        providers.Grok,
		"WAKU_RUNTIME_CURSOR_BINARY":      providers.Cursor,
		"WAKU_RUNTIME_DEVIN_BINARY":       providers.Devin,
		"WAKU_RUNTIME_GOOSE_BINARY":       providers.Goose,
		"WAKU_RUNTIME_DROID_BINARY":       providers.Droid,
		"WAKU_RUNTIME_FX_BINARY":          providers.Fx,
		"WAKU_RUNTIME_KIMI_BINARY":        providers.Kimi,
	} {
		if _, explicit := os.LookupEnv(key); !explicit && path != "" {
			cmd.Env = append(cmd.Env, key+"="+path)
		}
	}
	if err = cmd.Start(); err != nil {
		return result, fmt.Errorf("could not start runtime host: %w", err)
	}
	result.Spawned = cmd.Process
	exited := make(chan error, 1)
	go func() { exited <- cmd.Wait() }()
	timeout := time.NewTimer(15 * time.Second)
	defer timeout.Stop()
	ticker := time.NewTicker(20 * time.Millisecond)
	defer ticker.Stop()
	for {
		if probe() {
			return result, nil
		}
		select {
		case <-ctx.Done():
			return result, ctx.Err()
		case <-timeout.C:
			return result, errors.New("runtime host did not publish an authenticated endpoint")
		case <-exited:
			// Another daemon may have won the host singleton race but not
			// published its endpoint yet. Keep waiting without respawning.
			exited = nil
		case <-ticker.C:
		}
	}
}

func readHostCredentials(root, namespace string) (string, string, error) {
	fd, err := syscall.Open(filepath.Join(root, "identity.json"), syscall.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_CLOEXEC, 0)
	if err != nil {
		return "", "", err
	}
	file := os.NewFile(uintptr(fd), "runtime identity")
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return "", "", err
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || !info.Mode().IsRegular() || int(stat.Uid) != os.Geteuid() || info.Mode().Perm()&0077 != 0 || info.Size() > 16*1024 {
		return "", "", errors.New("invalid runtime identity ownership")
	}
	data, err := io.ReadAll(io.LimitReader(file, 16*1024+1))
	if err != nil || len(data) > 16*1024 {
		return "", "", errors.New("invalid runtime identity")
	}
	var identity struct {
		Namespace  json.RawMessage `json:"namespace"`
		Controller string          `json:"controller"`
		Emergency  string          `json:"emergency"`
	}
	if json.Unmarshal(data, &identity) != nil || !matchesIdentityNamespace(identity.Namespace, namespace) || identity.Controller == "" || identity.Emergency == "" {
		return "", "", errors.New("invalid runtime identity")
	}
	return identity.Controller, identity.Emergency, nil
}

// Older hosts require a string namespace. A steering fence or a retained
// steering or goal record requires a reader that recognizes this version.
func matchesIdentityNamespace(raw json.RawMessage, want string) bool {
	if want == "" {
		return false
	}
	var name string
	if json.Unmarshal(raw, &name) == nil {
		return name == want
	}
	var guarded map[string]string
	return json.Unmarshal(raw, &guarded) == nil && len(guarded) == 1 && (guarded["steerGuardV1"] == want || guarded["goalGuardV1"] == want || guarded["userSteerGuardV1"] == want)
}

func probeEmergency(ctx context.Context, endpoint Endpoint, credential string) error {
	socket := endpoint.Socket
	if endpoint.EmergencySocket != nil {
		socket = *endpoint.EmergencySocket
	}
	var dialer net.Dialer
	raw, err := dialer.DialContext(ctx, "unix", socket)
	if err != nil {
		return err
	}
	conn, ok := raw.(*net.UnixConn)
	if !ok {
		_ = raw.Close()
		return errors.New("invalid runtime socket")
	}
	client := &Client{conn: conn}
	defer client.Close()
	same, err := sameUser(conn)
	if err != nil {
		return err
	}
	if !same {
		return errors.New("runtime socket peer is not the current user")
	}
	response, err := client.call(ctx, map[string]any{"namespace": endpoint.Namespace, "auth": map[string]any{"role": "emergency", "credential": credential}}, "status")
	if err != nil {
		return err
	}
	var status struct {
		Status struct {
			RuntimeInstance string `json:"runtimeInstance"`
		} `json:"status"`
	}
	if json.Unmarshal(response, &status) != nil {
		return errors.New("invalid runtime status")
	}
	instance, err := wireuuid.Normalize(status.Status.RuntimeInstance)
	if err != nil || instance != endpoint.Instance {
		return errors.New("runtime endpoint identity mismatch")
	}
	return nil
}
