package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"io"
	"os"
	"os/exec"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

func discoverDroidModels(parent context.Context, binary string, searchPath *string, shellEnv []string) []providers.Model {
	ctx, cancel := context.WithTimeout(parent, 20*time.Second)
	defer cancel()
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return nil
	}
	cwd, err := os.MkdirTemp("", "goddard-droid-catalog-")
	if err != nil {
		return nil
	}
	defer os.RemoveAll(cwd)
	releasePermit, permitErr := subprocess.Acquire(ctx, "droid:exec")
	if permitErr != nil {
		return nil
	}
	defer releasePermit()
	cmd := exec.CommandContext(ctx, binary, "exec", "--output-format", "acp")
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
	if !send(1, "initialize", map[string]any{"protocolVersion": 1, "clientCapabilities": map[string]any{"terminal": false}, "clientInfo": map[string]any{"name": "waku", "version": "0.1.0"}}) {
		return nil
	}
	initialize := recv(1)
	var initRoot, initResult map[string]json.RawMessage
	var version int
	if json.Unmarshal(initialize, &initRoot) != nil || json.Unmarshal(initRoot["result"], &initResult) != nil || json.Unmarshal(initResult["protocolVersion"], &version) != nil || version != 1 {
		return nil
	}
	proposedID, err := runtimeUUID()
	if err != nil || !send(2, "session/new", map[string]any{"cwd": cwd, "mcpServers": []any{}, "_meta": map[string]any{"sessionId": proposedID}}) {
		return nil
	}
	var envelope, result, modelState map[string]json.RawMessage
	var sessionID string
	if json.Unmarshal(recv(2), &envelope) != nil || json.Unmarshal(envelope["result"], &result) != nil || json.Unmarshal(result["sessionId"], &sessionID) != nil || sessionID == "" {
		return nil
	}
	_ = json.Unmarshal(result["models"], &modelState)
	selected := "auto"
	var selectedValue *string
	if json.Unmarshal(modelState["currentModelId"], &selectedValue) == nil && selectedValue != nil {
		selected = *selectedValue
	}
	var available []json.RawMessage
	_ = json.Unmarshal(modelState["availableModels"], &available)
	var models []providers.Model
	next := 3
	for _, entry := range available {
		var fields map[string]json.RawMessage
		if json.Unmarshal(entry, &fields) != nil {
			continue
		}
		var id string
		if json.Unmarshal(fields["modelId"], &id) != nil || strings.TrimSpace(id) == "" {
			continue
		}
		id = strings.TrimSpace(id)
		name := id
		var rawName string
		if json.Unmarshal(fields["name"], &rawName) == nil {
			name = strings.TrimSpace(rawName)
			if name == "" {
				name = id
			}
		}
		if !send(next, "session/set_config_option", map[string]any{"sessionId": sessionID, "configId": "model", "value": id}) || recv(next) == nil {
			return nil
		}
		next++
		if !send(next, "session/resume", map[string]any{"sessionId": sessionID, "cwd": cwd}) {
			return nil
		}
		refresh := recv(next)
		next++
		if refresh == nil {
			return nil
		}
		model := providers.Model{ID: id, Name: name, IsDefault: id == selected, ReasoningEfforts: []providers.ModelOption{}, ServiceTiers: []providers.ModelOption{}, ContextWindows: []providers.ModelOption{}}
		var resumed struct {
			Result struct {
				ConfigOptions []json.RawMessage `json:"configOptions"`
			} `json:"result"`
		}
		if json.Unmarshal(refresh, &resumed) == nil {
			for _, raw := range resumed.Result.ConfigOptions {
				var option map[string]json.RawMessage
				if json.Unmarshal(raw, &option) != nil {
					continue
				}
				var id, category string
				_ = json.Unmarshal(option["id"], &id)
				_ = json.Unmarshal(option["category"], &category)
				if id != "reasoning_effort" && category != "thought_level" {
					continue
				}
				var choices []json.RawMessage
				_ = json.Unmarshal(option["options"], &choices)
				var currentValue *string
				_ = json.Unmarshal(option["currentValue"], &currentValue)
				var efforts []providers.ModelOption
				for _, choice := range choices {
					var fields map[string]json.RawMessage
					if json.Unmarshal(choice, &fields) != nil {
						continue
					}
					var value *string
					if json.Unmarshal(fields["value"], &value) != nil || value == nil {
						continue
					}
					var label *string
					_ = json.Unmarshal(fields["name"], &label)
					name := *value
					if label != nil && *label != "" {
						name = *label
					}
					efforts = append(efforts, providers.ModelOption{ID: *value, Label: name})
				}
				if len(efforts) >= 2 {
					current := efforts[0].ID
					if currentValue != nil {
						for _, effort := range efforts {
							if effort.ID == *currentValue {
								current = *currentValue
								break
							}
						}
					}
					model.ReasoningEfforts = efforts
					model.DefaultReasoningEffort = &current
				}
				break
			}
		}
		models = append(models, model)
	}
	if send(next, "session/close", map[string]any{"sessionId": sessionID}) {
		_ = recv(next)
	}
	if ctx.Err() != nil {
		return nil
	}
	return models
}
