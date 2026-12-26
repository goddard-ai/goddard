package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestSubmittedCommitsProjectsRustRowsOntoCurrentCatalog(t *testing.T) {
	ctx := t.Context()
	db, err := sql.Open("sqlite3", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if _, err := db.ExecContext(ctx, `CREATE TABLE submitted_commits (project_id TEXT, sha TEXT, submitted_at INTEGER, data TEXT)`); err != nil {
		t.Fatal(err)
	}
	const project = "20000000-0000-4000-8000-000000000020"
	const task = "20000000-0000-4000-8000-000000000021"
	const missing = "20000000-0000-4000-8000-000000000022"
	now := time.Now().Unix()
	for _, row := range []struct {
		sha, taskID string
		at          int64
	}{
		{"old", task, now - 31*86400},
		{"earlier", task, now - 10},
		{"later", missing, now - 10},
		{"future", task, now + 100},
	} {
		record := fmt.Sprintf(`{"projectId":%q,"projectName":"old label","workspace":"/old/path","taskId":%q,"submittedAt":%d,"sha":%q,"subject":"fixture","body":"","additions":3,"deletions":2,"webUrl":null}`,
			project, row.taskID, row.at, row.sha)
		if _, err := db.ExecContext(ctx, `INSERT INTO submitted_commits VALUES (?,?,?,?)`, project, row.sha, row.at, record); err != nil {
			t.Fatal(err)
		}
	}
	backend := &CatalogBackend{DB: db, Snapshot: func(context.Context) (CatalogSnapshot, error) {
		return CatalogSnapshot{
			Projects: []storage.Project{
				{ID: project, Name: "app", Path: "/source/current/app"},
				{ID: missing, Name: "app", Path: "/source/other/app"},
			},
			Sessions: []storage.SessionListEntry{{Projection: map[string]json.RawMessage{"id": json.RawMessage(`"` + task + `"`)}}},
		}, nil
	}}
	request := transport.Request{Command: json.RawMessage(`{"type":"listSubmittedCommits"}`)}
	raw, err := backend.Handle(ctx, request, "")
	if err != nil {
		t.Fatal(err)
	}
	var result struct {
		Status  string
		Payload struct {
			Type    string
			Commits []struct {
				SHA, ProjectName, Workspace string
				TaskID                      *string
			}
		}
	}
	if err := json.Unmarshal(raw, &result); err != nil {
		t.Fatal(err)
	}
	commits := result.Payload.Commits
	if result.Status != "ok" || result.Payload.Type != "submittedCommits" || len(commits) != 2 ||
		commits[0].SHA != "later" || commits[0].TaskID != nil || commits[1].SHA != "earlier" ||
		commits[1].TaskID == nil || *commits[1].TaskID != task || commits[0].Workspace != "/source/current/app" ||
		commits[0].ProjectName != "current/app" {
		t.Fatalf("unexpected submitted commits: %s", raw)
	}
	if _, err := backend.Handle(ctx, request, task); err == nil {
		t.Fatal("agent credential could read submitted commits")
	}
}
