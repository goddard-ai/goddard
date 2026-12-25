package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"path/filepath"
	"sort"
	"strings"
)

// stableACPTool projects ACP tool calls and their subagent lifecycle.
func stableACPTool(raw json.RawMessage, blocks []map[string]json.RawMessage, turn string, state *stableACPState) ([]map[string]any, bool, error) {
	fields, err := strictFields(raw, "sessionUpdate", "toolCallId", "status", "kind", "title", "rawInput", "rawOutput", "content", "_meta")
	if err != nil {
		return nil, false, err
	}
	update := jsonString(fields["sessionUpdate"])
	if update != "tool_call" && update != "tool_call_update" {
		return nil, false, nil
	}
	var metadata map[string]json.RawMessage
	if meta := bytes.TrimSpace(fields["_meta"]); len(meta) > 0 && !bytes.Equal(meta, []byte("null")) {
		if json.Unmarshal(meta, &metadata) != nil || metadata == nil {
			return nil, true, errors.New("invalid ACP tool metadata")
		}
	}
	var parent, started, completed map[string]json.RawMessage
	_ = json.Unmarshal(metadata["cognition.ai/subagent_context"], &parent)
	_ = json.Unmarshal(metadata["cognition.ai/subagent_started"], &started)
	completedRaw, completionPresent := metadata["cognition.ai/subagent_completed"]
	_ = json.Unmarshal(completedRaw, &completed)
	source := jsonString(fields["toolCallId"])
	if source == "" {
		return nil, true, errors.New("ACP tool identity is unavailable")
	}
	var old map[string]json.RawMessage
	for _, block := range blocks {
		if jsonString(block["turn_id"]) != turn {
			continue
		}
		items, e := stableBlockActivities(block)
		if e != nil {
			return nil, true, e
		}
		for _, item := range items {
			if jsonString(item["source_id"]) == source {
				if old != nil {
					return nil, true, errors.New("ACP tool identity is ambiguous")
				}
				old = item
			}
		}
	}
	status := jsonString(fields["status"])
	complete := status == "completed" || status == "failed"
	failed := status == "failed"
	if state == nil {
		return nil, true, errors.New("ACP parser state is unavailable")
	}
	parentID := jsonString(parent["parentAgentId"])
	if parentID != "" {
		if success, finished := state.Finished[parentID]; finished {
			complete, failed = true, !success
		} else if !complete {
			if state.Calls[parentID] == nil {
				state.Calls[parentID] = make(map[string]bool)
			}
			state.Calls[parentID][source] = true
		}
	}
	success := true
	if completionPresent {
		if raw, ok := completed["success"]; ok {
			var value bool
			if json.Unmarshal(raw, &value) == nil {
				success = value
			}
		}
		failed = failed || !success
	}
	stored, hasStored := state.Tools[source]
	var wasComplete bool
	if old != nil {
		_ = json.Unmarshal(old["complete"], &wasComplete)
	}
	kind := "tool"
	if wire := jsonString(fields["kind"]); wire != "" {
		switch wire {
		case "execute":
			kind = "command"
		case "edit", "delete", "move":
			kind = "fileChange"
		case "read":
			kind = "fileRead"
		case "search", "fetch":
			kind = "search"
		case "think":
			kind = "reasoning"
		}
	} else if hasStored {
		kind = stored.Kind
	} else if old != nil && !wasComplete {
		kind = jsonString(old["kind"])
	}
	wireTitle := jsonString(fields["title"])
	if (kind == "tool" || kind == "search") && wireTitle != "" {
		candidate, _ := json.Marshal(map[string]any{"tool": wireTitle})
		classified, e := codexMCPActivity(candidate, false)
		if e != nil {
			return nil, true, e
		}
		if named, _ := classified["kind"].(string); named != "tool" {
			kind = named
		}
	}
	var input any
	var formattedInput string
	inputTruncated := false
	truncated := false
	rawInput := bytes.TrimSpace(fields["rawInput"])
	if len(rawInput) > 0 && !bytes.Equal(rawInput, []byte("null")) {
		decoder := json.NewDecoder(bytes.NewReader(rawInput))
		decoder.UseNumber()
		if decoder.Decode(&input) != nil {
			return nil, true, errors.New("invalid ACP tool input")
		}
		formatted, e := codexOrderedJSONUnbounded(rawInput)
		if e != nil {
			return nil, true, errors.New("invalid ACP tool input")
		}
		formattedInput = truncateACPText(formatted, &inputTruncated)
		truncated = inputTruncated
	}
	title := ""
	if value, ok := input.(map[string]any); ok {
		for _, key := range []string{"", "arguments", "input", "tool_input"} {
			item := value
			if key != "" {
				item, _ = value[key].(map[string]any)
			}
			if candidate, exists := item["title"]; exists {
				if text, ok := candidate.(string); ok {
					title = strings.TrimSpace(text)
				}
				break
			}
		}
	}
	if title == "" {
		title = wireTitle
	}
	if title == "" && started != nil {
		if subagentTitle := jsonString(started["title"]); subagentTitle != "" {
			title = "Subagent: " + subagentTitle
		}
	}
	if title == "" && hasStored {
		title = stored.Title
	}
	if title == "" && old != nil && !wasComplete {
		title = jsonString(old["title"])
	}
	if title == "" {
		title = "Tool"
	}
	if complete {
		delete(state.Tools, source)
	} else {
		state.Tools[source] = stableACPToolState{Kind: kind, Title: title}
	}
	fakeTool := map[string]string{"tool": "unknown", "command": "execute", "fileChange": "edit", "fileRead": "read_file", "fileSearch": "file_search", "fileList": "list_files", "search": "search", "plan": "plan", "reasoning": "unknown"}[kind]
	fake := map[string]any{"id": source, "tool": fakeTool}
	if input != nil {
		fake["arguments"] = json.RawMessage(rawInput)
	}
	if failed {
		fake["status"] = "failed"
	}
	output := fields["content"]
	if len(bytes.TrimSpace(output)) == 0 || bytes.Equal(bytes.TrimSpace(output), []byte("null")) {
		output = fields["rawOutput"]
	}
	if (len(bytes.TrimSpace(output)) == 0 || bytes.Equal(bytes.TrimSpace(output), []byte("null"))) && completionPresent {
		output = completed["summary"]
	}
	var images []string
	if len(bytes.TrimSpace(output)) > 0 && !bytes.Equal(bytes.TrimSpace(output), []byte("null")) {
		text, urls, e := stableACPOutput(output, &truncated)
		if e != nil {
			return nil, true, e
		}
		images = urls
		fake["result"] = map[string]any{"content": []any{map[string]any{"type": "text", "text": text}}}
	}
	encoded, e := json.Marshal(fake)
	if e != nil {
		return nil, true, e
	}
	activity, e := codexMCPActivity(encoded, complete)
	if e != nil {
		return nil, true, e
	}
	// A patch can change the visible kind while the saved native kind stays
	// command for a later update.
	if kind != "command" || activity["kind"] != "fileChange" {
		activity["kind"] = kind
	}
	activity["title"], activity["failed"] = title, failed
	if input != nil && inputTruncated {
		activity["arguments"] = formattedInput
		if kind == "command" {
			if target := codexFindActivityString(input, []string{"command", "cmd"}, 0); target != "" {
				activity["display_target"] = compactCodexTarget(target)
			}
		}
		if kind == "fileChange" {
			changes, err := codexMCPFileChangesValue(input, rawInput, 0)
			if err != nil {
				return nil, true, err
			}
			if len(changes) > 0 {
				activity["file_changes"] = changes
			}
		}
	}
	if truncated {
		activity["output_truncated"] = true
	}
	if len(images) > 0 {
		activity["image_urls"] = images
	}
	if kind == "reasoning" {
		delete(activity, "display_target")
	}
	if (kind == "fileRead" || kind == "fileList") && activity["display_target"] == nil && (strings.ContainsAny(title, `/\`) || (filepath.Ext(title) != "" && filepath.Ext(title) != filepath.Base(title))) {
		activity["display_target"] = compactCodexTarget(title)
	}
	delete(activity, "tool_name")
	delete(activity, "mcp_server")
	if !failed {
		activity["detail"] = nil
	} else if _, ok := activity["output"]; !ok {
		activity["detail"] = nil
	}
	toolName := ""
	if m, ok := input.(map[string]any); ok {
		toolName, _ = m["tool_name"].(string)
	}
	if toolName == "" && strings.HasPrefix(wireTitle, "mcp__") {
		toolName = wireTitle
	}
	if toolName = strings.TrimSpace(toolName); toolName != "" {
		if server, tool, ok := strings.Cut(strings.TrimPrefix(toolName, "mcp__"), "__"); strings.HasPrefix(toolName, "mcp__") && ok && server != "" && tool != "" {
			activity["mcp_server"], activity["tool_name"] = server, tool
		} else {
			activity["tool_name"] = toolName
		}
	}
	activities := []map[string]any{activity}
	if completionPresent {
		agentID := jsonString(completed["agentId"])
		if agentID == "" {
			agentID = source
		}
		state.Finished[agentID] = success
		children := make([]string, 0, len(state.Calls[agentID]))
		for child := range state.Calls[agentID] {
			children = append(children, child)
		}
		sort.Strings(children)
		delete(state.Calls, agentID)
		for _, child := range children {
			item := state.Tools[child]
			if item.Kind == "" {
				item = stableACPToolState{Kind: "tool", Title: "Tool"}
			}
			delete(state.Tools, child)
			activities = append(activities, map[string]any{"source_id": child, "kind": item.Kind, "title": item.Title, "detail": nil, "failed": !success, "complete": true})
		}
	}
	return activities, true, nil
}

// ACP applies the text ceiling independently to each content item and then
// again to their joined output. Image references retain their original data.
func truncateACPText(value string, truncated *bool) string {
	value = strings.TrimSpace(value)
	runes := []rune(value)
	if len(runes) > 8000 {
		*truncated = true
		return string(runes[:8000])
	}
	return value
}

func stableACPOutput(raw json.RawMessage, truncated *bool) (string, []string, error) {
	var format func(json.RawMessage) (string, error)
	format = func(raw json.RawMessage) (string, error) {
		raw = bytes.TrimSpace(raw)
		if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
			return "", nil
		}
		if raw[0] == '"' {
			var value string
			if json.Unmarshal(raw, &value) != nil {
				return "", errors.New("invalid ACP tool output")
			}
			return truncateACPText(value, truncated), nil
		}
		if raw[0] == '[' {
			var values []json.RawMessage
			if json.Unmarshal(raw, &values) != nil {
				return "", errors.New("invalid ACP tool output")
			}
			var parts []string
			for _, value := range values {
				if stableACPIsImage(value) {
					continue
				}
				text, err := format(value)
				if err != nil {
					return "", err
				}
				if text != "" {
					parts = append(parts, text)
				}
			}
			return truncateACPText(strings.Join(parts, "\n\n"), truncated), nil
		}
		if raw[0] == '{' {
			var fields map[string]json.RawMessage
			if json.Unmarshal(raw, &fields) != nil || fields == nil {
				return "", errors.New("invalid ACP tool output")
			}
			if jsonString(fields["type"]) == "text" {
				var text string
				if json.Unmarshal(fields["text"], &text) == nil {
					return truncateACPText(text, truncated), nil
				}
			}
			for _, key := range []string{"structuredContent", "content"} {
				if value := bytes.TrimSpace(fields[key]); len(value) > 0 && !bytes.Equal(value, []byte("null")) {
					if key == "content" {
						return format(value)
					}
					pretty, err := codexOrderedJSONUnbounded(value)
					return truncateACPText(pretty, truncated), err
				}
			}
		}
		pretty, err := codexOrderedJSONUnbounded(raw)
		return truncateACPText(pretty, truncated), err
	}
	text, err := format(raw)
	if err != nil {
		return "", nil, err
	}
	var urls []string
	seen := map[string]bool{}
	var collect func(json.RawMessage) error
	collect = func(raw json.RawMessage) error {
		raw = bytes.TrimSpace(raw)
		if len(raw) == 0 {
			return nil
		}
		if raw[0] == '[' {
			var items []json.RawMessage
			if json.Unmarshal(raw, &items) != nil {
				return errors.New("invalid ACP tool output")
			}
			for _, item := range items {
				if err := collect(item); err != nil {
					return err
				}
			}
			return nil
		}
		if raw[0] != '{' {
			return nil
		}
		var fields map[string]json.RawMessage
		if json.Unmarshal(raw, &fields) != nil || fields == nil {
			return errors.New("invalid ACP tool output")
		}
		if stableACPIsImage(raw) {
			url, found := acpFirstString(fields, "imageUrl", "image_url", "url", "uri")
			var source map[string]json.RawMessage
			_ = json.Unmarshal(fields["source"], &source)
			if !found {
				if data, ok := acpFirstString(fields, "data"); ok {
					mime, ok := acpFirstString(fields, "mime", "mimeType", "mime_type")
					if !ok {
						if _, a := fields["mime"]; !a {
							if _, b := fields["mimeType"]; !b {
								if _, c := fields["mime_type"]; !c {
									mime, ok = acpFirstString(source, "media_type")
								}
							}
						}
					}
					if !ok {
						mime = "image/png"
					}
					url, found = "data:"+mime+";base64,"+data, true
				} else if data, ok := acpFirstString(source, "data"); ok {
					mime, ok := acpFirstString(source, "media_type")
					if !ok {
						mime = "image/png"
					}
					url, found = "data:"+mime+";base64,"+data, true
				}
			}
			if found && !seen[url] {
				seen[url] = true
				urls = append(urls, url)
			}
		}
		for _, key := range []string{"content", "attachments", "files", "result"} {
			if value := fields[key]; len(value) > 0 {
				if err := collect(value); err != nil {
					return err
				}
			}
		}
		return nil
	}
	if err := collect(raw); err != nil {
		return "", nil, err
	}
	return text, urls, nil
}

func stableACPIsImage(raw json.RawMessage) bool {
	var fields map[string]json.RawMessage
	if json.Unmarshal(raw, &fields) != nil {
		return false
	}
	kind := jsonString(fields["type"])
	if kind == "image" || kind == "inputImage" {
		return true
	}
	if kind != "file" {
		return false
	}
	mime := ""
	for _, key := range []string{"mime", "mimeType", "mime_type"} {
		if value, ok := fields[key]; ok {
			_ = json.Unmarshal(value, &mime)
			return strings.HasPrefix(mime, "image/")
		}
	}
	var source map[string]json.RawMessage
	_ = json.Unmarshal(fields["source"], &source)
	return strings.HasPrefix(jsonString(source["media_type"]), "image/")
}

// Rust's Option chain selects the first present key before checking its type.
func acpFirstString(fields map[string]json.RawMessage, keys ...string) (string, bool) {
	for _, key := range keys {
		if raw, ok := fields[key]; ok {
			var value *string
			if json.Unmarshal(raw, &value) == nil && value != nil {
				return *value, true
			}
			return "", false
		}
	}
	return "", false
}
