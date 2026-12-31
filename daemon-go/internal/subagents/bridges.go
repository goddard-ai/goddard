package subagents

import (
	_ "embed"
	"encoding/json"
	"strings"
)

//go:embed pi.ts
var PiExtension string

func Supported(provider string) bool {
	switch provider {
	case "codex", "claude", "copilot", "pi", "openCode":
		return true
	}
	return false
}

func (choices Choices) Claude() (string, string) {
	definitions := map[string]any{}
	for _, role := range choices.roles() {
		def := map[string]any{"description": role.Description, "prompt": role.Prompt}
		if role.ReadOnly {
			def["tools"] = []string{"Read", "Grep", "Glob", "LS", "WebFetch", "WebSearch"}
		}
		if role.Model != nil {
			def["model"] = *role.Model
		}
		if role.Effort != nil {
			def["effort"] = *role.Effort
		}
		definitions[role.Name] = def
	}
	data, _ := json.Marshal(definitions)
	return string(data), roster.Routing
}

func (choices Choices) Copilot() []map[string]any {
	var definitions []map[string]any
	for _, role := range choices.roles() {
		def := map[string]any{"name": role.Name, "displayName": role.Name, "description": role.Description, "prompt": role.Prompt, "infer": true}
		if role.ReadOnly {
			def["tools"] = []string{"view", "grep", "glob", "web_search", "web_fetch"}
		}
		if role.Model != nil {
			def["model"] = *role.Model
		}
		if role.Effort != nil {
			def["reasoningEffort"] = *role.Effort
		}
		definitions = append(definitions, def)
	}
	return definitions
}

func (choices Choices) PiSpec() string {
	data, _ := json.Marshal(map[string][]Role{"agents": choices.roles()})
	return string(data)
}

func OpenCodeHint(names []string) string {
	if len(names) == 0 {
		return roster.OpenCode
	}
	return strings.Replace(roster.OpenCodeWithAgents, "{agents}", strings.Join(names, "`, `"), 1)
}
