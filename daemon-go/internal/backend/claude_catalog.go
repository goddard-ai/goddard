package backend

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"io"
	"os"
	"os/exec"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

// readClaudeInitialization ignores unrelated messages and oversized lines.
func readClaudeInitialization(reader io.Reader) []byte {
	const maxLine = 4 * 1024 * 1024
	input := bufio.NewReader(reader)
	var line []byte
	tooLong := false
	for {
		part, err := input.ReadSlice('\n')
		if !tooLong {
			if len(line)+len(part) > maxLine+1 {
				line = nil
				tooLong = true
			} else {
				line = append(line, part...)
			}
		}
		if err != bufio.ErrBufferFull {
			if !tooLong && providers.ValidCatalogJSON(bytes.TrimSpace(line)) {
				var message, response map[string]json.RawMessage
				var kind, id string
				if json.Unmarshal(line, &message) == nil && json.Unmarshal(message["type"], &kind) == nil && json.Unmarshal(message["response"], &response) == nil && json.Unmarshal(response["request_id"], &id) == nil && kind == "control_response" && id == "waku-initialize-catalog" {
					return bytes.TrimSpace(line)
				}
			}
			line, tooLong = nil, false
		}
		if err != nil && err != bufio.ErrBufferFull {
			return nil
		}
	}
}

func discoverClaudeModels(parent context.Context, binary string, searchPath *string, shellEnv []string, tr providers.Translate) []providers.Model {
	ctx, cancel := context.WithTimeout(parent, 25*time.Second)
	defer cancel()
	select {
	case providerCatalogSlots <- struct{}{}:
		defer func() { <-providerCatalogSlots }()
	case <-ctx.Done():
		return nil
	}
	releasePermit, permitErr := subprocess.Acquire(ctx, "claude:--output-format")
	if permitErr != nil {
		return nil
	}
	defer releasePermit()
	cmd := exec.CommandContext(ctx, binary, "--output-format", "stream-json", "--verbose", "--input-format", "stream-json", "--no-session-persistence", "--mcp-config", `{"mcpServers":{}}`, "--strict-mcp-config", "--setting-sources", "user")
	cmd.Env = append(os.Environ(), shellEnv...)
	if searchPath != nil {
		cmd.Env = append(cmd.Env, "PATH="+*searchPath)
	}
	cmd.Env = append(cmd.Env, "ENABLE_CLAUDEAI_MCP_SERVERS=false")
	cmd.Stdin = bytes.NewBufferString("{\"type\":\"control_request\",\"request_id\":\"waku-initialize-catalog\",\"request\":{\"subtype\":\"initialize\"}}\n")
	cmd.Stderr = io.Discard
	cmd.WaitDelay = 10 * time.Second
	prepareProjectCommand(cmd)
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return nil
	}
	if err = cmd.Start(); err != nil {
		return nil
	}
	result := make(chan []byte, 1)
	go func() { result <- readClaudeInitialization(stdout) }()
	var response []byte
	select {
	case response = <-result:
	case <-ctx.Done():
	}
	killProjectCommand(cmd)
	_ = cmd.Wait()
	if ctx.Err() != nil {
		return nil
	}
	return providers.ParseClaudeModels(response, tr)
}
