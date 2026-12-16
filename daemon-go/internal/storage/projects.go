package storage

import (
	"context"
	"database/sql"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// Project is the daemon's persisted project projection. It does not resolve
// display names or include in-memory projects that are not stored in SQLite.
type Project struct {
	ID                 string  `json:"id"`
	Name               string  `json:"name"`
	Path               string  `json:"path"`
	Bookmark           *[]int  `json:"bookmark,omitempty"`
	CreatedAt          uint64  `json:"created_at"`
	Temporary          bool    `json:"temporary"`
	Starred            bool    `json:"starred"`
	SubmissionsEnabled bool    `json:"submissions_enabled"`
	QABranch           *string `json:"qa_branch,omitempty"`
	FriendPeerID       *string `json:"friend_peer_id,omitempty"`
	Kind               *string `json:"kind,omitempty"`
}

// LoadProjects reads the same list columns and ordering as the Rust store.
// Invalid rows are skipped; this method does not modify the database.
func LoadProjects(ctx context.Context, conn *sql.Conn) ([]Project, error) {
	rows, err := conn.QueryContext(ctx, `SELECT id, name, path, created_at, bookmark, temporary, starred, friend_peer_id, kind, submissions_enabled, qa_branch FROM projects ORDER BY position`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	result := make([]Project, 0)
	for rows.Next() {
		var id, name, path string
		var created, temporary, starred, submissions int64
		var bookmark []byte
		var peer, kind, branch sql.NullString
		if err := rows.Scan(&id, &name, &path, &created, &bookmark, &temporary, &starred, &peer, &kind, &submissions, &branch); err != nil {
			continue
		}
		normalized, err := wireuuid.Normalize(id)
		if err != nil {
			continue
		}
		project := Project{ID: normalized, Name: name, Path: path, CreatedAt: uint64(created), Temporary: temporary != 0, Starred: starred != 0, SubmissionsEnabled: submissions != 0}
		if bookmark != nil {
			values := make([]int, len(bookmark))
			for i, value := range bookmark {
				values[i] = int(value)
			}
			project.Bookmark = &values
		}
		if peer.Valid {
			project.FriendPeerID = &peer.String
		}
		if branch.Valid {
			project.QABranch = &branch.String
		}
		if kind.Valid && kind.String == "friends" {
			project.Kind = &kind.String
		}
		result = append(result, project)
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	return result, nil
}
