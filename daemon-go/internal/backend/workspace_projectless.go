package backend

import (
	"context"
	"encoding/json"
	"errors"
)

func (b *WorkspaceFileBackend) workspaceProjectless(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	store := b.SubmissionProjectless
	arg := "path"
	if action == "createProjectlessWorkspace" {
		arg = "prompt"
	}
	fields, err := exactObject(raw, "type", arg)
	if err != nil {
		return nil, err
	}
	var path string
	if arg == "path" {
		if err := requiredWorkspaceString(fields, arg, &path); err != nil {
			return nil, err
		}
	} else if value := fields[arg]; value != nil && json.Unmarshal(value, &path) != nil {
		return nil, errors.New("invalid workspace prompt")
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	result := map[string]any{"type": "ack"}
	switch action {
	case "createProjectlessWorkspace", "migrateProjectlessWorkspace":
		var cwd string
		if arg == "prompt" {
			cwd, err = store.CreateWorkspace(path)
		} else {
			cwd, err = store.MigrateWorkspace(path)
		}
		result = map[string]any{"type": "projectlessWorkspace", "cwd": cwd}
	case "archiveProjectlessWorkspace":
		err = store.ArchiveWorkspace(ctx, path)
	case "restoreProjectlessWorkspace":
		var restored bool
		restored, err = store.RestoreWorkspace(ctx, path)
		result = map[string]any{"type": "bool", "value": restored}
	case "deleteProjectlessWorkspace":
		err = store.RemoveWorkspace(path)
	default:
		return nil, errors.New("invalid projectless workspace operation")
	}
	if err != nil {
		return nil, err
	}
	return workspaceResult(result)
}
