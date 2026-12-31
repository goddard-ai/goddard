package backend

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

const automationPrecheckOutputLimit = 4096

type precheckOutputTail struct{ data []byte }

func (t *precheckOutputTail) Write(p []byte) (int, error) {
	count := len(p)
	if len(p) >= automationPrecheckOutputLimit {
		t.data = append(t.data[:0], p[len(p)-automationPrecheckOutputLimit:]...)
		return count, nil
	}
	if overflow := len(t.data) + len(p) - automationPrecheckOutputLimit; overflow > 0 {
		t.data = append(t.data[:0], t.data[overflow:]...)
	}
	t.data = append(t.data, p...)
	return count, nil
}

func runAutomationPrecheck(ctx context.Context, input storage.AutomationPrecheck) storage.AutomationPrecheckResult {
	if strings.TrimSpace(input.Command) == "" {
		return storage.AutomationPrecheckResult{Detail: "precheck command is empty"}
	}
	seconds := uint64(60)
	if input.TimeoutSeconds != nil {
		seconds = max(1, *input.TimeoutSeconds)
	}
	const maxSeconds = uint64((1<<63 - 1) / time.Second)
	timeout := time.Duration(min(maxSeconds, seconds)) * time.Second
	deadline, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	cmd := exec.CommandContext(deadline, "/bin/sh", "-c", input.Command)
	cmd.Dir = "/"
	cmd.Env = []string{}
	for _, pair := range os.Environ() {
		name, _, _ := strings.Cut(pair, "=")
		if name == "HOME" || name == "PATH" || name == "LANG" || name == "TMPDIR" || strings.HasPrefix(name, "LC_") {
			cmd.Env = append(cmd.Env, pair)
		}
	}
	var tail precheckOutputTail
	cmd.Stdout, cmd.Stderr = &tail, &tail
	prepareProjectCommand(cmd)
	cmd.Cancel = func() error {
		killProjectCommand(cmd)
		return cmd.Process.Kill()
	}
	cmd.WaitDelay = time.Second
	err := subprocess.Run(deadline, cmd, "sh:-c")
	if ctx.Err() != nil {
		return storage.AutomationPrecheckResult{Detail: "precheck was canceled"}
	}
	if errors.Is(deadline.Err(), context.DeadlineExceeded) {
		return storage.AutomationPrecheckResult{Detail: fmt.Sprintf("precheck timed out after %ds", seconds)}
	}
	if err == nil {
		exit := 0
		return storage.AutomationPrecheckResult{Passed: true, ExitCode: &exit}
	}
	if exit := cmd.ProcessState.ExitCode(); exit >= 0 {
		return storage.AutomationPrecheckResult{ExitCode: &exit, Detail: strings.TrimSpace(string(tail.data))}
	}
	if cmd.ProcessState == nil {
		return storage.AutomationPrecheckResult{Detail: "precheck could not start"}
	}
	return storage.AutomationPrecheckResult{Detail: "precheck terminated before returning an exit code"}
}
