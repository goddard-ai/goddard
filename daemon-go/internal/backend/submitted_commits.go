package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"path/filepath"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/localization"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type submittedCommit struct {
	ProjectID   *string `json:"projectId"`
	ProjectName *string `json:"projectName"`
	Workspace   *string `json:"workspace"`
	TaskID      *string `json:"taskId"`
	SubmittedAt *uint64 `json:"submittedAt"`
	SHA         *string `json:"sha"`
	Subject     *string `json:"subject"`
	Body        *string `json:"body"`
	Additions   *uint64 `json:"additions"`
	Deletions   *uint64 `json:"deletions"`
	WebURL      *string `json:"webUrl"`
}

func readSubmittedCommits(ctx context.Context, db *sql.DB, snapshot CatalogSnapshot, now int64) ([]submittedCommit, error) {
	const window = int64(30 * 24 * time.Hour / time.Second)
	rows, err := db.QueryContext(ctx, `
		SELECT data FROM submitted_commits WHERE submitted_at >= ? AND submitted_at <= ?
		ORDER BY submitted_at DESC, rowid DESC
	`, max(now-window, 0), now)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	projects := make(map[string]storage.Project)
	for _, project := range snapshot.Projects {
		projects[project.ID] = project
	}
	names := submittedProjectNames(snapshot.Projects, snapshot.ProjectlessRoot)
	tasks := make(map[string]bool)
	for _, session := range snapshot.Sessions {
		var id string
		if json.Unmarshal(session.Projection["id"], &id) == nil {
			tasks[id] = true
		}
	}
	commits := make([]submittedCommit, 0)
	for rows.Next() {
		var data []byte
		if err := rows.Scan(&data); err != nil {
			return nil, err
		}
		var record submittedCommit
		if json.Unmarshal(data, &record) != nil || record.ProjectID == nil ||
			record.ProjectName == nil || record.Workspace == nil || record.SHA == nil ||
			record.Subject == nil || record.Body == nil || record.SubmittedAt == nil ||
			record.Additions == nil || record.Deletions == nil {
			return nil, errors.New("invalid submitted commit")
		}
		projectID, err := wireuuid.Normalize(*record.ProjectID)
		if err != nil {
			return nil, err
		}
		if record.TaskID != nil {
			id, err := wireuuid.Normalize(*record.TaskID)
			if err != nil {
				return nil, err
			}
			record.TaskID = nil
			if tasks[id] {
				record.TaskID = &id
			}
		}
		record.ProjectID = &projectID
		if project, ok := projects[projectID]; ok {
			name := names[projectID]
			record.ProjectName, record.Workspace = &name, &project.Path
		}
		commits = append(commits, record)
	}
	return commits, rows.Err()
}

func submittedProjectNames(projects []storage.Project, projectlessRoot *string) map[string]string {
	groups := make(map[string]map[string]string)
	for _, p := range projects {
		if groups[p.Name] == nil {
			groups[p.Name] = make(map[string]string)
		}
		groups[p.Name][p.Path] = p.Name
	}
	for name, paths := range groups {
		if len(paths) == 1 {
			continue
		}
		for depth := 1; ; depth++ {
			labels := make(map[string]bool)
			canExtend := false
			for path := range paths {
				parent := filepath.Dir(path)
				label := name
				for i := 0; i < depth && parent != "."; i++ {
					label = filepath.Join(filepath.Base(parent), label)
					next := filepath.Dir(parent)
					if next == parent {
						parent = "."
						break
					}
					parent = next
				}
				canExtend = canExtend || parent != "."
				paths[path] = filepath.ToSlash(label)
				labels[label] = true
			}
			if len(labels) == len(paths) || !canExtend {
				break
			}
		}
	}
	var projectless *storage.ProjectlessStore
	if projectlessRoot != nil {
		projectless = storage.NewProjectlessStore(*projectlessRoot)
	}
	names := make(map[string]string, len(projects))
	for _, p := range projects {
		names[p.ID] = groups[p.Name][p.Path]
		if projectless != nil && projectless.IsProjectlessCatalogPath(p.Path) {
			names[p.ID] = localization.Translate("project.no_project_name")
		}
	}
	return names
}
