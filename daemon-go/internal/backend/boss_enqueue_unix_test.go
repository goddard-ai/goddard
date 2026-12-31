//go:build darwin || linux

package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestBossEnqueuePublishesCommittedShellBeforeWake(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	root := t.TempDir()
	seed := seedHydrationDB(t, root, true, false, false, false)
	if err := seed.Close(); err != nil {
		t.Fatal(err)
	}
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_synchronous=FULL")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	directory, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer directory.Close()
	gate, err := boss.NewPromptAuthorityGate(directory)
	if err != nil {
		t.Fatal(err)
	}
	const task = "20000000-0000-4000-8000-000000000011"
	const supervisor = "20000000-0000-4000-8000-000000000012"
	raw := json.RawMessage(`{"revision":1,"identity":{"id":"` + supervisor + `","name":"Boss"},"employees":[]}`)
	if _, err = boss.SaveSnapshot(ctx, db, nil, raw); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	b := &StableRuntimeBackend{Sessions: live}
	visible := make(chan bool, 2)
	worker, err := boss.StartQueueWorker(ctx, func(context.Context) error { return nil },
		func(context.Context) (bool, error) {
			row, err := live.Get(task)
			visible <- row != nil && err == nil
			return false, err
		},
		func(context.Context) error { return nil }, func(context.Context) time.Duration { return time.Hour }, func(err error) { t.Error(err) })
	if err != nil {
		t.Fatal(err)
	}
	defer func() { cancel(); <-worker.Done() }()
	select {
	case got := <-visible:
		if got {
			t.Fatal("task was visible before enqueue")
		}
	case <-ctx.Done():
		t.Fatal(ctx.Err())
	}
	columns := storage.SessionColumns{ID: task, ProjectID: fixtureProject, Title: "New employee", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 1, BossManaged: true}
	fields, err := storage.ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(fields, "detail_loaded")
	encoded, err := json.Marshal(fields)
	if err != nil {
		t.Fatal(err)
	}
	var shell map[string]json.RawMessage
	if err = json.Unmarshal(encoded, &shell); err != nil {
		t.Fatal(err)
	}
	employee := json.RawMessage(`{"sessionId":"` + task + `","supervisorId":"` + supervisor + `","identity":{"id":"` + task + `","name":"Worker"},"jobTitle":"Fixture worker"}`)
	ticket := json.RawMessage(`{"generation":1,"provider":"codex","model":"fixture","project":"/fixture","prompt":"Start"}`)
	record, err := b.EnqueueBossEmployee(ctx, db, gate, worker.Wake, "", employee, ticket, boss.SummonUpdates{}, columns, shell, func(context.Context, *sql.Conn, json.RawMessage, json.RawMessage) error { return nil })
	if err != nil || !strings.Contains(string(record), `"state":"queued"`) {
		t.Fatalf("enqueue=%s err=%v", record, err)
	}
	select {
	case got := <-visible:
		if !got {
			t.Fatal("worker woke before the committed shell was visible")
		}
	case <-ctx.Done():
		t.Fatal(ctx.Err())
	}
	_, saved, err := live.BeginSessionUpdate(ctx, task)
	if err != nil || !saved.BossManaged {
		t.Fatalf("live employee update baseline unavailable: %v", err)
	}
}
