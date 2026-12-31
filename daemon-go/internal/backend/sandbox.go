package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

func (b *FixtureProviderProbeBackend) shuruBinary() (string, error) {
	if path, ok := os.LookupEnv("GODDARD_SHURU_BIN"); ok {
		return path, nil
	}
	if exe, err := os.Executable(); err == nil {
		bundled := filepath.Join(filepath.Dir(exe), "..", "Resources", "shuru")
		if info, err := os.Stat(bundled); err == nil && info.Mode().IsRegular() {
			return bundled, nil
		}
	}
	if path, ok := b.Config.Environment.FindExecutable("shuru"); ok {
		return path, nil
	}
	if home, err := os.UserHomeDir(); err == nil {
		local := filepath.Join(home, ".local", "bin", "shuru")
		if info, err := os.Stat(local); err == nil && info.Mode().IsRegular() {
			return local, nil
		}
	}
	return "", errors.New("the shuru binary is not installed — sandboxed tasks need it (https://shuru.run)")
}

// Serialize setup so simultaneous sign-ins cannot both build a missing image.
var sandboxSetup = make(chan struct{}, 1)

func shuruCommand(ctx context.Context, binary string, args ...string) *exec.Cmd {
	cmd := exec.CommandContext(ctx, binary, args...)
	prepareProjectCommand(cmd)
	cmd.WaitDelay = time.Second
	return cmd
}

func ensureSandboxGuest(ctx context.Context, binary string, guest providers.SandboxGuest) error {
	select {
	case sandboxSetup <- struct{}{}:
		defer func() { <-sandboxSetup }()
	case <-ctx.Done():
		return ctx.Err()
	}
	if err := subprocess.Run(ctx, shuruCommand(ctx, binary, "init"), "shuru:init"); err != nil {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		var exit *exec.ExitError
		if errors.As(err, &exit) {
			return errors.New("the sandbox OS image is not downloaded and `shuru init` failed")
		}
		return fmt.Errorf("could not run `shuru init`: %w", err)
	}
	listing, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	cmd := shuruCommand(listing, binary, "checkpoint", "list")
	out := helperOutput{limit: 1 << 20}
	cmd.Stdout = &out
	if err := subprocess.Run(listing, cmd, "shuru:checkpoint"); err != nil {
		if listing.Err() != nil {
			return fmt.Errorf("could not list shuru checkpoints: %w", listing.Err())
		}
		var exit *exec.ExitError
		if errors.As(err, &exit) {
			return errors.New("`shuru checkpoint list` failed")
		}
		return fmt.Errorf("could not list shuru checkpoints: %w", err)
	}
	if out.overflow {
		return errors.New("could not list shuru checkpoints: output too large")
	}
	for _, line := range strings.Split(out.buf.String(), "\n")[1:] {
		if fields := strings.Fields(line); len(fields) > 0 && fields[0] == guest.Checkpoint {
			return nil
		}
	}
	err := subprocess.Run(ctx, shuruCommand(ctx, binary, "checkpoint", "create", guest.Checkpoint, "--allow-net", "--", "sh", "-c", guest.Install), "shuru:checkpoint")
	if err != nil {
		if ctx.Err() != nil {
			return ctx.Err()
		}
		var exit *exec.ExitError
		if errors.As(err, &exit) {
			return fmt.Errorf("sandbox checkpoint %s failed to build — the toolchain could not be installed", guest.Checkpoint)
		}
		return fmt.Errorf("could not build sandbox checkpoint %s: %w", guest.Checkpoint, err)
	}
	return nil
}

func (b *FixtureProviderProbeBackend) sandboxSignIn(ctx context.Context, provider string) (json.RawMessage, error) {
	guest, err := providers.SandboxGuestFor(provider)
	if err != nil {
		return nil, err
	}
	binary, err := b.shuruBinary()
	if err != nil {
		return nil, err
	}
	if err = ensureSandboxGuest(ctx, binary, guest); err != nil {
		return nil, err
	}
	home := providers.SandboxHome(b.DataDir, provider)
	if err = os.MkdirAll(home, 0700); err != nil {
		return nil, fmt.Errorf("could not create the sandbox home directory %s: %w", home, err)
	}
	args := []string{"run", "--from", guest.Checkpoint, "--allow-host-writes", "--mount", home + ":/root:rw", "--allow-net"}
	for _, host := range guest.Hosts {
		args = append(args, "--allow-host", host)
	}
	args = append(args, "--", "env", "HOME=/root", "USER=root", "SHELL=/bin/sh", "TERM=xterm-256color", "TMPDIR=/tmp", "NO_OPEN_BROWSER=1",
		"PATH=/usr/local/sbin:/usr/local/bin:/opt/mise/shims:/usr/bin:/sbin:/bin",
		"MISE_DATA_DIR=/opt/mise", "MISE_CONFIG_DIR=/opt/mise-config", "MISE_GLOBAL_CONFIG_FILE=/opt/mise-config/config.toml", guest.Binary)
	args = append(args, guest.Login...)
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "sandboxSignIn", "program": binary, "args": args, "cwd": filepath.Dir(home)}})
}
