package storage

import "strings"

// codexShellPatch follows the existing activity parser: an apply_patch command
// without a recognizable file section remains a command activity.
func codexShellPatch(command string) []map[string]any {
	if !strings.Contains(command, "apply_patch") {
		return nil
	}
	start := strings.Index(command, "*** Begin Patch")
	if start < 0 {
		return nil
	}
	patch := command[start:]
	if end := strings.Index(patch, "*** End Patch"); end >= 0 {
		patch = patch[:end+len("*** End Patch")]
	}
	return codexParsePatch(patch)
}

func codexParsePatch(patch string) []map[string]any {
	type pendingChange struct {
		path, status         string
		additions, deletions uint64
		active               bool
		body                 strings.Builder
		rendered             int
	}
	var pending *pendingChange
	var result []map[string]any
	byPath := map[string]int{}
	finish := func() {
		if pending == nil || pending.path == "" || pending.path == "/dev/null" {
			pending = nil
			return
		}
		row := map[string]any{"path": pending.path, "additions": pending.additions, "deletions": pending.deletions}
		if pending.status != "" {
			row["status"] = pending.status
		}
		if pending.body.Len() > 0 {
			row["diff"] = pending.body.String()
		}
		if index, ok := byPath[pending.path]; ok {
			old := result[index]
			old["additions"] = old["additions"].(uint64) + pending.additions
			old["deletions"] = old["deletions"].(uint64) + pending.deletions
			if old["status"] == nil && row["status"] != nil {
				old["status"] = row["status"]
			}
			if diff, ok := row["diff"].(string); ok {
				if before, ok := old["diff"].(string); ok {
					old["diff"] = before + diff
				} else {
					old["diff"] = diff
				}
			}
		} else {
			byPath[pending.path] = len(result)
			result = append(result, row)
		}
		pending = nil
	}
	keep := func(line string) {
		if pending.rendered < 1000 {
			pending.rendered++
			pending.body.WriteString(line)
			pending.body.WriteByte('\n')
		}
	}
	cleanPath := func(path string) string {
		path = strings.Trim(strings.TrimSpace(path), `"`)
		if result, ok := strings.CutPrefix(path, "a/"); ok {
			return result
		}
		return strings.TrimPrefix(path, "b/")
	}
	for _, line := range codexDiffLines(patch) {
		found := false
		for _, marker := range []struct{ prefix, status string }{{"*** Update File: ", "modified"}, {"*** Add File: ", "added"}, {"*** Delete File: ", "deleted"}} {
			if path, ok := strings.CutPrefix(line, marker.prefix); ok {
				finish()
				pending = &pendingChange{path: strings.TrimSpace(path), status: marker.status, active: true}
				found = true
				break
			}
		}
		if found {
			continue
		}
		if path, ok := strings.CutPrefix(line, "*** Move to: "); ok {
			if pending != nil {
				pending.path = strings.TrimSpace(path)
			}
			continue
		}
		if paths, ok := strings.CutPrefix(line, "diff --git "); ok {
			finish()
			fields := strings.Fields(paths)
			path := ""
			if len(fields) > 0 {
				path = cleanPath(fields[len(fields)-1])
			}
			pending = &pendingChange{path: path}
			continue
		}
		if strings.HasPrefix(line, "@@") {
			if pending != nil {
				pending.active = true
				keep(line)
			}
			continue
		}
		if pending != nil && !pending.active {
			if strings.HasPrefix(line, "new file mode ") {
				pending.status = "added"
			} else if strings.HasPrefix(line, "deleted file mode ") {
				pending.status = "deleted"
			}
		}
		if pending == nil || !pending.active {
			if path, ok := strings.CutPrefix(line, "+++ "); ok {
				path = cleanPath(path)
				if path != "/dev/null" {
					if pending == nil {
						pending = &pendingChange{}
					}
					pending.path = path
				}
				continue
			}
		}
		if pending == nil || !pending.active {
			continue
		}
		if strings.HasPrefix(line, "+") {
			pending.additions++
		} else if strings.HasPrefix(line, "-") {
			pending.deletions++
		} else if !strings.HasPrefix(line, " ") && line != "" && !strings.HasPrefix(line, `\`) {
			continue
		}
		keep(line)
	}
	finish()
	return result
}
