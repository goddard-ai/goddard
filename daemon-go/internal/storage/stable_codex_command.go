package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strconv"
	"strings"
	"unicode"
)

// codexCommandActivity handles ordinary and classified command execution.
// Structured command output and other provider shapes need further projection.
func codexCommandActivity(raw json.RawMessage, complete bool, nowMillis uint64) (map[string]any, map[string]any, error) {
	var item map[string]any
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	if decoder.Decode(&item) != nil || item == nil {
		return nil, nil, errors.New("invalid Codex command activity")
	}
	id, hasID := item["id"].(string)
	command, hasCommand := item["command"].(string)
	if !hasCommand || !hasID || strings.TrimSpace(command) == "" || item["tool"] != nil || item["server"] != nil {
		return nil, nil, errors.New("unsupported Codex command activity shape")
	}
	kind, title := "command", command
	var classified map[string]any
	if actions, ok := item["commandActions"].([]any); ok && len(actions) == 1 {
		if action, ok := actions[0].(map[string]any); ok {
			actionType, _ := action["type"].(string)
			switch actionType {
			case "read":
				kind, title, classified = "fileRead", "Read file", action
			case "listFiles":
				kind, title, classified = "fileList", "List files", action
			case "search":
				kind, title, classified = "fileSearch", "Search files", action
			}
		}
	}
	if classified == nil && item["description"] != nil {
		return nil, nil, errors.New("command description projection is not yet supported")
	}
	var patchChanges []map[string]any
	if classified == nil {
		patchChanges = codexShellPatch(strings.TrimSpace(command))
		if len(patchChanges) > 0 {
			for _, key := range []string{"changes", "fileChanges", "file_changes", "patch", "patchText", "patch_text", "diff", "unifiedDiff", "unified_diff", "path", "filePath", "file_path", "filename", "fileName", "targetFile", "target_file", "notebookPath", "notebook_path", "arguments", "args", "input", "rawInput", "raw_input", "toolInput", "tool_input"} {
				if item[key] != nil {
					return nil, nil, errors.New("additional patch activity metadata is not yet supported")
				}
			}
			kind = "fileChange"
		}
	}
	arguments := map[string]any{"command": command}
	if cwd, ok := item["cwd"]; ok {
		arguments["cwd"] = cwd
	}
	if classified != nil {
		arguments["action"] = classified
	}
	formatted := codexActivityJSON(arguments)
	if strings.HasSuffix(formatted, "\n\n… output truncated") {
		return nil, nil, errors.New("truncated Codex command arguments are not yet supported")
	}
	output, _ := item["aggregatedOutput"].(string)
	var exit *int64
	if number, ok := item["exitCode"].(json.Number); ok {
		if value, err := number.Int64(); err == nil {
			exit = &value
		}
	}
	text := strings.TrimRightFunc(output, unicode.IsSpace)
	if strings.TrimSpace(output) == "" {
		text = ""
	}
	if exit != nil {
		if text != "" {
			text += "\n\n"
		}
		text += fmt.Sprintf("Exit code: %d", *exit)
	}
	text = codexActivityText(text)
	// Rust unwraps structured tool-result envelopes in command output. Do
	// not checkpoint those shapes until that normalization is implemented.
	if text != "" && classified == nil {
		var value any
		if json.Unmarshal([]byte(text), &value) == nil {
			if obj, ok := value.(map[string]any); ok {
				for _, key := range []string{"aggregatedOutput", "structuredContent", "stdout", "stderr", "toolCallId", "tool_call_id", "type", "isError", "is_error"} {
					if _, found := obj[key]; found {
						return nil, nil, errors.New("structured command output is not yet supported")
					}
				}
			}
		}
	}
	status, _ := item["status"].(string)
	success, hasSuccess := item["success"].(bool)
	failed := status == "failed" || (hasSuccess && !success) || item["error"] != nil || (exit != nil && *exit != 0)
	var detail any
	if failed && text != "" {
		for _, line := range strings.Split(text, "\n") {
			if s := strings.TrimSpace(line); s != "" {
				detail = s
				break
			}
		}
	}
	if detail == nil {
		if s, ok := firstString(item, "cwd", "path", "status"); ok {
			detail = s
		}
	}
	activity := map[string]any{"source_id": id, "kind": kind, "title": title, "detail": detail, "failed": failed, "complete": complete}
	if classified == nil {
		activity["arguments"] = strings.TrimSpace(command)
		if len(patchChanges) > 0 {
			activity["file_changes"] = patchChanges
		} else {
			activity["display_target"] = compactCodexTarget(command)
		}
	} else {
		activity["arguments"] = formatted
		var keys []string
		switch kind {
		case "fileRead":
			keys = []string{"filePath", "file_path", "path", "targetFile", "target_file", "notebookPath", "notebook_path"}
		case "fileList":
			keys = []string{"path", "directory", "dir", "root"}
		case "fileSearch":
			keys = []string{"pattern", "query", "regex", "glob"}
		}
		target := codexFindActivityString(arguments, keys, 0)
		if fromItem := codexFindActivityString(item, keys, 0); fromItem != "" {
			target = fromItem
		}
		if target != "" {
			activity["display_target"] = compactCodexTarget(target)
		}
	}
	if text != "" {
		activity["output"] = text
	}
	workStatus := "running"
	if complete {
		if failed {
			workStatus = "failed"
		} else {
			workStatus = "completed"
		}
	}
	var cwd, workOutput, duration, exitCode, control any
	if s, ok := item["cwd"].(string); ok {
		cwd = s
	}
	if output != "" {
		workOutput = output
	}
	if v, ok := item["durationMs"]; ok {
		duration = codexUnsigned(v)
	} else {
		duration = codexUnsigned(item["duration_ms"])
	}
	if exit != nil && *exit >= math.MinInt32 && *exit <= math.MaxInt32 {
		exitCode = *exit
	}
	switch v := item["processId"].(type) {
	case string:
		control = v
	case json.Number:
		control = v.String()
	}
	work := map[string]any{"type": "upsert", "key": map[string]any{"kind": "process", "providerId": id}, "title": command, "detail": nil, "command": command, "cwd": cwd, "output": workOutput, "outputTruncated": false, "startedAtMs": nowMillis, "updatedAtMs": nowMillis, "durationMs": duration, "exitCode": exitCode, "background": false, "canStop": false, "controlId": control, "originActivityId": id, "role": nil, "model": nil, "parentId": nil, "status": workStatus}
	return activity, work, nil
}
func codexUnsigned(value any) any {
	if number, ok := value.(json.Number); ok {
		if n, err := strconv.ParseUint(number.String(), 10, 64); err == nil {
			return n
		}
	}
	return nil
}

