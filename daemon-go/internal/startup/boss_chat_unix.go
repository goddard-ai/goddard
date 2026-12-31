//go:build darwin || linux

package startup

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func createBossChat(ctx context.Context, db *sql.DB, owner *storage.DataDirectoryOwner, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, provider string, model *string, mode, missingChat string) (any, any, error) {
	switch mode {
	case "ask", "autoAcceptEdits", "auto", "fullAccess":
	default:
		return nil, nil, errors.New("invalid Boss runtime mode")
	}
	var project storage.Project
	var session map[string]json.RawMessage
	err := runtime.WithTaskStateSave(func(active map[string]string, commit func([]string, func() error) error) error {
		if _, exists := active[missingChat]; missingChat != "" && exists {
			return errors.New("Boss chat still has an attached runtime")
		}
		lease, err := gate.TryObserve()
		if err != nil {
			return err
		}
		defer lease.Close()
		raw, _, err := boss.ReadSnapshot(ctx, db)
		if err != nil {
			return err
		}
		var initial json.RawMessage
		if len(raw) == 0 {
			initial, err = freshBossRosterForOwner(owner)
			if err != nil {
				return err
			}
			raw = initial
		}
		var roster struct {
			Identity struct{ ID, Name string }
		}
		if err := json.Unmarshal(raw, &roster); err != nil {
			return err
		}
		projectID, err := wireuuid.Normalize(roster.Identity.ID)
		if err != nil {
			return err
		}
		task, err := resourcebroker.NewReservationID()
		if err != nil {
			return err
		}
		now := uint64(time.Now().Unix())
		path := filepath.Join(owner.Root(), "boss", "workspace")
		project = storage.Project{ID: projectID, Name: "Boss", Path: path, CreatedAt: now}
		configuration, err := json.Marshal(map[string]any{
			"type": "configuration", "auto_route": false,
			"configuration": map[string]any{"provider": provider, "options": map[string]any{"mode": mode, "model": model}},
		})
		if err != nil {
			return err
		}
		configText := string(configuration)
		cols := storage.SessionColumns{ID: task, ProjectID: projectID, Title: roster.Identity.Name, Provider: provider, Model: model,
			Status: "idle", BossManaged: true, CreatedAt: now, UpdatedAt: now, TaskConfiguration: &configText}
		fields, err := storage.ProjectSession(cols)
		if err != nil {
			return err
		}
		fields["runtime_mode"] = mode
		delete(fields, "detail_loaded")
		encoded, err := json.Marshal(fields)
		if err != nil {
			return err
		}
		if err := json.Unmarshal(encoded, &session); err != nil {
			return err
		}
		shell, err := storage.PrepareIndexedNewSessionWrite(cols, session)
		if err != nil {
			return err
		}
		if err := os.MkdirAll(path, 0700); err != nil {
			return err
		}
		return commit(nil, func() error {
			conn, err := db.Conn(ctx)
			if err != nil {
				return err
			}
			defer conn.Close()
			err = lease.CreateChat(ctx, conn, projectID, task, missingChat, initial, func(ctx context.Context, conn *sql.Conn) error {
				if err := ensureBossProject(ctx, conn, project); err != nil {
					return err
				}
				return shell.Write(ctx, conn)
			})
			if err != nil {
				return err
			}
			projects, err := storage.LoadProjects(ctx, conn)
			if err != nil {
				return err
			}
			runtime.Sessions.ReplaceProjects(projects)
			return runtime.Sessions.PublishBossSession(ctx, task)
		})
	})
	if err != nil {
		return nil, nil, err
	}
	runtime.Hub.BroadcastTaskStateChanged(nil)
	return session, project, nil
}

func repairBossChat(ctx context.Context, db *sql.DB, owner *storage.DataDirectoryOwner, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, task, projectID string) (any, any, error) {
	var project storage.Project
	err := runtime.WithTaskStateSave(func(active map[string]string, commit func([]string, func() error) error) error {
		if _, exists := active[task]; exists {
			return errors.New("Boss chat still has an attached runtime")
		}
		lease, err := gate.TryObserve()
		if err != nil {
			return err
		}
		defer lease.Close()
		projects, _ := runtime.Sessions.CatalogSnapshot()
		for _, candidate := range projects {
			if candidate.ID == projectID {
				project = candidate
				break
			}
		}
		workspace := filepath.Join(owner.Root(), "boss", "workspace")
		if project.ID == "" {
			project = storage.Project{ID: projectID, Name: "Boss", Path: workspace, CreatedAt: uint64(time.Now().Unix())}
		}
		if project.Path != workspace || project.FriendPeerID != nil {
			return errors.New("Boss project workspace requires reconciliation")
		}
		if err := os.MkdirAll(project.Path, 0700); err != nil {
			return err
		}
		return commit(nil, func() error {
			err := runtime.Sessions.RepairBossChatWorkspace(ctx, task, projectID, uint64(time.Now().Unix()), func(ctx context.Context, conn *sql.Conn) error {
				if err := owner.ValidateBossConnection(ctx, conn); err != nil {
					return err
				}
				raw, _, err := boss.ReadSnapshotInTransaction(ctx, conn)
				if err != nil {
					return err
				}
				var roster struct {
					SessionID string
					Identity  struct{ ID string }
				}
				if err := json.Unmarshal(raw, &roster); err != nil || roster.SessionID != task || roster.Identity.ID != projectID {
					return errors.New("Boss chat identity changed before workspace repair")
				}
				link, err := storage.LoadStableLink(ctx, conn, task)
				if err != nil {
					return err
				}
				if link != nil {
					return errors.New("Boss chat still owns a runtime")
				}
				return ensureBossProject(ctx, conn, project)
			})
			if err != nil {
				return err
			}
			conn, err := db.Conn(ctx)
			if err != nil {
				return err
			}
			defer conn.Close()
			projects, err := storage.LoadProjects(ctx, conn)
			if err != nil {
				return err
			}
			runtime.Sessions.ReplaceProjects(projects)
			return nil
		})
	})
	if err != nil {
		return nil, nil, err
	}
	session, err := runtime.Sessions.Get(task)
	if err != nil {
		return nil, nil, err
	}
	runtime.Hub.BroadcastTaskStateChanged(nil)
	return storage.ProjectLiveSession(session).Projection, project, nil
}

func ensureBossProject(ctx context.Context, conn *sql.Conn, project storage.Project) error {
	_, err := conn.ExecContext(ctx, `INSERT OR IGNORE INTO projects(id,name,path,position,created_at)
		SELECT ?,?,?,COALESCE(MAX(position)+1,0),? FROM projects`, project.ID, project.Name, project.Path, project.CreatedAt)
	if err != nil {
		return err
	}
	var existingPath string
	if err := conn.QueryRowContext(ctx, `SELECT path FROM projects WHERE id=? AND friend_peer_id IS NULL`, project.ID).Scan(&existingPath); err != nil {
		return err
	}
	if existingPath != project.Path {
		return errors.New("Boss project workspace requires reconciliation")
	}
	return nil
}

func freshBossRosterForOwner(owner *storage.DataDirectoryOwner) (json.RawMessage, error) {
	legacy := filepath.Join(owner.Root(), "boss", "boss.json")
	if _, err := os.Lstat(legacy); err == nil {
		return nil, errors.New("legacy Boss state requires migration")
	} else if !errors.Is(err, os.ErrNotExist) {
		return nil, err
	}
	return freshBossRoster()
}
