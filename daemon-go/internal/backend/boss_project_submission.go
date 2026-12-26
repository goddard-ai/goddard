package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"strings"
	"unicode"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func (b *BossViewBackend) projectSubmissionOperation(ctx context.Context, caller, kind string, raw json.RawMessage) (json.RawMessage, error) {
	key := "enabled"
	if kind == "setProjectQaBranch" {
		key = "branch"
	}
	fields, err := bossOperationFields(raw, "type", "project", key)
	if err != nil {
		return nil, err
	}
	var reference string
	if json.Unmarshal(fields["project"], &reference) != nil || reference == "" {
		return nil, errors.New("a registered project is required")
	}
	var enabled *bool
	var branch *string
	if key == "enabled" {
		if json.Unmarshal(fields[key], &enabled) != nil || enabled == nil {
			return nil, errors.New("invalid project submission setting")
		}
	} else if raw := fields[key]; len(raw) != 0 {
		if json.Unmarshal(raw, &branch) != nil {
			return nil, errors.New("invalid project QA branch")
		}
		if branch != nil {
			trimmed := strings.TrimSpace(*branch)
			branch = nil
			if trimmed != "" {
				if strings.HasPrefix(trimmed, "-") || strings.Contains(trimmed, "..") ||
					strings.IndexFunc(trimmed, func(c rune) bool { return unicode.IsSpace(c) || strings.ContainsRune(`:~^?*[\`, c) }) >= 0 {
					return nil, fmt.Errorf("%q is not a usable branch name", trimmed)
				}
				branch = &trimmed
			}
		}
	}
	if err := b.ConfigureProjectSubmission(ctx, caller, reference, enabled, branch); err != nil {
		return nil, err
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"boss","result":{"type":"saved"}}}`), nil
}

// ResolveSubmissionProject preserves Boss's catalog ordering and recognizes paths
// under registered projects and their linked worktrees.
func ResolveSubmissionProject(ctx context.Context, projects []storage.Project, reference string) (storage.Project, error) {
	if id, err := wireuuid.Normalize(reference); err == nil {
		for _, project := range projects {
			if project.ID == id {
				return project, nil
			}
		}
	}
	for _, allowTemporary := range []bool{false, true} {
		for _, project := range projects {
			if (allowTemporary || !project.Temporary) && foldASCII(project.Name) == foldASCII(reference) {
				return project, nil
			}
		}
	}
	if filepath.IsAbs(reference) {
		path, err := canonicalExisting(reference)
		if err != nil {
			return storage.Project{}, err
		}
		for _, project := range projects {
			root := canonicalBranchPath(project.Path)
			rel, err := filepath.Rel(root, path)
			if err == nil && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
				return project, nil
			}
		}
		common, err := gitCommonDir(ctx, path)
		if err == nil && common != nil {
			for _, project := range projects {
				other, err := gitCommonDir(ctx, project.Path)
				if err == nil && other != nil && *other == *common {
					return project, nil
				}
			}
		}
	}
	return storage.Project{}, fmt.Errorf("project %q is not registered", reference)
}
