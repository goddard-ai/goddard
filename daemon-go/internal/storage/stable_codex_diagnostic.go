package storage

import (
	"encoding/json"
	"strings"
)

// codexDiagnostic projects native notices forwarded by the stable host.
func codexDiagnostic(method string, raw json.RawMessage) codexDelta {
	var out codexDelta
	out.kind = "ignore"
	var params map[string]any
	if json.Unmarshal(raw, &params) != nil {
		return out
	}
	switch method {
	case "warning":
		message, ok := params["message"].(string)
		if !ok {
			return out
		}
		scope, ok := params["threadId"].(string)
		if !ok {
			scope = "session"
		}
		out.kind = "activity"
		out.activity = map[string]any{"source_id": "codex-warning:" + scope, "kind": "tool", "title": message, "detail": nil, "failed": false, "complete": true}
	case "error":
		var message string
		var ok bool
		var nested map[string]any
		if value, exists := params["error"].(map[string]any); exists {
			nested = value
		}
		value, found := nested["message"]
		if !found {
			value, found = params["message"]
		}
		if !found {
			if text, isString := params["error"].(string); isString {
				value, found = text, true
			}
		}
		if found {
			message, ok = value.(string)
		}
		if !ok {
			return out
		}
		if retry, ok := params["willRetry"].(bool); ok && retry {
			detail := message
			if additional, ok := nested["additionalDetails"].(string); ok && additional != "" && additional != message {
				detail += ": " + additional
			}
			scope, ok := firstPresentString(params, "turnId", "threadId")
			if !ok {
				scope = "session"
			}
			out.kind = "activity"
			out.activity = map[string]any{"source_id": "codex-retry:" + scope, "kind": "tool", "title": "Retrying the request", "title_i18n": map[string]any{"key": "activity.provider_retrying"}, "detail": detail, "failed": false, "complete": false}
		} else {
			out.kind = "error"
			out.text = message
		}
	case "mcpServer/startupStatus/updated":
		status, _ := params["status"].(string)
		message, ok := params["error"].(string)
		if status != "failed" || !ok {
			return out
		}
		name, ok := params["name"].(string)
		if !ok {
			name = "MCP"
		}
		out.kind, out.text = "error", name+": "+message
	}
	if out.kind == "error" && strings.Contains(strings.ToLower(out.text), "already has an active writer") {
		out.text = "This Codex thread is already in use. It usually means the thread is open in the ChatGPT app or Codex CLI. Close it there, then try again in Goddard."
		out.localizedError = true
	}
	return out
}
