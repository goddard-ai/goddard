package providerbridge

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/subagents"
)

func bridgeSubagents(args []string) (subagents.Choices, []string, error) {
	if len(args) == 0 || args[0] != "--subagents" {
		return nil, args, nil
	}
	var choices subagents.Choices
	if len(args) < 2 || len(args[1]) > 32768 || json.Unmarshal([]byte(args[1]), &choices) != nil || choices == nil {
		return nil, nil, errors.New("invalid subagent choices")
	}
	return choices, args[2:], nil
}
