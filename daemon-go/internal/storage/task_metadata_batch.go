package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"math"
	"path/filepath"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// TaskMetadataUpdate binds a decoded edit to its target session.
type TaskMetadataUpdate struct {
	SessionID string
	Edit      TaskMetadataEdit
}

// TaskMetadataContext is a detached snapshot. Employee includes retired
// employees; the caller supplies the Boss project identity and time source.
type TaskMetadataContext struct {
	Sessions      []map[string]json.RawMessage
	ProjectPaths  map[string]string
	Employees     map[string]bool
	BossProjectID string
	Agent         bool
	Now           func() uint64
}

// TaskMetadataBatch is a proposed live-state mutation. No state is changed
// until the host persists and publishes it, handles removals and cleanup,
// projects replies, and coordinates all concurrent state owners.
type TaskMetadataBatch struct {
	Sessions      []map[string]json.RawMessage
	SavedIDs      []string
	NewlyArchived []string
	CascadedIDs   []string
}

func metadataString(fields map[string]json.RawMessage, key string) string {
	var v string
	_ = json.Unmarshal(fields[key], &v)
	return v
}
func metadataBool(fields map[string]json.RawMessage, key string) bool {
	var v bool
	_ = json.Unmarshal(fields[key], &v)
	return v
}
func metadataPresent(fields map[string]json.RawMessage, key string) bool {
	raw := bytes.TrimSpace(fields[key])
	return len(raw) > 0 && !bytes.Equal(raw, []byte("null"))
}
func metadataUint(fields map[string]json.RawMessage, key string) (uint64, error) {
	raw := fields[key]
	if len(raw) == 0 {
		return 0, nil
	}
	var v uint64
	if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &v) != nil {
		return 0, errors.New("invalid " + key)
	}
	return v, nil
}

// Rust Path equality compares components: repeated separators and interior
// dots are ignored, but parent components are not resolved against the disk.
func metadataPathComponents(path string) []string {
	volume := filepath.VolumeName(path)
	rest := filepath.ToSlash(path[len(volume):])
	parts := []string{}
	if volume != "" {
		parts = append(parts, volume)
	}
	if strings.HasPrefix(rest, "/") {
		parts = append(parts, "/")
	}
	first := true
	for _, part := range strings.Split(rest, "/") {
		if part == "" {
			continue
		}
		if part == "." {
			if first && !strings.HasPrefix(rest, "/") {
				parts = append(parts, part)
			}
			first = false
			continue
		}
		parts = append(parts, part)
		first = false
	}
	return parts
}

