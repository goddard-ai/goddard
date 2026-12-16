package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"testing"
)

func TestBindColdSessionSaveFencesAndCommits(t *testing.T) {
	for _, scenario := range []string{"success", "stored-before-bind", "stored-after-bind", "live-after-bind", "rollback"} {
		t.Run(scenario, func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			const project = "00000000-0000-4000-8000-000000000001"
			const task = "00000000-0000-4000-8000-000000000002"
			if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,0,1)`, project, "project", "/p"); err != nil {
				t.Fatal(err)
			}
			original := sessionSaveFields(`{"id":"` + task + `","project_id":"` + project + `","title":"old","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":2,"messages":[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"stored","created_at":1,"streaming":false}],"turns":[],"transcript_blocks":[]}`)
			initial, err := prepareNewSessionSave(original)
			if err != nil {
				t.Fatal(err)
			}
			if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
				t.Fatal(err)
			}
			if err := initial.write.Write(ctx, conn); err != nil {
				t.Fatal(err)
			}
			if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
				t.Fatal(err)
			}
			live, err := LoadLiveSessions(ctx, db)
			if err != nil {
				t.Fatal(err)
			}
			cold, err := live.Get(task)
			if err != nil || sessionDetailLoaded(cold) {
				t.Fatalf("cold: %+v %v", cold, err)
			}
			base, err := live.readSessionSaveStoredBase(ctx, cold)
			if err != nil {
				t.Fatal(err)
			}
			incoming := cloneSession(base.session)
			incoming["updated_at"] = json.RawMessage(`3`)
			incoming["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000004","role":"user","content":"replacement","created_at":3,"streaming":false}]`)
			input := &SessionSaveInput{Sessions: []map[string]json.RawMessage{incoming}, Tails: []SessionSaveTail{{SessionID: task, PrefixSignature: 7}}}
			plan, err := planSessionSavesWithStoredBases(input, map[string]sessionFields{task: cold}, map[string]*sessionSaveStoredBase{task: base}, nil, nil)
			if err != nil || len(plan.changes) != 1 {
				t.Fatalf("plan: %+v %v", plan, err)
			}
			if scenario == "stored-before-bind" {
				if _, err := conn.ExecContext(ctx, `UPDATE messages SET content='changed' WHERE session_id=?`, task); err != nil {
					t.Fatal(err)
				}
			}
			bound, err := live.bindSessionSaveChanges(ctx, plan)
			if scenario == "stored-before-bind" {
				if !errors.Is(err, ErrSessionWriteConflict) {
					t.Fatalf("stale base accepted: %v", err)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if current, _ := live.Get(task); sessionDetailLoaded(current) {
				t.Fatal("binding published hydration")
			}
			projects, _ := live.CatalogSnapshot()
			batch, err := prepareProjectSave(projects, nil, nil)
			if err != nil {
				t.Fatal(err)
			}
			commit := &taskStateCommit{expectedProjects: projects, projects: batch}
			if scenario == "stored-after-bind" {
				if _, err := conn.ExecContext(ctx, `UPDATE messages SET content='changed' WHERE session_id=?`, task); err != nil {
					t.Fatal(err)
				}
				if err := live.commitTaskStateChanges(ctx, bound, nil, commit); !errors.Is(err, ErrSessionWriteConflict) {
					t.Fatalf("post-bind change accepted: %v", err)
				}
				if current, _ := live.Get(task); sessionDetailLoaded(current) {
					t.Fatal("conflict published hydration")
				}
				return
			}
			if scenario == "live-after-bind" {
				updated := cloneSession(cold)
				updated["title"] = json.RawMessage(`"concurrent"`)
				if err := live.Put(updated); err != nil {
					t.Fatal(err)
				}
				if err := live.commitTaskStateChanges(ctx, bound, nil, commit); !errors.Is(err, ErrSessionWriteConflict) {
					t.Fatalf("live update overwritten: %v", err)
				}
				current, _ := live.Get(task)
				if metadataString(current, "title") != "concurrent" || sessionDetailLoaded(current) {
					t.Fatalf("live update lost: %+v", current)
				}
				return
			}
			if scenario == "rollback" {
				if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_save BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
					t.Fatal(err)
				}
				if err := live.commitTaskStateChanges(ctx, bound, nil, commit); err == nil {
					t.Fatal("failed transaction committed")
				}
				if current, _ := live.Get(task); sessionDetailLoaded(current) {
					t.Fatal("rollback published hydration")
				}
				if _, err := conn.ExecContext(ctx, `DROP TRIGGER reject_save`); err != nil {
					t.Fatal(err)
				}
			}
			if err := live.commitTaskStateChanges(ctx, bound, nil, commit); err != nil {
				t.Fatal(err)
			}
			current, err := live.Get(task)
			if err != nil || !sessionDetailLoaded(current) {
				t.Fatalf("committed row: %+v %v", current, err)
			}
			rows, err := savedObjects(current, "messages")
			if err != nil || len(rows) != 1 || metadataString(rows[0], "content") != "replacement" {
				t.Fatalf("committed detail: %v %v", rows, err)
			}
		})
	}
}
