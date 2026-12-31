package backend

import (
	"context"
	"errors"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

const providerVersionOutputLimit = 16 << 10

// Bound probes independently from interactive workspace commands. Admission
// and execution share the same deadline.
var providerVersionSlots = make(chan struct{}, 4)

type providerVersionPrefix struct{ data []byte }

func (w *providerVersionPrefix) Write(p []byte) (int, error) {
	n := len(p)
	if available := providerVersionOutputLimit - len(w.data); available > 0 {
		w.data = append(w.data, p[:min(len(p), available)]...)
	}
	return n, nil
}

func providerVersionSupported() bool { return runtime.GOOS == "darwin" || runtime.GOOS == "linux" }

// probeProviderVersion returns nil for a missing, timed-out or unparseable
// probe. Like the Rust daemon, nonzero exits may still carry a valid version.
func probeProviderVersion(parent context.Context, binary string, searchPath *string, shellEnv []string) *string {
	ctx, cancel := context.WithTimeout(parent, 10*time.Second)
	defer cancel()
	select {
	case providerVersionSlots <- struct{}{}:
		defer func() { <-providerVersionSlots }()
	case <-ctx.Done():
		return nil
	}
	cmd := exec.CommandContext(ctx, binary, "--version")
	if searchPath != nil || len(shellEnv) != 0 {
		cmd.Env = append(os.Environ(), shellEnv...)
		if searchPath != nil {
			cmd.Env = append(cmd.Env, "PATH="+*searchPath)
		}
	}
	cmd.WaitDelay = 10 * time.Second
	var stdout, stderr providerVersionPrefix
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	prepareProjectCommand(cmd)
	err := subprocess.Run(ctx, cmd, "provider:--version")
	if cmd.Process != nil {
		// Reap descendants that inherited the probe's process group, even if
		// the CLI itself exited before them.
		killProjectCommand(cmd)
	}
	if ctx.Err() != nil || errors.Is(err, exec.ErrWaitDelay) {
		return nil
	}
	var exit *exec.ExitError
	if err != nil && !errors.As(err, &exit) {
		return nil
	}
	output := strings.ToValidUTF8(string(stdout.data), "\uFFFD") + "\n" + strings.ToValidUTF8(string(stderr.data), "\uFFFD")
	return parseProviderVersion(output)
}

// parseProviderVersion mirrors parse_cli_version: only the first nonempty
// line is considered, and token trimming is deliberately ASCII-specific.
func parseProviderVersion(output string) *string {
	for _, line := range strings.Split(output, "\n") {
		if strings.TrimSpace(line) == "" {
			continue
		}
		for _, token := range strings.Fields(line) {
			token = strings.TrimLeft(token, "v")
			token = strings.TrimFunc(token, func(r rune) bool {
				return !(r >= '0' && r <= '9' || r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r == '.' || r == '-')
			})
			parts := strings.Split(token, ".")
			if len(parts) < 2 || len(parts[0]) == 0 || len(parts[1]) == 0 || parts[1][0] < '0' || parts[1][0] > '9' {
				continue
			}
			valid := true
			for _, r := range parts[0] {
				if r < '0' || r > '9' {
					valid = false
					break
				}
			}
			if valid {
				return &token
			}
		}
		return nil
	}
	return nil
}
