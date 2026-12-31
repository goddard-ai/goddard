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
	return createBossSession(ctx, db, owner, runtime, gate, provider, model, mode, missingChat, "", nil, nil)
}

func createBossSession(ctx context.Context, db *sql.DB, owner *storage.DataDirectoryOwner, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, provider string, model *string, mode, missingChat, caller string, plan *boss.PlanRequest, resolve func(context.Context, string) (string, error)) (any, any, error) {
	return createManagedSession(ctx, db, owner, runtime, gate, provider, model, mode, missingChat, caller, plan, resolve, false)
}

func createManagedSession(ctx context.Context, db *sql.DB, owner *storage.DataDirectoryOwner, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, provider string, model *string, mode, missingChat, caller string, plan *boss.PlanRequest, resolve func(context.Context, string) (string, error), counsel bool) (any, any, error) {
	switch mode {
	case "ask", "autoAcceptEdits", "auto", "fullAccess":
	default:
		return nil, nil, errors.New("invalid Boss runtime mode")
	}
	var project storage.Project
	var task string
	var seed storage.SubmittedPrompt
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
		raw, revision, err := boss.ReadSnapshot(ctx, db)
		if err != nil {
			return err
		}
		expected := &revision
		var initial json.RawMessage
		if len(raw) == 0 {
			initial, err = freshBossRosterForOwner(owner)
			if err != nil {
				return err
			}
			raw = initial
			expected = nil
		}
		var roster struct {
			SessionID string
			Identity  struct{ ID, Name string }
		}
		if err := json.Unmarshal(raw, &roster); err != nil {
			return err
		}
		projectID, err := wireuuid.Normalize(roster.Identity.ID)
		if err != nil {
			return err
		}
		task, err = resourcebroker.NewReservationID()
		if err != nil {
			return err
		}
		now := uint64(time.Now().Unix())
		path := filepath.Join(owner.Root(), "boss", "workspace")
		project = storage.Project{ID: projectID, Name: "Boss", Path: path, CreatedAt: now}
		title := roster.Identity.Name
		if counsel {
			title = "Counsel"
		}
		var marker, effort *string
		options := map[string]any{"mode": mode, "model": model}
		if plan != nil {
			title = plan.Title
			data, err := json.Marshal(map[string]any{"planFile": plan.PlanFile, "idea": title, "label": map[string]any{"key": "boss.planning_label", "args": map[string]string{}}})
			if err != nil {
				return err
			}
			text := string(data)
			marker = &text
			effort = plan.ReasoningEffort
			options["reasoningEffort"] = effort
			sender := caller
			if sender == "" {
				sender = roster.SessionID
			}
			if sender != "" {
				parent, err := runtime.Sessions.Hydrate(ctx, sender)
				if err != nil {
					return err
				}
				var environment string
				if data := parent["environment"]; len(data) > 0 && json.Unmarshal(data, &environment) != nil {
					return errors.New("invalid planning environment")
				}
				if (environment != "" && environment != "local") || string(parent["sandboxed"]) == "true" {
					return errors.New("planning requires a local sender environment")
				}
				if json.Unmarshal(parent["runtime_mode"], &mode) != nil || mode == "" {
					return errors.New("invalid planning runtime mode")
				}
				options["mode"] = mode
				seed.SentByTask = &sender
			}
			seed.Message = plan.Prompt
			seed.TurnID, err = resourcebroker.NewReservationID()
			if err != nil {
				return err
			}
			seed.MessageID, err = resourcebroker.NewReservationID()
			if err != nil {
				return err
			}
		}
		configuration, err := json.Marshal(map[string]any{
			"type": "configuration", "auto_route": false,
			"configuration": map[string]any{"provider": provider, "options": options},
		})
		if err != nil {
			return err
		}
		configText := string(configuration)
		cols := storage.SessionColumns{ID: task, ProjectID: projectID, Title: title, Planning: marker, ReasoningEffort: effort, Provider: provider, Model: model,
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
		if plan != nil {
			cols, session, err = storage.AdoptPlanningSeed(cols, session, seed, now)
			if err != nil {
				return err
			}
		}
		shell, err := storage.PrepareIndexedNewSessionWrite(cols, session)
		if err != nil {
			return err
		}

		return commit(nil, func() error {
			conn, err := db.Conn(ctx)
			if err != nil {
				return err
			}
			defer conn.Close()
			write := func(ctx context.Context, conn *sql.Conn) error {
				if err := os.MkdirAll(path, 0700); err != nil {
					return err
				}
				if err := ensureBossProject(ctx, conn, project); err != nil {
					return err
				}
				return shell.Write(ctx, conn)
			}
			if plan != nil {
				err = lease.CreatePlan(ctx, conn, caller, task, *plan, raw, expected, write)
			} else if counsel {
				err = lease.CreateCounselChat(ctx, conn, projectID, task, missingChat, initial, write)
			} else {
				err = lease.CreateChat(ctx, conn, projectID, task, missingChat, initial, write)
			}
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
	if plan != nil {
		if err = runtime.LaunchPlanningSession(ctx, task, seed, resolve); err != nil {
			return nil, nil, err
		}
		session, err = runtime.Sessions.Get(task)
		if err != nil {
			return nil, nil, err
		}
	}
	return session, project, nil
}

func repairBossChat(ctx context.Context, db *sql.DB, owner *storage.DataDirectoryOwner, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, task, projectID string) (any, any, error) {
	return repairManagedChat(ctx, db, owner, runtime, gate, task, projectID, false)
}

func repairManagedChat(ctx context.Context, db *sql.DB, owner *storage.DataDirectoryOwner, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, task, projectID string, counsel bool) (any, any, error) {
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
				if counsel {
					if err := lease.BindCounselInTransaction(ctx, conn, projectID, task, task, nil); err != nil {
						return err
					}
				} else if err := json.Unmarshal(raw, &roster); err != nil || roster.SessionID != task || roster.Identity.ID != projectID {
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

// archiveGracedPlans checks only the plan markers during ordinary scheduler
// ticks. A due plan is rechecked under both runtime and roster ownership.
func archiveGracedPlans(ctx context.Context, db *sql.DB, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, roster boss.CoordinatorRoster, now uint64) error {
	due := func(r boss.CoordinatorRoster) []string {
		var ids []string
		for _, plan := range r.Planning {
			if plan.FinalizedAt != nil && plan.SessionID != r.SessionID && runtime.Sessions.PlanningArchiveDue(plan.SessionID, plan.PlanFile, *plan.FinalizedAt, now) {
				ids = append(ids, plan.SessionID)
			}
		}
		return ids
	}
	if len(due(roster)) == 0 {
		return nil
	}
	var retired []string
	err := runtime.WithTaskStateSave(func(_ map[string]string, commit func([]string, func() error) error) error {
		lease, err := gate.TryObserve()
		if err != nil {
			return err
		}
		defer lease.Close()
		raw, _, err := boss.ReadSnapshot(ctx, db)
		if err != nil {
			return err
		}
		var current boss.CoordinatorRoster
		if err = json.Unmarshal(raw, &current); err != nil {
			return err
		}
		tasks := due(current)
		if len(tasks) == 0 {
			return commit(nil, func() error { return nil })
		}
		return runtime.Sessions.ArchivePlanningSessions(ctx, tasks, now, func(gone []string, save func() error) error {
			retired = gone
			return commit(gone, save)
		})
	})
	if err == nil && len(retired) > 0 {
		if runtime.RetireTerminals != nil {
			runtime.RetireTerminals(retired, "")
		}
		runtime.Hub.BroadcastTaskStateChanged(nil)
	}
	return err
}

func openCounselChat(ctx context.Context, db *sql.DB, owner *storage.DataDirectoryOwner, runtime *backend.StableRuntimeBackend, gate *boss.PromptAuthorityGate, provider string, model *string, mode string) (any, any, error) {
	raw, _, err := boss.ReadSnapshot(ctx, db)
	if err != nil {
		return nil, nil, err
	}
	var roster struct {
		SessionID string
		Identity  struct{ ID string }
		Counsel   struct {
			SessionID string
			Identity  json.RawMessage
		}
	}
	if len(raw) != 0 {
		if err = json.Unmarshal(raw, &roster); err != nil {
			return nil, nil, err
		}
	}
	task := roster.Counsel.SessionID
	if task != "" {
		if task == roster.SessionID {
			return nil, nil, errors.New("Counsel cannot share the Boss conversation")
		}
		row, err := runtime.Sessions.Hydrate(ctx, task)
		if err != nil {
			return nil, nil, err
		}
		if row != nil {
			var projectID string
			present := func(key string) bool { return len(row[key]) > 0 && string(row[key]) != "null" }
			if json.Unmarshal(row["project_id"], &projectID) != nil || projectID != roster.Identity.ID || string(row["boss_managed"]) != "true" || present("planning") || present("side_chat_of") {
				return nil, nil, errors.New("invalid Counsel conversation")
			}
			if !present("archived_at") && len(roster.Counsel.Identity) > 0 && string(roster.Counsel.Identity) != "null" {
				projects, _ := runtime.Sessions.CatalogSnapshot()
				for _, project := range projects {
					if project.ID == projectID && project.FriendPeerID == nil && project.Path == filepath.Join(owner.Root(), "boss", "workspace") {
						return row, project, nil
					}
				}
			}
			_, project, err := repairManagedChat(ctx, db, owner, runtime, gate, task, projectID, true)
			if err != nil {
				return nil, nil, err
			}
			session, err := runtime.Sessions.Hydrate(ctx, task)
			return session, project, err
		}
	}
	return createManagedSession(ctx, db, owner, runtime, gate, provider, model, mode, task, "", nil, nil, true)
}
