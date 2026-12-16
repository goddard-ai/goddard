package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"strings"
)

// codexFileChangeActivity projects qualified path, status, diff, and content
// representations. Other shapes fail before the host cursor is acknowledged.
func codexFileChangeActivity(raw json.RawMessage, complete bool) (map[string]any, error) {
	var item map[string]any
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	if decoder.Decode(&item) != nil || item == nil {
		return nil, errors.New("invalid Codex file change")
	}
	for _, key := range []string{"command", "query", "tool", "server", "path", "filePath", "file_path", "filename", "fileName", "targetFile", "target_file", "notebookPath", "notebook_path", "fileChanges", "file_changes", "patch", "patchText", "patch_text", "diff", "unifiedDiff", "unified_diff", "arguments", "args", "input", "rawInput", "raw_input", "toolInput", "tool_input"} {
		if item[key] != nil {
			return nil, errors.New("unsupported Codex file change metadata")
		}
	}
	activity := map[string]any{"source_id": nil, "kind": "fileChange", "title": "File Change", "detail": nil, "failed": false, "complete": complete}
	if id, ok := item["id"].(string); ok {
		activity["source_id"] = id
	}
	status, _ := item["status"].(string)
	success, hasSuccess := item["success"].(bool)
	failed := status == "failed" || (hasSuccess && !success) || item["error"] != nil
	if number, ok := item["exitCode"].(json.Number); ok {
		if code, err := number.Int64(); err == nil && code != 0 {
			failed = true
		}
	}
	activity["failed"] = failed
	value := item["changes"]
	if value == nil {
		return activity, nil
	}
	var rawItem map[string]json.RawMessage
	if json.Unmarshal(raw, &rawItem) != nil {
		return nil, errors.New("invalid Codex file change")
	}
	formatted, err := codexOrderedJSON(rawItem["changes"])
	if err != nil {
		return nil, err
	}
	activity["arguments"] = formatted
	changes, ok := value.([]any)
	if !ok {
		return nil, errors.New("unsupported Codex file changes")
	}
	var projected []map[string]any
	byPath := map[string]int{}
	for _, rawChange := range changes {
		change, ok := rawChange.(map[string]any)
		if !ok {
			return nil, errors.New("unsupported Codex file change entry")
		}
		hunkValue, hasHunkValue := change["structuredPatch"]
		if !hasHunkValue {
			hunkValue = change["structured_patch"]
		}
		hunks, _ := hunkValue.([]any)
		for key := range change {
			switch key {
			case "path", "kind", "type", "diff", "unifiedDiff", "unified_diff", "content", "structuredPatch", "structured_patch":
			case "oldString", "old_string", "oldStr", "old_str", "oldText", "old_text", "oldContent", "old_content", "oldSource", "old_source", "newString", "new_string", "newStr", "new_str", "newText", "new_text", "newContent", "new_content", "newSource", "new_source", "edits":
			default:
				return nil, errors.New("unsupported Codex file change entry metadata")
			}
		}
		path, ok := change["path"].(string)
		path = strings.TrimSpace(path)
		if !ok || path == "" {
			return nil, errors.New("invalid Codex file change path")
		}
		var changeType string
		var hasChangeType bool
		switch kind := change["kind"].(type) {
		case nil:
		case string:
			changeType, hasChangeType = kind, true
		case map[string]any:
			changeType, hasChangeType = kind["type"].(string)
		default:
			return nil, errors.New("unsupported Codex file change kind")
		}
		if !hasChangeType {
			changeType, _ = change["type"].(string)
		}
		var changeStatus string
		switch changeType {
		case "add", "create", "added", "write":
			changeStatus = "added"
		case "delete", "deleted", "remove":
			changeStatus = "deleted"
		case "update", "edit", "modify", "modified":
			changeStatus = "modified"
		}
		row := map[string]any{"path": path}
		if changeStatus != "" {
			row["status"] = changeStatus
		}
		// Rust prefers content for additions and deletions, and otherwise uses
		// the first string-valued diff alias. A content-only write is rendered
		// as an addition without changing its unknown status.
		var diff string
		var found bool
		if changeStatus == "added" || changeStatus == "deleted" {
			diff, found = change["content"].(string)
		}
		if !found {
			for _, key := range []string{"diff", "unifiedDiff", "unified_diff"} {
				if diff, found = change[key].(string); found {
					break
				}
			}
		}
		old, oldOK := firstString(change, "oldString", "old_string", "oldStr", "old_str", "oldText", "old_text", "oldContent", "old_content", "oldSource", "old_source")
		newText, newOK := firstString(change, "newString", "new_string", "newStr", "new_str", "newText", "new_text", "newContent", "new_content", "newSource", "new_source")
		edits, editsOK := change["edits"].([]any)
		var body string
		var additions, deletions uint64
		var present bool
		if len(hunks) > 0 {
			body, additions, deletions, present = codexStructuredPatch(hunks)
		} else if found {
			body, additions, deletions, present = codexFileDiff(diff, changeStatus)
		} else if oldOK && newOK {
			body, additions, deletions, present, err = codexReplacementDiff(old, newText)
			if err != nil {
				return nil, err
			}
		} else if editsOK {
			body, additions, deletions, present, err = codexEditsDiff(edits)
			if err != nil {
				return nil, err
			}
		} else if content, ok := change["content"].(string); ok {
			body, additions, deletions, present = codexFileDiff(content, "added")
		}
		if present {
			row["diff"], row["additions"], row["deletions"] = body, additions, deletions
		}

		if index, exists := byPath[path]; exists {
			previous := projected[index]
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
			if text, ok := row["diff"].(string); ok {
				if old, ok := previous["diff"].(string); ok {
					previous["diff"] = old + text
				} else {
					previous["diff"] = text
				}
			}
		} else {
			byPath[path] = len(projected)
			projected = append(projected, row)
		}
	}
	if len(projected) > 0 {
		activity["file_changes"] = projected
	}
	return activity, nil
}