// PlanTaskMetadataBatch implements the Rust command's validation-before-edit,
// revision/timestamp rules, and archive side-chat cascade on a snapshot.
// Workspace targets must already have detail loaded before host persistence.
func PlanTaskMetadataBatch(ctx TaskMetadataContext, updates []TaskMetadataUpdate) (*TaskMetadataBatch, error) {
	if ctx.Now == nil {
		return nil, errors.New("metadata clock is unavailable")
	}
	sessions := make([]sessionFields, len(ctx.Sessions))
	index := make(map[string]int, len(sessions))
	for i, session := range ctx.Sessions {
		id, err := sessionID(session)
		if err != nil {
			return nil, err
		}
		if _, exists := index[id]; exists {
			return nil, errors.New("duplicate session identity")
		}
		index[id] = i
		sessions[i] = cloneSession(session)
	}
	ids := make([]string, len(updates))
	for i, update := range updates {
		id, err := wireuuid.Normalize(update.SessionID)
		if err != nil {
			return nil, err
		}
		ids[i] = id
		if update.Edit.values == nil {
			return nil, errors.New("invalid task metadata edit")
		}
		if ctx.Agent && update.Edit.kind == "configuration" {
			return nil, errors.New("configuration edits require user authority")
		}
	}
	for i, update := range updates {
		id := ids[i]
		pos, ok := index[id]
		if !ok {
			return nil, errors.New("task no longer exists")
		}
		existing := sessions[pos]
		if update.Edit.kind == "workspace" {
			status := metadataString(existing, "status")
			if status == "connecting" || status == "working" || status == "waiting" || status == "background" || metadataBool(existing, "boss_managed") || ctx.Employees[id] {
				return nil, errors.New("task cannot move to a worktree while busy or managed")
			}
			if metadataPresent(existing, "workspace") {
				var workspace map[string]any
				if json.Unmarshal(existing["workspace"], &workspace) != nil || workspace["kind"] != "local" {
					return nil, errors.New("task is no longer in the local checkout")
				}
			}
			target, ok := update.Edit.values["workspace"].(map[string]any)
			if !ok || target["kind"] != "worktree" || target["adoptedBy"] != nil || target["borrowed"] == true {
				return nil, errors.New("move requires a new task worktree")
			}
			project := metadataString(existing, "project_id")
			path, ok := ctx.ProjectPaths[project]
			if !ok {
				return nil, errors.New("task project no longer exists")
			}
			if moved, ok := update.Edit.values["workspace_moved_from"].(string); !ok || !slices.Equal(metadataPathComponents(moved), metadataPathComponents(path)) {
				return nil, errors.New("task checkout changed before the move")
			}
		}
		revision, err := metadataUint(existing, "metadata_revision")
		if err != nil {
			return nil, err
		}
		if revision > math.MaxInt64 || uint64(len(updates)) > uint64(math.MaxInt64)-revision {
			return nil, errors.New("task metadata revision exhausted")
		}
		if update.Edit.kind == "rename" && strings.TrimSpace(update.Edit.values["title"].(string)) == "" {
			return nil, errors.New("task title must not be empty")
		}
		if update.Edit.kind == "archive" && metadataBool(existing, "boss_managed") && !metadataPresent(existing, "planning") && metadataString(existing, "project_id") == ctx.BossProjectID && !ctx.Employees[id] {
			return nil, errors.New("Boss chat archival belongs to rotation")
		}
	}
	result := &TaskMetadataBatch{Sessions: sessions}
	for i, update := range updates {
		id := ids[i]
		pos := index[id]
		wasArchived := metadataPresent(sessions[pos], "archived_at")
		next, err := ApplyTaskMetadataEdit(sessions[pos], update.Edit)
		if err != nil {
			return nil, err
		}
		revision, _ := metadataUint(next, "metadata_revision")
		revision++
		next["metadata_revision"], _ = json.Marshal(revision)
		updated, err := metadataUint(next, "updated_at")
		if err != nil {
			return nil, err
		}
		if now := ctx.Now(); now > updated {
			updated = now
		}
		next["updated_at"], _ = json.Marshal(updated)
		if update.Edit.kind == "placement" {
			if dormant, ok := update.Edit.values["dormant_at"].(uint64); ok && dormant < updated {
				next["dormant_at"], _ = json.Marshal(updated)
			}
		}
		if !wasArchived && metadataPresent(next, "archived_at") {
			result.NewlyArchived = append(result.NewlyArchived, id)
		}
		sessions[pos] = next
		result.SavedIDs = append(result.SavedIDs, id)
	}
	// Rust removes descendants of every archived task, including already archived
	// roots. Avoid revisiting malformed cycles while preserving catalog order.
	removed := map[string]bool{}
	queue := []string{}
	for _, session := range sessions {
		if metadataPresent(session, "archived_at") {
			id, _ := sessionID(session)
			queue = append(queue, id)
		}
	}
	for len(queue) > 0 {
		parent := queue[len(queue)-1]
		queue = queue[:len(queue)-1]
		for _, session := range sessions {
			if metadataString(session, "side_chat_of") == parent {
				id, _ := sessionID(session)
				if !removed[id] {
					removed[id] = true
					queue = append(queue, id)
				}
			}
		}
	}
	kept := make([]sessionFields, 0, len(sessions))
	for _, session := range sessions {
		id, _ := sessionID(session)
		if removed[id] {
			result.CascadedIDs = append(result.CascadedIDs, id)
		} else {
			kept = append(kept, session)
		}
	}
	result.Sessions = kept
	return result, nil
}
