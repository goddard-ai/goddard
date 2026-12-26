package backend

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// CatalogSnapshot is a detached view captured from the live task and Boss
// state. Employee selections include active employees only; ManagedIDs also
// includes Boss chat, retired employees and planning sessions.
type CatalogSnapshot struct {
	Projects        []storage.Project
	Sessions        []storage.SessionListEntry
	BossProjectID   string
	ManagedIDs      map[string]bool
	Employees       map[string]EmployeeSelection
	DefaultCWD      string
	ProjectlessRoot *string
}

// CatalogBackend implements loadTaskState for an experimental daemon. Prepare
// must perform the daemon's archive purge and start its scratch and detail
// sweeps. Snapshot must return detached, ordered live state after that work.
// Neither the Go Boss service nor those maintenance operations exist yet.
type CatalogBackend struct {
	DB       *sql.DB
	Prepare  func(context.Context) error
	Snapshot func(context.Context) (CatalogSnapshot, error)
	Fallback transport.RequestBackend
}

func (b *CatalogBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil || bytes.Equal(bytes.TrimSpace(fields["type"]), []byte("null")) {
		return nil, errors.New("invalid command type")
	}
	if kind != "loadTaskState" && (kind != "listSubmittedCommits" || b.DB == nil) {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if kind == "listSubmittedCommits" {
		if _, err := exactObject(request.Command, "type"); err != nil {
			return nil, err
		}
		if b.Snapshot == nil {
			return nil, errors.New("task catalog backend is not initialized")
		}
		snapshot, err := b.Snapshot(ctx)
		if err != nil {
			return nil, err
		}
		commits, err := readSubmittedCommits(ctx, b.DB, snapshot, time.Now().Unix())
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "submittedCommits", "commits": commits}})
	}
	if b.Prepare == nil || b.Snapshot == nil {
		return nil, errors.New("task catalog backend is not initialized")
	}
	if err := b.Prepare(ctx); err != nil {
		return nil, err
	}
	snapshot, err := b.Snapshot(ctx)
	if err != nil {
		return nil, err
	}
	projects := make([]storage.Project, 0, len(snapshot.Projects))
	for _, project := range snapshot.Projects {
		if project.ID != snapshot.BossProjectID {
			projects = append(projects, project)
		}
	}
	sessions := make([]map[string]json.RawMessage, 0, len(snapshot.Sessions))
	for _, entry := range snapshot.Sessions {
		session := entry.Projection
		var id string
		if json.Unmarshal(session["id"], &id) != nil {
			return nil, errors.New("invalid session identity")
		}
		var managed bool
		_ = json.Unmarshal(session["boss_managed"], &managed)
		if !entry.Started && !managed && !snapshot.ManagedIDs[id] {
			continue
		}
		projected := session
		if employee, exists := snapshot.Employees[id]; exists {
			project := BossProjection(func(context.Context, string) (*EmployeeSelection, error) { return &employee, nil })
			projected, err = project(ctx, id, projected)
			if err != nil {
				return nil, err
			}
		}
		sessions = append(sessions, projected)
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "taskState", "projects": projects, "sessions": sessions, "defaultCwd": snapshot.DefaultCWD, "projectlessRoot": snapshot.ProjectlessRoot}})
}