func compactCodexTarget(value string) string {
	runes := []rune(strings.Join(strings.Fields(value), " "))
	if len(runes) > 240 {
		runes = append(runes[:239], '…')
	}
	return string(runes)
}

func codexFindActivityString(value any, keys []string, depth int) string {
	if depth > 4 {
		return ""
	}
	switch v := value.(type) {
	case string:
		var nested any
		if json.Unmarshal([]byte(v), &nested) == nil {
			if found := codexFindActivityString(nested, keys, depth+1); found != "" {
				return found
			}
		}
		return strings.TrimSpace(v)
	case []any:
		for _, child := range v {
			if found := codexFindActivityString(child, keys, depth+1); found != "" {
				return found
			}
		}
	case map[string]any:
		for _, key := range keys {
			if s, ok := v[key].(string); ok && strings.TrimSpace(s) != "" {
				return s
			}
			if list, ok := v[key].([]any); ok {
				for _, child := range list {
					if s, ok := child.(string); ok && strings.TrimSpace(s) != "" {
						return s
					}
				}
			}
		}
		for _, key := range []string{"action", "arguments", "args", "input", "params", "rawInput", "raw_input", "toolInput", "tool_input"} {
			if child, ok := v[key]; ok {
				if found := codexFindActivityString(child, keys, depth+1); found != "" {
					return found
				}
			}
		}
	}
	return ""
}
