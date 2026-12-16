package storage

import (
	"encoding/json"
	"strings"
	"unicode"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// stableReadonlyAgentInput mirrors the Rust exemption classifier. It only
// classifies; the caller must establish request ownership before resolving.
func stableReadonlyAgentInput(input any) bool { return stableReadonlyAgentInputDepth(input, 0) }
func stableReadonlyAgentInputDepth(input any, depth int) bool {
	if depth > 64 {
		return false
	}
	switch value := input.(type) {
	case string:
		return stableReadonlyAgentCommand(value)
	case map[string]any:
		for _, key := range []string{"command", "commandLine"} {
			if command, exists := value[key]; exists {
				text, ok := command.(string)
				return ok && stableReadonlyAgentCommand(text)
			}
		}
		for _, key := range []string{"input", "rawInput", "arguments", "rawArgs"} {
			if nested, exists := value[key]; exists {
				if encoded, ok := nested.(string); ok {
					var decoded any
					if json.Unmarshal([]byte(encoded), &decoded) == nil {
						return stableReadonlyAgentInputDepth(decoded, depth+1)
					}
				}
				return stableReadonlyAgentInputDepth(nested, depth+1)
			}
		}
	}
	return false
}

// Shell syntax that could execute additional commands always requires approval.
func stableReadonlyAgentCommand(command string) bool {
	var words []string
	var word strings.Builder
	var started, completed bool
	var quote rune
	runes := []rune(command)
	flush := func() {
		if started {
			words = append(words, word.String())
			word.Reset()
			started = false
		}
	}
	for i := 0; i < len(runes); i++ {
		c := runes[i]
		if quote == '\'' {
			if c == '\'' {
				quote = 0
			} else {
				word.WriteRune(c)
			}
			continue
		}
		switch {
		case c == '$' || c == '`':
			return false
		case c == '\\':
			i++
			if i >= len(runes) {
				return false
			}
			if runes[i] != '\n' {
				word.WriteRune(runes[i])
				started = true
			}
		case (c == '"' || c == '\'') && quote == 0:
			quote = c
			started = true
		case c == '"' && quote == '"':
			quote = 0
		case quote != 0:
			word.WriteRune(c)
		case c == ';' || c == '\n' || c == '&':
			if c == '&' {
				i++
				if i >= len(runes) || runes[i] != '&' {
					return false
				}
			}
			flush()
			if len(words) == 0 {
				if c == '\n' {
					continue
				}
				return false
			}
			if !stableReadonlyAgentArgv(words) {
				return false
			}
			words = nil
			completed = c != '&'
		case strings.ContainsRune("|<>(){}*?[]#~", c):
			return false
		case unicode.IsSpace(c):
			flush()
		default:
			word.WriteRune(c)
			started = true
		}
	}
	if quote != 0 {
		return false
	}
	flush()
	if len(words) == 0 {
		return completed
	}
	return stableReadonlyAgentArgv(words)
}

func stableReadonlyAgentArgv(words []string) bool {
	if len(words) == 0 {
		return false
	}
	executable := words[0]
	if executable != "goddard-agent" && !(strings.HasPrefix(executable, "/") && strings.HasSuffix(executable, "/goddard-agent")) {
		return false
	}
	args := words[1:]
	for _, arg := range args {
		if strings.HasPrefix(arg, "-") {
			if arg == "--help" || arg == "-h" || arg == "--schema" {
				return true
			}
			break
		}
	}
	if len(args) == 4 && args[0] == "boss" && args[1] == "chain" && args[2] == "--json" {
		var fields map[string]json.RawMessage
		if json.Unmarshal([]byte(args[3]), &fields) != nil || len(fields) != 2 || jsonString(fields["type"]) != "show" {
			return false
		}
		if _, err := strictFields([]byte(args[3]), "type", "chainId"); err != nil {
			return false
		}
		_, err := wireuuid.Normalize(jsonString(fields["chainId"]))
		return err == nil
	}
	if len(args) == 0 {
		return true
	}
	switch args[0] {
	case "help", "schema", "read", "search", "map", "models":
		return true
	case "history":
		return len(args) == 1 || args[1] == "search"
	case "resource":
		return len(args) == 1 || args[1] == "status"
	case "command":
		return len(args) == 1 || args[1] == "list"
	case "computer", "merge":
		return len(args) == 1
	case "wireframe":
		return len(args) >= 3 && args[1] == "comment" && oneOf(args[2], "list", "read")
	case "memory":
		return len(args) == 1 || oneOf(args[1], "buckets", "overview", "scan", "zoom")
	case "boss":
		if len(args) == 1 {
			return true
		}
		if oneOf(args[1], "view", "context", "roster", "transcript") {
			return true
		}
		if len(args) == 2 {
			return oneOf(args[1], "projects", "instructions", "persona", "file", "memory", "automation", "resource-policy", "employee", "plan", "deliverable", "avatar")
		}
		switch args[1] {
		case "projects":
			return oneOf(args[2], "list", "resolve")
		case "instructions":
			return oneOf(args[2], "list", "show")
		case "persona":
			return oneOf(args[2], "list", "show", "defaults")
		case "file":
			return oneOf(args[2], "list", "read")
		case "memory":
			return oneOf(args[2], "buckets", "overview", "scan", "zoom")
		case "automation":
			return args[2] == "list"
		case "resource-policy":
			return args[2] == "show"
		}
	}
	return false
}
