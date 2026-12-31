package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"os"
	"os/exec"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

// Serialize transient catalog hosts. Live sessions own dedicated hosts in
// their supervised provider processes.
var deepSeekCatalogOwner = make(chan struct{}, 1)

const deepSeekGuardian = `
parent=$$
child=
watcher=
cleanup() {
  trap - EXIT HUP INT TERM
  if [ -n "$watcher" ]; then kill -TERM "$watcher" 2>/dev/null || true; fi
  if [ -n "$child" ]; then kill -TERM "$child" 2>/dev/null || true; wait "$child" 2>/dev/null || true; fi
}
trap cleanup EXIT HUP INT TERM
"$@" </dev/null &
child=$!
( while kill -0 "$child" 2>/dev/null; do sleep 1; done; kill -TERM "$parent" 2>/dev/null || true ) &
watcher=$!
while IFS= read -r _; do :; done
`

// discoverDeepSeekCatalog owns the temporary host until both independent RPCs
// finish. A nil presets slice means the roster RPC failed; an empty non-nil
// slice means it succeeded with no selectable presets.
func discoverDeepSeekCatalog(parent context.Context, binary string, searchPath *string, shellEnv []string) ([]providers.Model, []providers.AgentPreset) {
	var models []providers.Model
	var presets []providers.AgentPreset
	env := append(os.Environ(), shellEnv...)
	if searchPath != nil {
		env = append(env, "PATH="+*searchPath)
	}
	_ = withDeepSeekHost(parent, binary, env, func(rpc deepSeekRPC) error {
		modelRaw, modelsOK := rpc("llm.models", map[string]any{})
		presetRaw, presetsOK := rpc("agentPreset.list", map[string]any{})

		if modelsOK {
			models = providers.ParseDeepSeekModels(modelRaw)
		}
		if presetsOK {
			presets = providers.ParseDeepSeekPresets(presetRaw)
			if presets == nil {
				presets = []providers.AgentPreset{}
			}
		}

		return nil
	})
	return models, presets
}

type deepSeekRPC func(string, map[string]any) (json.RawMessage, bool)

func withDeepSeekHost(parent context.Context, binary string, env []string, run func(deepSeekRPC) error) error {
	select {
	case deepSeekCatalogOwner <- struct{}{}:
		defer func() { <-deepSeekCatalogOwner }()
	case <-parent.Done():
		return parent.Err()
	}
	ctx, cancel := context.WithCancel(parent)
	defer cancel()
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return ctx.Err()
	}
	// Probe directly because this host already holds a catalog slot.
	helpCtx, stopHelp := context.WithTimeout(ctx, 10*time.Second)
	help := exec.CommandContext(helpCtx, binary, "web", "--help")
	help.WaitDelay = 2 * time.Second
	help.Env = env
	var helpOut catalogOutput
	helpOut.cancel = stopHelp
	help.Stdout = &helpOut
	help.Stderr = io.Discard
	prepareProjectCommand(help)
	_ = subprocess.Run(helpCtx, help, "deepseek:web")
	if help.Process != nil {
		killProjectCommand(help)
	}
	stopHelp()
	if ctx.Err() != nil {
		return ctx.Err()
	}
	args := []string{"-c", deepSeekGuardian, "goddard-dsh-guardian", binary, "web", "--host", "127.0.0.1", "--port", "0"}
	if strings.Contains(string(helpOut.data), "--no-open") {
		args = append(args, "--no-open")
	}
	cwd, err := os.MkdirTemp("", "goddard-deepseek-catalog-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(cwd)
	releasePermit, permitErr := subprocess.Acquire(ctx, "deepseek:web")
	if permitErr != nil {
		return permitErr
	}
	defer releasePermit()
	cmd := exec.CommandContext(ctx, "/bin/sh", args...)
	cmd.Dir = cwd
	cmd.Env = env
	cmd.Stderr = io.Discard
	cmd.WaitDelay = 10 * time.Second
	prepareProjectCommand(cmd)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	if err := cmd.Start(); err != nil {
		return err
	}
	exited := make(chan struct{})
	go func() { _ = cmd.Wait(); close(exited) }()
	defer func() {
		_ = stdin.Close()
		timer := time.NewTimer(5 * time.Second)
		defer timer.Stop()
		select {
		case <-exited:
		case <-timer.C:
			killProjectCommand(cmd)
			<-exited
		}
	}()
	ready := make(chan string, 1)
	go func() {
		scanner := bufio.NewScanner(stdout)
		scanner.Buffer(make([]byte, 4096), 4*1024*1024)
		sent := false
		for scanner.Scan() {
			if !sent {
				if port := providers.DeepSeekPort(scanner.Text()); port != "" {
					ready <- port
					sent = true
				}
			}
		}
		if !sent {
			close(ready)
		}
	}()
	timer := time.NewTimer(20 * time.Second)
	defer timer.Stop()
	var port string
	select {
	case port = <-ready:
	case <-exited:
		return errors.New("DeepSeek host unavailable")
	case <-timer.C:
		return errors.New("DeepSeek host startup timed out")
	case <-ctx.Done():
		return ctx.Err()
	}
	if port == "" {
		return errors.New("DeepSeek host unavailable")
	}
	client := &http.Client{Transport: &http.Transport{Proxy: nil}, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	defer client.CloseIdleConnections()
	rpc := func(method string, payload map[string]any) (json.RawMessage, bool) {
		return providers.DeepSeekRPC(ctx, client, port, method, payload)
	}
	return run(rpc)
}
