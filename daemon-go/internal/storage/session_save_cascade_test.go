package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"reflect"
	"testing"
)

func TestSessionSaveArchiveCascadeTransaction(t *testing.T) {
	for _, scenario := range []string{"success", "concurrent-child", "rollback"} {
		t.Run(scenario, func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			const project = "00000000-0000-4000-8000-000000000001"
			const parent = "00000000-0000-4000-8000-000000000002"
			const child = "00000000-0000-4000-8000-000000000003"
			const grandchild = "00000000-0000-4000-8000-000000000004"
			const concurrent = "00000000-0000-4000-8000-000000000005"
			if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,0,1)`, project, "project", "/p"); err != nil {
				t.Fatal(err)
			}
			makeSession := func(id, message string) sessionFields {
				return sessionSaveFields(`{"id":"` + id + `","project_id":"` + project + `","title":"task","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":2,"messages":[{"id":"` + message + `","role":"user","content":"work","created_at":1,"streaming":false}],"turns":[],"transcript_blocks":[]}`)
			}
			for _, row := range []sessionFields{makeSession(parent, "00000000-0000-4000-8000-000000000011"), makeSession(child, "00000000-0000-4000-8000-000000000012")} {
				prepared, err := prepareNewSessionSave(row)
				if err != nil {
					t.Fatal(err)
				}
				if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
					t.Fatal(err)
				}
				if err := prepared.write.Write(ctx, conn); err != nil {
					t.Fatal(err)
				}
				if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
					t.Fatal(err)
				}
			}
			live, err := LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			oldParent, _, err := live.BeginSessionUpdate(ctx, parent)
			if err != nil {
				t.Fatal(err)
			}
			oldChild, _, err := live.BeginSessionUpdate(ctx, child)
			if err != nil {
				t.Fatal(err)
			}
			archive := cloneSession(oldParent)
			archive["archived_at"] = json.RawMessage(`5`)
			archive["updated_at"] = json.RawMessage(`5`)
			move := cloneSession(oldChild)
			move["side_chat_of"] = json.RawMessage(`"` + parent + `"`)
			move["updated_at"] = json.RawMessage(`5`)
			newChild := makeSession(grandchild, "00000000-0000-4000-8000-000000000013")
			newChild["side_chat_of"] = json.RawMessage(`"` + child + `"`)
			newChild["workspace"] = json.RawMessage(`{"kind":"worktree","path":"/repo/work","name":"work","borrowed":false}`)
			plan, err := planSessionSaves(&SessionSaveInput{Sessions: []map[string]json.RawMessage{archive, move, newChild}}, map[string]sessionFields{parent: oldParent, child: oldChild}, nil, nil, nil)
			if err != nil {
				t.Fatal(err)
			}
			cascade, err := planSessionSaveCascade(plan)
			if err != nil {
				t.Fatal(err)
			}
			if !reflect.DeepEqual(cascade.ids, []string{child, grandchild}) || !reflect.DeepEqual(cascade.roots, []string{"/repo/work"}) || len(cascade.changes) != 1 || len(cascade.removals) != 1 || len(cascade.discarded) != 1 || len(cascade.created) != 0 {
				t.Fatalf("cascade: %+v", cascade)
			}
			bound, err := live.bindSessionSaveChanges(ctx, &sessionSavePlan{changes: cascade.changes, storedBases: cascade.storedBases})
			if err != nil {
				t.Fatal(err)
			}
			removals, err := live.bindSessionSaveCascade(ctx, cascade)
			if err != nil {
				t.Fatal(err)
			}
			projects, _ := live.CatalogSnapshot()
			batch, err := prepareProjectSave(projects, nil, nil)
			if err != nil {
				t.Fatal(err)
			}
			commit := &taskStateCommit{expectedProjects: projects, projects: batch, created: cascade.created, discarded: cascade.discarded, cascadeCandidates: cascade.candidates}
			if scenario == "concurrent-child" {
				other := makeSession(concurrent, "00000000-0000-4000-8000-000000000014")
				other["side_chat_of"] = json.RawMessage(`"` + parent + `"`)
				if err := live.Put(other); err != nil {
					t.Fatal(err)
				}
				if err := live.commitTaskStateChanges(ctx, bound, removals, commit); !errors.Is(err, ErrSessionWriteConflict) {
					t.Fatalf("new child not fenced: %v", err)
				}
				return
			}
			if scenario == "rollback" {
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_removal BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
					t.Fatal(err)
				}
				if err := live.commitTaskStateChanges(ctx, bound, removals, commit); err == nil {
					t.Fatal("failed cascade committed")
				}
				if removed, _ := live.SessionRemoved(grandchild); removed {
					t.Fatal("failed cascade tombstoned new child")
				}
				if _, err := conn.ExecContext(ctx, `DROP TRIGGER reject_removal`); err != nil {
					t.Fatal(err)
				}
			}
			if err := live.commitTaskStateChanges(ctx, bound, removals, commit); err != nil {
				t.Fatal(err)
			}
			for _, id := range []string{child, grandchild} {
				if got, _ := live.Get(id); got != nil {
					t.Fatalf("child %s remains in memory", id)
				}
				if removed, _ := live.SessionRemoved(id); !removed {
					t.Fatalf("child %s not tombstoned", id)
				}
				var count int
				if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id=?`, id).Scan(&count); err != nil || count != 0 {
					t.Fatalf("child %s persisted: %d %v", id, count, err)
				}
			}
			if got, _ := live.Get(parent); !metadataPresent(got, "archived_at") {
				t.Fatal("parent not archived")
			}
		})
	}
}
