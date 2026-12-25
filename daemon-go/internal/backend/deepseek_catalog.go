package backend

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

// Rust serializes host starts and final teardown for each executable. Since Go
// does not yet host DeepSeek sessions, serialize all catalog hosts until the
// runtime and discovery can share one owner.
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

func deepSeekPort(line string) string {
	text, ok := strings.CutPrefix(strings.TrimSpace(line), "dsh web: ")
	if !ok {
		return ""
	}
	u, err := url.Parse(text)
	if err != nil || u.Scheme != "http" || u.Hostname() != "127.0.0.1" {
		return ""
	}
	port := u.Port()
	n, err := strconv.ParseUint(port, 10, 16)
	if err != nil || n == 0 {
		return ""
	}
	return port
}

// discoverDeepSeekCatalog owns the temporary host until both independent RPCs
// finish. A nil presets slice means the roster RPC failed; an empty non-nil
// slice means it succeeded with no selectable presets.
func discoverDeepSeekCatalog(parent context.Context, binary string, searchPath *string, shellEnv []string) ([]providers.Model, []providers.AgentPreset) {
	select {
	case deepSeekCatalogOwner <- struct{}{}:
		defer func() { <-deepSeekCatalogOwner }()
	case <-parent.Done():
		return nil, nil
	}
	ctx, cancel := context.WithCancel(parent)
	defer cancel()
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return nil, nil
	}
	// The help probe is outside the shared semaphore to avoid self-deadlock.
	helpCtx, stopHelp := context.WithTimeout(ctx, 10*time.Second)
	help := exec.CommandContext(helpCtx, binary, "web", "--help")
	help.WaitDelay = 2 * time.Second
	help.Env = append(os.Environ(), shellEnv...)
	if searchPath != nil {
		help.Env = append(help.Env, "PATH="+*searchPath)
	}
	var helpOut catalogOutput
	helpOut.cancel = stopHelp
	help.Stdout = &helpOut
	help.Stderr = io.Discard
	prepareProjectCommand(help)
	_ = help.Run()
	if help.Process != nil {
		killProjectCommand(help)
	}
	stopHelp()
	if ctx.Err() != nil {
		return nil, nil
	}
	args := []string{"-c", deepSeekGuardian, "goddard-dsh-guardian", binary, "web", "--host", "127.0.0.1", "--port", "0"}
	if strings.Contains(string(helpOut.data), "--no-open") {
		args = append(args, "--no-open")
	}
	cwd, err := os.MkdirTemp("", "goddard-deepseek-catalog-")
	if err != nil {
		return nil, nil
	}
	defer os.RemoveAll(cwd)
	cmd := exec.CommandContext(ctx, "/bin/sh", args...)
	cmd.Dir = cwd
	cmd.Env = append(os.Environ(), shellEnv...)
	if searchPath != nil {
		cmd.Env = append(cmd.Env, "PATH="+*searchPath)
	}
	cmd.Stderr = io.Discard
	cmd.WaitDelay = 10 * time.Second
	prepareProjectCommand(cmd)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil, nil
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return nil, nil
	}
	if cmd.Start() != nil {
		return nil, nil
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
				if port := deepSeekPort(scanner.Text()); port != "" {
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
		return nil, nil
	case <-timer.C:
		return nil, nil
	case <-ctx.Done():
		return nil, nil
	}
	if port == "" {
		return nil, nil
	}
	client := &http.Client{Transport: &http.Transport{Proxy: nil}, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	defer client.CloseIdleConnections()
	rpc := func(method string) (json.RawMessage, bool) {
		id, err := runtimeUUID()
		if err != nil {
			return nil, false
		}
		id = "waku-" + id
		body, _ := json.Marshal(map[string]any{"type": "client-request", "rpcId": id, "method": method, "payload": map[string]any{}})
		callCtx, stop := context.WithTimeout(ctx, 30*time.Second)
		defer stop()
		req, err := http.NewRequestWithContext(callCtx, "POST", "http://127.0.0.1:"+port+"/api/"+method, bytes.NewReader(body))
		if err != nil {
			return nil, false
		}
		req.Header.Set("Content-Type", "application/json")
		response, err := client.Do(req)
		if err != nil {
			return nil, false
		}
		defer response.Body.Close()
		if response.StatusCode < 200 || response.StatusCode >= 300 {
			return nil, false
		}
		raw, err := io.ReadAll(io.LimitReader(response.Body, 4*1024*1024+1))
		if err != nil || len(raw) > 4*1024*1024 || !providers.ValidCatalogJSON(raw) {
			return nil, false
		}
		var envelope struct {
			Type   string `json:"type"`
			ID     string `json:"rpcId"`
			Result struct {
				OK    bool            `json:"ok"`
				Value json.RawMessage `json:"value"`
			} `json:"result"`
		}
		if json.Unmarshal(raw, &envelope) != nil || envelope.Type != "server-response" || envelope.ID != id || !envelope.Result.OK {
			return nil, false
		}
		if len(envelope.Result.Value) == 0 {
			return json.RawMessage("null"), true
		}
		return envelope.Result.Value, true
	}
	modelRaw, modelsOK := rpc("llm.models")
	presetRaw, presetsOK := rpc("agentPreset.list")
	var models []providers.Model
	var presets []providers.AgentPreset
	if modelsOK {
		models = providers.ParseDeepSeekModels(modelRaw)
	}
	if presetsOK {
		presets = providers.ParseDeepSeekPresets(presetRaw)
		if presets == nil {
			presets = []providers.AgentPreset{}
		}
	}
	return models, presets
}
