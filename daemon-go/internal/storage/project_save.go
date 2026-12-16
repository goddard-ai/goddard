package storage

import (
	"context"
	"database/sql"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// projectSave is the project portion of a task-state save. The owner must
// prepare it under the catalog write gate and publish its result only after
// the transaction containing both projects and sessions commits.
type projectSave struct {
	projects []Project
}

func validateProjectSave(project Project) error {
	if project.Kind != nil && *project.Kind != "friends" {
		return errors.New("unknown project kind")
	}
	if project.Bookmark != nil {
		for _, value := range *project.Bookmark {
			if value < 0 || value > 255 {
				return errors.New("invalid project bookmark byte")
			}
		}
	}
	return nil
}

func prepareProjectSave(existing, incoming []Project, removed map[string]struct{}) (*projectSave, error) {
	batch := &projectSave{projects: make([]Project, 0, len(existing)+len(incoming))}
	index := make(map[string]int, len(existing)+len(incoming))
	for _, project := range existing {
		if err := validateProjectSave(project); err != nil {
			return nil, err
		}
		id, err := wireuuid.Normalize(project.ID)
		if err != nil {
			return nil, fmt.Errorf("invalid existing project ID: %w", err)
		}
		if _, duplicate := index[id]; duplicate {
			return nil, errors.New("duplicate existing project ID")
		}
		project.ID = id
		index[id] = len(batch.projects)
		batch.projects = append(batch.projects, cloneProject(project))
	}
	for _, project := range incoming {
		if err := validateProjectSave(project); err != nil {
			return nil, err
		}
		id, err := wireuuid.Normalize(project.ID)
		if err != nil {
			return nil, fmt.Errorf("invalid project ID: %w", err)
		}
		if _, deleted := removed[id]; deleted {
			continue
		}
		project.ID = id
		project = cloneProject(project)
		if i, found := index[id]; found {
			original := batch.projects[i]
			project.SubmissionsEnabled = original.SubmissionsEnabled
			project.QABranch = original.QABranch
			project.Kind = original.Kind
			project.FriendPeerID = original.FriendPeerID
			batch.projects[i] = project
		} else {
			index[id] = len(batch.projects)
			batch.projects = append(batch.projects, project)
		}
	}
	return batch, nil
}

// write replaces the persisted project catalog on the caller's transaction,
// preserving the order and integer conversion used by the Rust store.
func (b *projectSave) write(ctx context.Context, conn *sql.Conn) error {
	if b == nil || conn == nil {
		return errors.New("project save is not initialized")
	}
	if _, err := conn.ExecContext(ctx, `DELETE FROM projects`); err != nil {
		return err
	}
	for position, project := range b.projects {
		var bookmark []byte
		if project.Bookmark != nil {
			bookmark = make([]byte, len(*project.Bookmark))
			for i, value := range *project.Bookmark {
				bookmark[i] = byte(value)
			}
		}
		_, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,bookmark,position,created_at,temporary,starred,submissions_enabled,qa_branch,friend_peer_id,kind) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)`, project.ID, project.Name, project.Path, bookmark, position, int64(project.CreatedAt), project.Temporary, project.Starred, project.SubmissionsEnabled, project.QABranch, project.FriendPeerID, project.Kind)
		if err != nil {
			return err
		}
	}
	return nil
}
