// Package subagents holds the fixed Goddard role definitions. Only model
// and effort are supplied by routing settings, never prompts or tool lists.
package subagents

import (
	_ "embed"
	"encoding/json"
	"fmt"
	"strings"
)

// Regenerate the shared text with mbx run -p waku-sessions --example export-subagents.
//
//go:embed defaults.json
var defaults []byte

type Target struct {
	Model  *string `json:"model,omitempty"`
	Effort *string `json:"effort,omitempty"`
}

type Choices map[string]Target

type Role struct {
	Name        string `json:"name"`
	Description string `json:"description"`
	Prompt      string `json:"prompt"`
	ReadOnly    bool   `json:"read_only"`
	Target
}

var roster struct {
	Agents                                       []Role
	Routing, Codex, OpenCode, OpenCodeWithAgents string
}

func init() {
	if err := json.Unmarshal(defaults, &roster); err != nil {
		panic(err)
	}
}

func (choices Choices) roles() []Role {
	roles := append([]Role(nil), roster.Agents...)
	for i := range roles {
		roles[i].Target = choices[roles[i].Name]
	}
	return roles
}

// Codex accepts a developer instruction, not custom agent definitions.
// Keep the reference text around the role list verbatim.
func (choices Choices) CodexHint() string {
	if choices == nil {
		return ""
	}
	lines := strings.Split(roster.Codex, "\n")
	for i, role := range choices.roles() {
		kind := "worker"
		if role.ReadOnly {
			kind = "explorer"
		}
		settings := []string{"agent_type: `" + kind + "`"}
		if role.Model != nil {
			settings = append(settings, "model: `"+*role.Model+"`")
		}
		if role.Effort != nil {
			settings = append(settings, "reasoning_effort: `"+*role.Effort+"`")
		}
		lines[i+1] = fmt.Sprintf("- `%s` — %s (%s)", role.Name, role.Description, strings.Join(settings, ", "))
	}
	return strings.Join(lines, "\n")
}
