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

func discoverCodexModels(parent context.Context, binary string, searchPath *string, shellEnv []string, tr providers.Translate) []providers.Model {
	ctx, cancel := context.WithCancel(parent)
	defer cancel()
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return nil
	}
	releasePermit, permitErr := subprocess.Acquire(ctx, "codex:app-server")
	if permitErr != nil {
		return nil
	}
	defer releasePermit()
	cmd := exec.CommandContext(ctx, binary, "app-server", "--listen", "stdio://")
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
	write := func(value any) bool {
		raw, err := json.Marshal(value)
		if err != nil {
			return false
		}
		raw = append(raw, '\n')
		completed := make(chan error, 1)
		go func() { _, err := stdin.Write(raw); completed <- err }()
		timer := time.NewTimer(5 * time.Second)
		defer timer.Stop()
		select {
		case err := <-completed:
			return err == nil
		case <-ctx.Done():
			return false
		case <-timer.C:
			cancel()
			return false
		}
	}
	recv := func(id uint64) []byte {
		timer := time.NewTimer(5 * time.Second)
		defer timer.Stop()
		for {
			select {
			case <-ctx.Done():
				return nil
			case <-timer.C:
				return nil
			case raw, ok := <-messages:
				if !ok {
					return nil
				}
				if !providers.ValidCatalogJSON(raw) {
					continue
				}
				var value map[string]json.RawMessage
				var observed *uint64
				if json.Unmarshal(raw, &value) == nil && json.Unmarshal(value["id"], &observed) == nil && observed != nil && *observed == id {
					return raw
				}
			}
		}
	}
	initialize := map[string]any{"method": "initialize", "id": 0, "params": map[string]any{"clientInfo": map[string]any{"name": "waku", "title": "Goddard", "version": "0.1.0"}, "capabilities": map[string]any{"experimentalApi": true}}}
	if !write(initialize) || recv(0) == nil || !write(map[string]any{"method": "initialized", "params": map[string]any{}}) {
		return nil
	}
	var models []providers.Model
	var cursor *string
	for id := uint64(1); id <= 32; id++ {
		params := map[string]any{}
		if cursor != nil {
			params["cursor"] = *cursor
		}
		if !write(map[string]any{"method": "model/list", "id": id, "params": params}) {
			break
		}
		response := recv(id)
		if response == nil {
			break
		}
		page, next := providers.ParseCodexModels(response, tr)
		models = append(models, page...)
		cursor = next
		if cursor == nil {
			break
		}
	}
	if ctx.Err() != nil {
		return nil
	}
	return models
}
