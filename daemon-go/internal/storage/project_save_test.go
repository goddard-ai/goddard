package storage

import (
	"context"
	"path/filepath"
	"reflect"
	"testing"
)

func TestProjectSaveMergesDaemonFieldsAndRollsBack(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const existingID = "00000000-0000-4000-8000-000000000001"
	const newID = "00000000-0000-4000-8000-000000000002"
	const removedID = "00000000-0000-4000-8000-000000000003"
	qa, peer, kind := "release", "peer", "friends"
	bookmark := []int{0, 127, 255}
	existing := Project{ID: existingID, Name: "old", Path: "/old", CreatedAt: 1, SubmissionsEnabled: true, QABranch: &qa, FriendPeerID: &peer, Kind: &kind}
	first, err := prepareProjectSave(nil, []Project{existing}, nil)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err := first.write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	incoming := []Project{{ID: existingID, Name: "some project", Path: "/tmp/some project", CreatedAt: 2, Starred: true, Bookmark: &bookmark}, {ID: newID, Name: "other", Path: "/other", CreatedAt: 3}, {ID: removedID, Name: "removed", Path: "/removed"}}
	batch, err := prepareProjectSave([]Project{existing}, incoming, map[string]struct{}{removedID: {}})
	if err != nil {
		t.Fatal(err)
	}
	bookmark[0] = 44
	got := batch.projects[0]
	if got.Name != incoming[0].Name || !got.Starred || !got.SubmissionsEnabled || *got.QABranch != qa || *got.FriendPeerID != peer || *got.Kind != kind || !reflect.DeepEqual(*got.Bookmark, []int{0, 127, 255}) {
		t.Fatalf("merged project: %+v", got)
	}
	if len(batch.projects) != 2 || batch.projects[1].ID != newID {
		t.Fatalf("project order: %+v", batch.projects)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_new_project BEFORE INSERT ON projects WHEN NEW.id='`+newID+`' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err := batch.write(ctx, conn); err == nil {
		t.Fatal("expected failed project insert")
	}
	if _, err := conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}
	projects, err := LoadProjects(ctx, conn)
	if err != nil || len(projects) != 1 || projects[0].Name != "old" {
		t.Fatalf("rollback: %+v %v", projects, err)
	}
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER reject_new_project`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err := batch.write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	var name, path string
	var created uint64
	if err := conn.QueryRowContext(ctx, "SELECT name, path, created_at FROM projects WHERE id=?", existingID).Scan(&name, &path, &created); err != nil {
		t.Fatal(err)
	}
	if name != incoming[0].Name || path != incoming[0].Path || created != incoming[0].CreatedAt {
		t.Fatalf("project columns: %q %q %d", name, path, created)
	}
	projects, err = LoadProjects(ctx, conn)
	if err != nil || !reflect.DeepEqual(projects, batch.projects) {
		t.Fatalf("persisted projects: %+v %v", projects, err)
	}
}
