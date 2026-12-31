package storage

import (
	"encoding/json"
	"strings"
)

// Each native agent has its own background row, even when one call reports
// several state changes. Keep the provider's order and the originating tool ID.
func codexSubagentWork(raw json.RawMessage, nowMillis uint64) ([]map[string]any, error) {
	item, err := strictFields(raw, "id", "prompt", "model", "senderThreadId", "agentType", "role", "tool", "agentsStates")
	if err != nil {
		return nil, err
	}
	states, err := orderedProviderEntries(item["agentsStates"])
	if err != nil {
		return nil, nil
	} // No state object is normal when a tool starts.
	var title string
	for line := range strings.SplitSeq(jsonString(item["prompt"]), "\n") {
		if title = strings.TrimSpace(line); title != "" {
			count := 0
			for index := range title {
				if count == 96 {
					title = title[:index] + "…"
					break
				}
				count++
			}
			break
		}
	}
	var role any
	for _, key := range []string{"agentType", "role", "tool"} {
		if value, exists := item[key]; exists {
			var name *string
			if json.Unmarshal(value, &name) == nil && name != nil {
				role = codexSplitCamel(*name)
			}
			break
		}
	}
	// Rust ignores non-string optional metadata on otherwise valid states.
	origin, _ := saveStringPointer(item, "id")
	model, _ := saveStringPointer(item, "model")
	parent, _ := saveStringPointer(item, "senderThreadId")
	var rows []map[string]any
	for _, entry := range states {
		state, _ := strictFields(entry.value, "status", "message")
		status := "running"
		switch jsonString(state["status"]) {
		case "pendingInit":
			status = "starting"
		case "completed", "shutdown":
			status = "completed"
		case "interrupted":
			status = "stopped"
		case "errored", "notFound":
			status = "failed"
		}
		row := map[string]any{
			"type": "upsert", "key": map[string]string{"kind": "subagent", "providerId": entry.key},
			"title": title, "detail": nil, "command": nil, "cwd": nil, "output": nil, "outputTruncated": false,
			"startedAtMs": nowMillis, "updatedAtMs": nowMillis, "durationMs": nil, "exitCode": nil,
			"background": true, "canStop": false, "controlId": nil, "originActivityId": origin,
			"role": role, "model": model, "parentId": parent, "status": status,
		}
		if title == "" {
			row["title"] = "Subagent"
			row["titleI18n"] = map[string]string{"key": "background.subagent"}
		}
		if message := jsonString(state["message"]); message != "" {
			row["detail"] = message
		}
		rows = append(rows, row)
	}
	return rows, nil
}