// codexStructuredPatch retains hunk positions and counts lines beyond the
// display limit, matching the Rust activity representation.
func codexStructuredPatch(hunks []any) (string, uint64, uint64, bool) {
	var b strings.Builder
	var additions, deletions uint64
	rendered := 0
	for _, raw := range hunks {
		hunk, ok := raw.(map[string]any)
		if !ok {
			continue
		}
		lines, ok := hunk["lines"].([]any)
		if !ok {
			continue
		}
		number := func(fallback uint64, keys ...string) uint64 {
			for _, key := range keys {
				if value, ok := hunk[key].(json.Number); ok {
					if parsed, err := strconv.ParseUint(string(value), 10, 64); err == nil {
						return parsed
					}
				}
			}
			return fallback
		}
		if rendered < 1000 {
			fmt.Fprintf(&b, "@@ -%d,%d +%d,%d @@\n", number(1, "oldStart", "old_start"), number(uint64(len(lines)), "oldLines", "old_lines"), number(1, "newStart", "new_start"), number(uint64(len(lines)), "newLines", "new_lines"))
		}
		for _, value := range lines {
			line, ok := value.(string)
			if !ok {
				continue
			}
			if strings.HasPrefix(line, "+") {
				additions++
			} else if strings.HasPrefix(line, "-") {
				deletions++
			}
			if rendered < 1000 {
				b.WriteString(line)
				b.WriteByte('\n')
				rendered++
			}
		}
	}
	return b.String(), additions, deletions, b.Len() > 0
}

func codexDiffLines(text string) []string {
	if text == "" {
		return nil
	}
	lines := strings.Split(text, "\n")
	if lines[len(lines)-1] == "" {
		lines = lines[:len(lines)-1]
	}
	for i := range lines {
		lines[i] = strings.TrimSuffix(lines[i], "\r")
	}
	return lines
}
func codexFileDiff(diff, status string) (string, uint64, uint64, bool) {
	lines := codexDiffLines(diff)
	var b strings.Builder
	var additions, deletions uint64
	if status == "added" || status == "deleted" {
		if len(lines) == 0 {
			return "", 0, 0, false
		}
		marker := "+"
		if status == "added" {
			additions = uint64(len(lines))
			fmt.Fprintf(&b, "@@ -0,0 +1,%d @@\n", len(lines))
		} else {
			marker = "-"
			deletions = uint64(len(lines))
			fmt.Fprintf(&b, "@@ -1,%d +0,0 @@\n", len(lines))
		}
		for i, line := range lines {
			if i >= 1000 {
				break
			}
			b.WriteString(marker)
			b.WriteString(line)
			b.WriteByte('\n')
		}
		return b.String(), additions, deletions, true
	}
	hasHunk := false
	for _, line := range lines {
		if strings.HasPrefix(line, "@@") {
			hasHunk = true
			break
		}
	}
	inHunk := !hasHunk
	if inHunk {
		b.WriteString("@@\n")
	}
	rendered := 0
	for _, line := range lines {
		if !inHunk {
			if !strings.HasPrefix(line, "@@") {
				continue
			}
			inHunk = true
		} else if strings.HasPrefix(line, "+") {
			additions++
		} else if strings.HasPrefix(line, "-") {
			deletions++
		}
		if rendered < 1000 {
			b.WriteString(line)
			b.WriteByte('\n')
			rendered++
		}
	}
	return b.String(), additions, deletions, b.Len() > 0
}
