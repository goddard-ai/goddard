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

func discoverPiModels(parent context.Context, binary, dialect string, searchPath *string, shellEnv []string, tr providers.Translate) []providers.Model {
	ctx, cancel := context.WithCancel(parent)
	defer cancel()
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return nil
	}
	args := []string{"--mode", "rpc", "--no-session", "--no-skills", "--no-prompt-templates", "--no-context-files"}
	if dialect == "ohMyPi" {
		args = []string{"--mode", "rpc", "--no-session", "--no-skills", "--no-rules", "--no-extensions"}
	}
	releasePermit, permitErr := subprocess.Acquire(ctx, "pi:catalog")
	if permitErr != nil {
		return nil
	}
	defer releasePermit()
	cmd := exec.CommandContext(ctx, binary, args...)
	cmd.Env = append(os.Environ(), shellEnv...)
	if searchPath != nil {
		cmd.Env = append(cmd.Env, "PATH="+*searchPath)
	}
	if dialect == "pi" {
		cmd.Env = append(cmd.Env, "PI_SKIP_VERSION_CHECK=1")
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
		done := make(chan error, 1)
		go func() { _, err := stdin.Write(raw); done <- err }()
		timer := time.NewTimer(30 * time.Second)
		defer timer.Stop()
		select {
		case err := <-done:
			return err == nil
		case <-ctx.Done():
			return false
		case <-timer.C:
			cancel()
			return false
		}
	}
	recv := func(id string) []byte {
		timer := time.NewTimer(30 * time.Second)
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
				var fields map[string]json.RawMessage
				var observed string
				if json.Unmarshal(raw, &fields) == nil && json.Unmarshal(fields["id"], &observed) == nil && observed == id {
					if string(fields["success"]) == "true" {
						return raw
					}
					return nil
				}
			}
		}
	}
	if !write(map[string]any{"id": "waku-models", "type": "get_available_models"}) {
		return nil
	}
	models := recv("waku-models")
	if models == nil {
		return nil
	}
	var state []byte
	if write(map[string]any{"id": "waku-state", "type": "get_state"}) {
		state = recv("waku-state")
	}
	if ctx.Err() != nil {
		return nil
	}
	return providers.ParsePiModels(dialect, models, state, tr)
}
