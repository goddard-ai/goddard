package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"io"
	"os"
	"os/exec"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

func discoverCursorACP(parent context.Context, binary string, searchPath *string, shellEnv []string, tr providers.Translate) []providers.Model {
	ctx, cancel := context.WithTimeout(parent, 15*time.Second)
	defer cancel()
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return nil
	}
	cwd, err := os.MkdirTemp("", "goddard-cursor-catalog-")
	if err != nil {
		return nil
	}
	defer os.RemoveAll(cwd)
	releasePermit, permitErr := subprocess.Acquire(ctx, "cursor:acp")
	if permitErr != nil {
		return nil
	}
	defer releasePermit()
	cmd := exec.CommandContext(ctx, binary, "acp")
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
		return nil
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return nil
	}
	if err = cmd.Start(); err != nil {
		return nil
	}
	defer func() { cancel(); _ = stdin.Close(); killProjectCommand(cmd); _ = cmd.Wait() }()
	messages := make(chan []byte, 16)
	go func() {
		defer close(messages)
		scanner := bufio.NewScanner(stdout)
		scanner.Buffer(make([]byte, 4096), 4*1024*1024)
		for scanner.Scan() {
			raw := append([]byte(nil), scanner.Bytes()...)
			select {
			case messages <- raw:
			case <-ctx.Done():
				return
			}
		}
	}()
	send := func(id int, method string, params any) bool {
		raw, err := json.Marshal(map[string]any{"jsonrpc": "2.0", "id": id, "method": method, "params": params})
		if err != nil {
			return false
		}
		raw = append(raw, '\n')
		done := make(chan error, 1)
		go func() { _, err := stdin.Write(raw); done <- err }()
		select {
		case err := <-done:
			return err == nil
		case <-ctx.Done():
			return false
		}
	}
	recv := func(id int) []byte {
		for {
			select {
			case <-ctx.Done():
				return nil
			case raw, ok := <-messages:
				if !ok {
					return nil
				}
				if !providers.ValidCatalogJSON(raw) {
					continue
				}
				var fields map[string]json.RawMessage
				var observed *int
				if json.Unmarshal(raw, &fields) != nil || json.Unmarshal(fields["id"], &observed) != nil || observed == nil || *observed != id {
					continue
				}
				if len(fields["error"]) > 0 || len(fields["result"]) == 0 {
					return nil
				}
				return raw
			}
		}
	}
	if !send(1, "initialize", map[string]any{"protocolVersion": 1, "clientCapabilities": map[string]any{"terminal": false, "_meta": map[string]any{"parameterizedModelPicker": true}}, "clientInfo": map[string]any{"name": "waku", "version": "0.1.0"}}) {
		return nil
	}
	initialize := recv(1)
	var initRoot, initResult map[string]json.RawMessage
	var version int
	if json.Unmarshal(initialize, &initRoot) != nil || json.Unmarshal(initRoot["result"], &initResult) != nil || json.Unmarshal(initResult["protocolVersion"], &version) != nil || version != 1 {
		return nil
	}
	if !send(2, "cursor/list_available_models", map[string]any{}) {
		return nil
	}
	response := recv(2)
	if ctx.Err() != nil {
		return nil
	}
	return providers.ParseCursorModels(response, tr)
}

func discoverCursorModels(parent context.Context, binary string, searchPath *string, shellEnv []string, tr providers.Translate) []providers.Model {
	models := discoverCursorACP(parent, binary, searchPath, shellEnv, tr)
	if len(models) > 0 || parent.Err() != nil {
		return models
	}
	ctx, cancel := context.WithTimeout(parent, 10*time.Second)
	defer cancel()
	stdout, stderr, ok := captureProviderCatalogStreams(ctx, binary, searchPath, shellEnv, "models")
	if !ok {
		return nil
	}
	output := append(append(stdout, '\n'), stderr...)
	return providers.ParseCursorListing(output, tr)
}
