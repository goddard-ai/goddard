package backend

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

// discoverCopilotModels speaks the SDK's stdio transport. Failed probes return
// the provider-owned auto route, as the Rust catalog does.
func discoverCopilotModels(parent context.Context, binary string, searchPath *string, shellEnv []string, tr providers.Translate) []providers.Model {
	auto := func() []providers.Model {
		if parent.Err() != nil {
			return nil
		}
		return []providers.Model{providers.CopilotAutoModel(tr)}
	}
	// The pinned Rust SDK is built without its in-process transport. Its
	// default-transport environment override therefore fails discovery unless
	// it is unset, empty, or explicitly selects stdio.
	transport := os.Getenv("COPILOT_SDK_DEFAULT_CONNECTION")
	for _, entry := range shellEnv {
		key, value, ok := strings.Cut(entry, "=")
		if ok && strings.EqualFold(key, "COPILOT_SDK_DEFAULT_CONNECTION") {
			transport = value
			break
		}
	}
	if transport != "" && !strings.EqualFold(transport, "stdio") {
		return auto()
	}
	ctx, cancel := context.WithTimeout(parent, 30*time.Second)
	defer cancel()
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return auto()
	}
	cmd := exec.CommandContext(ctx, binary, "--server", "--stdio", "--no-auto-update")
	cmd.Env = append(os.Environ(), shellEnv...)
	if searchPath != nil {
		cmd.Env = append(cmd.Env, "PATH="+*searchPath)
	}
	cmd.Stderr = io.Discard
	cmd.WaitDelay = 2 * time.Second
	prepareProjectCommand(cmd)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return auto()
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return auto()
	}
	if cmd.Start() != nil {
		return auto()
	}
	defer func() { cancel(); _ = stdin.Close(); killProjectCommand(cmd); _ = cmd.Wait() }()
	messages := make(chan []byte, 16)
	go func() {
		defer close(messages)
		reader := bufio.NewReader(stdout)
		for {
			length := -1
			headerBytes := 0
			for {
				rawLine, err := reader.ReadSlice('\n')
				headerBytes += len(rawLine)
				if err != nil || headerBytes > 8192 {
					return
				}
				line := strings.TrimSpace(string(rawLine))
				if line == "" {
					break
				}
				if value, ok := strings.CutPrefix(line, "Content-Length: "); ok {
					n, err := strconv.Atoi(strings.TrimSpace(value))
					if err != nil || n < 0 || n > 4*1024*1024 {
						return
					}
					length = n
				}
			}
			if length < 0 {
				return
			}
			raw := make([]byte, length)
			if _, err := io.ReadFull(reader, raw); err != nil {
				return
			}
			select {
			case messages <- raw:
			case <-ctx.Done():
				return
			}
		}
	}()
	send := func(id int, method string, params any) bool {
		body, err := json.Marshal(map[string]any{"jsonrpc": "2.0", "id": id, "method": method, "params": params})
		if err != nil {
			return false
		}
		frame := append([]byte(fmt.Sprintf("Content-Length: %d\r\n\r\n", len(body))), body...)
		done := make(chan error, 1)
		go func() { _, err := stdin.Write(frame); done <- err }()
		select {
		case err := <-done:
			return err == nil
		case <-ctx.Done():
			return false
		}
	}
	recv := func(id int) (json.RawMessage, *int) {
		for {
			select {
			case <-ctx.Done():
				return nil, nil
			case raw, ok := <-messages:
				if !ok {
					return nil, nil
				}
				if !providers.ValidCatalogJSON(raw) {
					return nil, nil
				}
				var response map[string]json.RawMessage
				var got *int
				if json.Unmarshal(raw, &response) != nil || json.Unmarshal(response["id"], &got) != nil || got == nil || *got != id {
					continue
				}
				if failure, ok := response["error"]; ok && !bytes.Equal(bytes.TrimSpace(failure), []byte("null")) {
					var detail struct {
						Code *int `json:"code"`
					}
					_ = json.Unmarshal(failure, &detail)
					return nil, detail.Code
				}
				return response["result"], nil
			}
		}
	}
	if !send(1, "connect", map[string]any{"supportedTaskKinds": []string{"agent", "client", "shell"}}) {
		return auto()
	}
	response, code := recv(1)
	if code != nil && *code == -32601 {
		if !send(2, "ping", map[string]any{}) {
			return auto()
		}
		response, code = recv(2)
		if code != nil || response == nil {
			return auto()
		}
		var ping struct {
			Message         *string `json:"message"`
			Timestamp       *string `json:"timestamp"`
			ProtocolVersion *uint32 `json:"protocolVersion"`
		}
		if json.Unmarshal(response, &ping) != nil || ping.ProtocolVersion != nil && *ping.ProtocolVersion != 3 {
			return auto()
		}
	} else {
		if code != nil || response == nil {
			return auto()
		}
		var connect struct {
			OK              *bool    `json:"ok"`
			ProtocolVersion *int64   `json:"protocolVersion"`
			Version         *string  `json:"version"`
			TaskKinds       []string `json:"taskKinds"`
		}
		if json.Unmarshal(response, &connect) != nil || connect.OK == nil || connect.ProtocolVersion == nil || *connect.ProtocolVersion != 3 || connect.Version == nil {
			return auto()
		}
		for _, kind := range connect.TaskKinds {
			if kind != "agent" && kind != "client" && kind != "shell" {
				return auto()
			}
		}
	}
	if !send(3, "models.list", map[string]any{}) {
		return auto()
	}
	response, code = recv(3)
	var models []providers.Model
	if code == nil && response != nil {
		models, _ = providers.ParseCopilotModels(response, tr)
	}
	if send(4, "runtime.shutdown", map[string]any{}) {
		timer := time.AfterFunc(2*time.Second, cancel)
		_, _ = recv(4)
		timer.Stop()
	}
	if parent.Err() != nil {
		return nil
	}
	hasAuto := false
	for _, model := range models {
		if model.ID == "auto" {
			hasAuto = true
			break
		}
	}
	if !hasAuto {
		models = append([]providers.Model{providers.CopilotAutoModel(tr)}, models...)
	}
	return models
}
