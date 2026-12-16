package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"unicode"
)

// codexMCPActivity projects qualified native MCP tool activity and preserves
// fences around file metadata that still needs a source-compatible merge.
func codexMCPActivity(raw json.RawMessage, complete bool) (map[string]any, error) {
	var item map[string]any
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	if decoder.Decode(&item) != nil || item == nil {
		return nil, errors.New("invalid Codex MCP activity")
	}
	var rawItem map[string]json.RawMessage
	if json.Unmarshal(raw, &rawItem) != nil {
		return nil, errors.New("invalid Codex MCP activity")
	}
	tool, hasTool := item["tool"].(string)
	name := tool
	if _, exists := item["tool"]; !exists {
		name, _ = item["name"].(string)
	}
	leaf := strings.ToLower(strings.TrimSpace(name))
	leaf = strings.NewReplacer("-", "_", " ", "_").Replace(leaf)
	parts := strings.Split(leaf, "__")
	leaf = parts[len(parts)-1]
	if i := strings.LastIndexAny(leaf, ":./"); i >= 0 {
		leaf = leaf[i+1:]
	}
	leaf = strings.ReplaceAll(leaf, "_", "")
	kind := "tool"
	switch {
	case oneOf(leaf, "applypatch", "create", "createfile", "delete", "deletefile", "edit", "filechange", "fileedit", "editfile", "move", "movefile", "multiedit", "notebookedit", "patch", "rename", "renamefile", "replace", "savefile", "strreplace", "write", "writefile"):
		kind = "fileChange"
	case oneOf(leaf, "bash", "command", "execute", "executecommand", "commandexecution", "runcommand", "runterminalcommand", "shell", "shellcommand", "terminal"):
		kind = "command"
	case oneOf(leaf, "todo", "todowrite", "updateplan", "plan"):
		kind = "plan"
	case oneOf(leaf, "search", "searchtool", "webfetch", "websearch"):
		kind = "search"
	case oneOf(leaf, "read", "fileread", "readfile", "readtextfile", "viewfile"):
		kind = "fileRead"
	case oneOf(leaf, "filesearch", "find", "findfiles", "glob", "grep", "ripgrep", "searchfiles", "searchinfiles"):
		kind = "fileSearch"
	case oneOf(leaf, "directorylist", "filelist", "list", "listdirectory", "listfiles", "ls", "readdir"):
		kind = "fileList"
	}

	title := "Mcp Tool Call"
	if hasTool {
		title = codexSplitCamel(tool)
	}
	if args, ok := item["arguments"].(map[string]any); ok {
		if value, ok := args["title"].(string); ok && strings.TrimSpace(value) != "" {
			title = strings.TrimSpace(value)
		}
	}
	var translation map[string]any
	if command, ok := item["command"].(string); ok {
		title = command
	} else if query, ok := item["query"].(string); ok && strings.TrimSpace(query) != "" {
		title, translation = codexSearchTitle(item)
	}
	activity := map[string]any{"source_id": nil, "kind": kind, "title": title, "detail": nil, "failed": false, "complete": complete}
	if translation != nil {
		activity["title_i18n"] = translation
	}
	if id, ok := item["id"].(string); ok {
		activity["source_id"] = id
	}
	if trimmed := strings.TrimSpace(tool); trimmed != "" {
		if server, leaf, ok := strings.Cut(strings.TrimPrefix(trimmed, "mcp__"), "__"); strings.HasPrefix(trimmed, "mcp__") && ok && server != "" && leaf != "" {
			activity["mcp_server"], activity["tool_name"] = server, leaf
		} else {
			activity["tool_name"] = trimmed
		}
	}
	if server, ok := item["server"].(string); ok && strings.TrimSpace(server) != "" {
		activity["mcp_server"] = strings.TrimSpace(server)
	}
	if arguments, ok := item["arguments"]; ok && arguments != nil {
		formatted, err := codexOrderedJSON(rawItem["arguments"])
		if err != nil {
			return nil, err
		}
		activity["arguments"] = formatted
	}
	var targetKeys []string
	switch kind {
	case "tool":
		targetKeys = []string{"title"}
	case "command":
		targetKeys = []string{"command", "cmd"}
	case "fileRead":
		targetKeys = []string{"filePath", "file_path", "path", "targetFile", "target_file", "notebookPath", "notebook_path"}
	case "fileSearch":
		targetKeys = []string{"pattern", "query", "regex", "glob"}
	case "fileList":
		targetKeys = []string{"path", "directory", "dir", "root"}
	case "search":
		targetKeys = []string{"query", "queries"}
	}
	var target string
	if kind == "fileChange" {
		changes, err := codexMCPDirectFileChanges(item, rawItem["arguments"])
		if err != nil {
			return nil, err
		}
		if len(changes) > 0 {
			activity["file_changes"] = changes
		}
	}
	var patchChanges []map[string]any
	if kind == "command" {
		if formatted, ok := activity["arguments"].(string); ok {
			command := normalizeCodexMCPCommand(formatted)
			if command == "" {
				delete(activity, "arguments")
			} else {
				patchChanges = codexShellPatch(command)
				if len(patchChanges) > 0 {
					if !codexMCPPatchSourceSafe(item) {
						return nil, errors.New("additional Codex MCP patch metadata is not yet supported")
					}
					if source, ok := item["arguments"].(string); ok {
						if json.Valid([]byte(source)) {
							return nil, errors.New("nested Codex MCP patch metadata is not yet supported")
						}
						if sourceChanges := codexParsePatch(source); len(sourceChanges) > 0 {
							patchChanges = sourceChanges
						}
					}
				}
				activity["arguments"] = command
				target = command
			}
		}
		if desc := codexFindActivityString(item["arguments"], []string{"description"}, 0); desc != "" {
			activity["display_description"] = compactCodexTarget(desc)
		}
		if desc := codexFindActivityString(item, []string{"description"}, 0); desc != "" {
			activity["display_description"] = compactCodexTarget(desc)
		}
	}
	if len(patchChanges) > 0 {
		kind = "fileChange"
		activity["kind"] = kind
		activity["file_changes"] = patchChanges
		delete(activity, "display_description")
		targetKeys = nil
		target = ""
	}
	if len(targetKeys) > 0 {
		if kind != "command" {
			target = codexFindActivityString(item["arguments"], targetKeys, 0)
		}
		if fromItem := codexFindActivityString(item, targetKeys, 0); fromItem != "" {
			target = fromItem
		}
	}
	if target == "" && (kind == "fileRead" || kind == "fileList") && (strings.ContainsAny(title, `/\`) || (filepath.Ext(title) != "" && filepath.Ext(title) != filepath.Base(title))) {
		target = title
	}
	if target != "" {
		activity["display_target"] = compactCodexTarget(target)
	}
	status, _ := item["status"].(string)
	success, hasSuccess := item["success"].(bool)
	failed := status == "failed" || (hasSuccess && !success) || item["error"] != nil
	if exit, ok := item["exitCode"].(json.Number); ok {
		if n, err := exit.Int64(); err == nil && n != 0 {
			failed = true
		}
	}
	activity["failed"] = failed
	var output string
	var hasErrorMessage bool
	if failure, ok := item["error"].(map[string]any); ok {
		output, hasErrorMessage = failure["message"].(string)
	}
	if result, ok := item["result"].(map[string]any); ok {
		var rawResult map[string]json.RawMessage
		if json.Unmarshal(rawItem["result"], &rawResult) != nil {
			return nil, errors.New("invalid Codex MCP result")
		}
		structured, hasStructured := result["structuredContent"]
		hasStructured = hasStructured && structured != nil
		var images []string
		if content, ok := result["content"].([]any); ok {
			var text []string
			var rawContent []json.RawMessage
			if json.Unmarshal(rawResult["content"], &rawContent) != nil || len(rawContent) != len(content) {
				return nil, errors.New("invalid Codex MCP content")
			}
			for index, entry := range content {
				value, _ := entry.(map[string]any)
				kind, _ := value["type"].(string)
				if kind == "image" || kind == "inputImage" {
					url, found := firstPresentString(value, "imageUrl", "image_url", "url")
					if !found {
						if data, ok := value["data"].(string); ok {
							mime, ok := firstPresentString(value, "mimeType", "mime_type")
							if !ok {
								mime = "image/png"
							}
							url = "data:" + mime + ";base64," + data
							found = true
						}
					}
					if found {
						images = append(images, url)
					}
					continue
				}
				if kind == "text" {
					if s, ok := value["text"].(string); ok {
						text = append(text, s)
					}
				} else {
					formatted, err := codexOrderedJSON(rawContent[index])
					if err != nil {
						return nil, err
					}
					text = append(text, formatted)
				}
			}
			if !hasErrorMessage && !hasStructured {
				output = strings.Join(text, "\n\n")
			}
		}
		if len(images) > 0 {
			activity["image_urls"] = images
		}
		if hasStructured && !hasErrorMessage {
			var err error
			output, err = codexOrderedJSON(rawResult["structuredContent"])
			if err != nil {
				return nil, err
			}
		}
	}
	output = codexActivityText(output)
	detailOutput := output
	if kind == "command" || kind == "fileChange" {
		output = normalizeStableCommandOutput(output)
	}
	if output != "" {
		activity["output"] = output
	}
	if failed && detailOutput != "" {
		for _, line := range strings.Split(detailOutput, "\n") {
			if s := strings.TrimSpace(line); s != "" {
				activity["detail"] = s
				break
			}
		}
	}
	if activity["detail"] == nil {
		if s, ok := firstString(item, "cwd", "path", "status"); ok {
			activity["detail"] = s
		}
	}
	return activity, nil
}

// Project file inputs in the same source order and depth as Rust.
func codexMCPDirectFileChanges(item map[string]any, rawArgs json.RawMessage) ([]map[string]any, error) {
	for _, key := range []string{"changes", "fileChanges", "file_changes", "patch", "patchText", "patch_text", "diff", "unifiedDiff", "unified_diff", "path", "filePath", "file_path", "filename", "fileName", "targetFile", "target_file", "notebookPath", "notebook_path", "args", "input", "rawInput", "raw_input", "toolInput", "tool_input"} {
		if item[key] != nil {
			return nil, errors.New("additional Codex MCP file metadata is not yet supported")
		}
	}
	if item["arguments"] == nil {
		return nil, nil
	}
	var initial []map[string]any
	var err error
	formatted := ""
	if len(rawArgs) > 0 {
		formatted, err = codexOrderedJSON(rawArgs)
		if err != nil {
			return nil, err
		}
	}
	if strings.HasSuffix(formatted, "\n\n… output truncated") {
		initial = codexParsePatch(formatted)
	} else {
		initial, err = codexMCPFileChangesValue(item["arguments"], rawArgs, 0)
		if err != nil {
			return nil, err
		}
	}
	source, err := codexMCPFileChangesValue(item["arguments"], rawArgs, 1)
	if err != nil {
		return nil, err
	}
	if len(source) > 0 {
		return source, nil
	}
	return initial, nil
}

// Rust first extracts from arguments, then from the full event, where the
// arguments are one level deeper. A nonempty second extraction replaces it.
func codexMCPFileChangesValue(value any, rawArgs json.RawMessage, depth int) ([]map[string]any, error) {
	if depth > 4 || value == nil {
		return nil, nil
	}
	switch v := value.(type) {
	case string:
		if json.Valid([]byte(v)) {
			var nested any
			decoder := json.NewDecoder(strings.NewReader(v))
			decoder.UseNumber()
			if decoder.Decode(&nested) == nil {
				return codexMCPFileChangesValue(nested, json.RawMessage(v), depth+1)
			}
		}
		return codexParsePatch(v), nil
	case []any:
		var rawEntries []json.RawMessage
		if json.Unmarshal(rawArgs, &rawEntries) != nil || len(rawEntries) != len(v) {
			return nil, errors.New("invalid nested Codex MCP array")
		}
		return codexMCPFileChangesArray(v, rawEntries, depth)
	case map[string]any:
	default:
		return nil, nil
	}
	args := value.(map[string]any)
	paths := []string{"path", "filePath", "file_path", "filename", "fileName", "targetFile", "target_file", "notebookPath", "notebook_path"}
	path, found := firstString(args, paths...)
	change := make(map[string]any)
	for key, value := range args {
		switch key {
		case "path", "filePath", "file_path", "filename", "fileName", "targetFile", "target_file", "notebookPath", "notebook_path", "title", "description":
		case "changes", "fileChanges", "file_changes", "patch", "patchText", "patch_text", "arguments", "args", "input", "rawInput", "raw_input", "toolInput", "tool_input":
		case "kind", "type", "diff", "unifiedDiff", "unified_diff", "content", "structuredPatch", "structured_patch", "oldString", "old_string", "oldStr", "old_str", "oldText", "old_text", "oldContent", "old_content", "oldSource", "old_source", "newString", "new_string", "newStr", "new_str", "newText", "new_text", "newContent", "new_content", "newSource", "new_source", "edits":
			change[key] = value
		default:
			return nil, errors.New("nested Codex MCP file metadata is not yet supported")
		}
	}
	var changes []map[string]any
	for _, key := range []string{"changes", "fileChanges", "file_changes"} {
		collection, exists := args[key]
		if !exists || collection == nil {
			continue
		}
		if _, ok := collection.(map[string]any); ok {
			var rawFields map[string]json.RawMessage
			if json.Unmarshal(rawArgs, &rawFields) != nil {
				return nil, errors.New("mapped Codex MCP file changes require original order")
			}
			entries, err := codexOrderedObjectEntries(rawFields[key])
			if err != nil {
				return nil, err
			}
			for _, entry := range entries {
				var fields map[string]any
				decoder := json.NewDecoder(bytes.NewReader(entry.value))
				decoder.UseNumber()
				if decoder.Decode(&fields) != nil || fields == nil {
					continue
				}
				path, found := firstString(fields, paths...)
				if !found {
					path = entry.key
				}
				if strings.TrimSpace(path) == "" {
					continue
				}
				filtered := map[string]any{"path": path}
				for _, name := range []string{"kind", "type", "diff", "unifiedDiff", "unified_diff", "content", "structuredPatch", "structured_patch", "oldString", "old_string", "oldStr", "old_str", "oldText", "old_text", "oldContent", "old_content", "oldSource", "old_source", "newString", "new_string", "newStr", "new_str", "newText", "new_text", "newContent", "new_content", "newSource", "new_source", "edits"} {
					if value, exists := fields[name]; exists {
						filtered[name] = value
					}
				}
				rows, err := codexMCPDirectFileChanges(map[string]any{"arguments": filtered}, nil)
				if err != nil {
					return nil, err
				}
				changes = codexMergeFileChanges(changes, rows)
			}
			continue
		}
		entries, ok := collection.([]any)
		if !ok {
			continue
		}
		var rawFields map[string]json.RawMessage
		var rawEntries []json.RawMessage
		if json.Unmarshal(rawArgs, &rawFields) != nil || json.Unmarshal(rawFields[key], &rawEntries) != nil || len(rawEntries) != len(entries) {
			return nil, errors.New("invalid Codex MCP file changes")
		}
		rows, err := codexMCPFileChangesArray(entries, rawEntries, depth)
		if err != nil {
			return nil, err
		}
		changes = codexMergeFileChanges(changes, rows)
	}
	for _, key := range []string{"patch", "patchText", "patch_text"} {
		if patch, ok := args[key].(string); ok {
			changes = codexMergeFileChanges(changes, codexParsePatch(patch))
		}
	}
	if !found || strings.TrimSpace(path) == "" {
		for _, key := range []string{"diff", "unifiedDiff", "unified_diff"} {
			if patch, ok := args[key].(string); ok {
				changes = codexMergeFileChanges(changes, codexParsePatch(patch))
			}
		}
	} else {
		change["path"] = path
		raw, err := json.Marshal(map[string]any{"changes": []any{change}})
		if err != nil {
			return nil, err
		}
		activity, err := codexFileChangeActivity(raw, true)
		if err != nil {
			return nil, err
		}
		structured, _ := activity["file_changes"].([]map[string]any)
		changes = codexMergeFileChanges(changes, structured)
	}
	if depth < 4 {
		var rawFields map[string]json.RawMessage
		if len(rawArgs) > 0 && json.Unmarshal(rawArgs, &rawFields) != nil {
			return nil, errors.New("invalid nested Codex MCP metadata")
		}
		for _, key := range []string{"arguments", "args", "input", "rawInput", "raw_input", "toolInput", "tool_input"} {
			if nested, exists := args[key]; exists && nested != nil {
				rows, err := codexMCPFileChangesValue(nested, rawFields[key], depth+1)
				if err != nil {
					return nil, err
				}
				changes = codexMergeFileChanges(changes, rows)
			}
		}
	}
	return changes, nil
}

// Array elements with a structured path are projected directly; other values
// recurse one level, as in Rust's file-change extractor.
func codexMCPFileChangesArray(values []any, raw []json.RawMessage, depth int) ([]map[string]any, error) {
	var changes []map[string]any
	paths := []string{"path", "filePath", "file_path", "filename", "fileName", "targetFile", "target_file", "notebookPath", "notebook_path"}
	for i, value := range values {
		if fields, ok := value.(map[string]any); ok {
			if path, found := firstString(fields, paths...); found && strings.TrimSpace(path) != "" {
				filtered := map[string]any{"path": path}
				for _, name := range []string{"kind", "type", "diff", "unifiedDiff", "unified_diff", "content", "structuredPatch", "structured_patch", "oldString", "old_string", "oldStr", "old_str", "oldText", "old_text", "oldContent", "old_content", "oldSource", "old_source", "newString", "new_string", "newStr", "new_str", "newText", "new_text", "newContent", "new_content", "newSource", "new_source", "edits"} {
					if v, exists := fields[name]; exists {
						filtered[name] = v
					}
				}
				rows, err := codexMCPDirectFileChanges(map[string]any{"arguments": filtered}, nil)
				if err != nil {
					return nil, err
				}
				changes = codexMergeFileChanges(changes, rows)
				continue
			}
		}
		rows, err := codexMCPFileChangesValue(value, raw[i], depth+1)
		if err != nil {
			return nil, err
		}
		changes = codexMergeFileChanges(changes, rows)
	}
	return changes, nil
}

// Rust merges changes in encounter order, combining counts and diff bodies
// for the same path while retaining the first known status.
func codexMergeFileChanges(existing, incoming []map[string]any) []map[string]any {
	for _, row := range incoming {
		var previous map[string]any
		for _, candidate := range existing {
			if candidate["path"] == row["path"] {
				previous = candidate
				break
			}
		}
		if previous == nil {
			existing = append(existing, row)
			continue
		}
		for _, key := range []string{"additions", "deletions"} {
			if n, ok := row[key].(uint64); ok {
				if old, ok := previous[key].(uint64); ok {
					previous[key] = old + n
				} else {
					previous[key] = n
				}
			}
		}
		if previous["status"] == nil && row["status"] != nil {
			previous["status"] = row["status"]
		}
		if diff, ok := row["diff"].(string); ok {
			if old, ok := previous["diff"].(string); ok {
				previous["diff"] = old + diff
			} else {
				previous["diff"] = diff
			}
		}
	}
	return existing
}

// Additional nested file metadata can override the patch in Rust's source
// projection; keep those shapes fenced until they are projected too.
func codexMCPPatchSourceSafe(item map[string]any) bool {
	for _, key := range []string{"changes", "fileChanges", "file_changes", "patch", "patchText", "patch_text", "diff", "unifiedDiff", "unified_diff", "path", "filePath", "file_path", "filename", "fileName", "targetFile", "target_file", "notebookPath", "notebook_path", "args", "input", "rawInput", "raw_input", "toolInput", "tool_input"} {
		if item[key] != nil {
			return false
		}
	}
	switch args := item["arguments"].(type) {
	case string:
		return true
	case map[string]any:
		for key := range args {
			if key != "command" && key != "cmd" && key != "script" && key != "title" && key != "description" {
				return false
			}
		}
		return true
	default:
		return false
	}
}

// Rust unwraps command-shaped arguments before persisting activity metadata.
func normalizeCodexMCPCommand(formatted string) string {
	formatted = strings.TrimSpace(formatted)
	if formatted == "" {
		return ""
	}
	var value any
	if json.Unmarshal([]byte(formatted), &value) != nil {
		return formatted
	}
	switch v := value.(type) {
	case string:
		return strings.TrimSpace(v)
	case []any:
		parts := make([]string, 0, len(v))
		for _, part := range v {
			s, ok := part.(string)
			if !ok {
				return formatted
			}
			parts = append(parts, s)
		}
		return strings.TrimSpace(strings.Join(parts, " "))
	case map[string]any:
		return strings.TrimSpace(codexFindActivityString(v, []string{"command", "cmd", "script"}, 0))
	default:
		return formatted
	}
}

func firstString(m map[string]any, keys ...string) (string, bool) {
	for _, key := range keys {
		if s, ok := m[key].(string); ok {
			return s, true
		}
	}
	return "", false
}
func firstPresentString(m map[string]any, keys ...string) (string, bool) {
	for _, key := range keys {
		if value, exists := m[key]; exists {
			s, ok := value.(string)
			return s, ok
		}
	}
	return "", false
}
func codexActivityText(s string) string {
	runes := []rune(strings.TrimSpace(s))
	if len(runes) > 8000 {
		return string(runes[:8000]) + "\n\n… output truncated"
	}
	return string(runes)
}
func codexActivityJSON(value any) string {
	var b bytes.Buffer
	e := json.NewEncoder(&b)
	e.SetEscapeHTML(false)
	e.SetIndent("", "  ")
	if e.Encode(value) != nil {
		return ""
	}
	return codexActivityText(b.String())
}
func codexSplitCamel(value string) string {
	var b strings.Builder
	for i, r := range value {
		if r == '_' || r == '-' {
			if !strings.HasSuffix(b.String(), " ") {
				b.WriteByte(' ')
			}
			continue
		}
		if i > 0 && r >= 'A' && r <= 'Z' {
			b.WriteByte(' ')
		}
		b.WriteRune(r)
	}
	runes := []rune(b.String())
	if len(runes) == 0 {
		return "Activity"
	}
	runes[0] = unicode.ToUpper(runes[0])
	return string(runes)
}

// projectStableActivity updates a source-correlated row without moving it
// across transcript boundaries. The client event keeps its own event ID.
func projectStableActivity(blocks []map[string]json.RawMessage, messageCount int, turnID string, activity map[string]any) ([]map[string]json.RawMessage, error) {
	encoded, err := json.Marshal(activity)
	if err != nil {
		return nil, err
	}
	var next map[string]json.RawMessage
	if err = json.Unmarshal(encoded, &next); err != nil {
		return nil, err
	}
	source, hasSource := activity["source_id"].(string)
	var last []map[string]json.RawMessage
	for i, block := range blocks {
		items, err := stableBlockActivities(block)
		if err != nil {
			return nil, err
		}
		for j, item := range items {
			if jsonString(item["id"]) == activity["id"] {
				return nil, errors.New("duplicate projected activity identity")
			}
			if hasSource && jsonString(block["turn_id"]) == turnID && len(item["source_id"]) > 0 && !bytes.Equal(bytes.TrimSpace(item["source_id"]), []byte("null")) && jsonString(item["source_id"]) == source {
				next["id"] = item["id"]
				items[j] = next
				stableSetBlockActivities(block, items)
				return blocks, nil
			}
		}
		if i == len(blocks)-1 {
			last = items
		}
	}
	if len(blocks) > 0 {
		block := blocks[len(blocks)-1]
		var after uint64
		if json.Unmarshal(block["after_message"], &after) != nil {
			return nil, errors.New("invalid transcript boundary")
		}
		if jsonString(block["turn_id"]) == turnID && after == uint64(messageCount) {
			stableSetBlockActivities(block, append(last, next))
			return blocks, nil
		}
	}
	block := map[string]json.RawMessage{}
	block["after_message"], _ = json.Marshal(messageCount)
	block["turn_id"], _ = json.Marshal(turnID)
	stableSetBlockActivities(block, []map[string]json.RawMessage{next})
	return append(blocks, block), nil
}
