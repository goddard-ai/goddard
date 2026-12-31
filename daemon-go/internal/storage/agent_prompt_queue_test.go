package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"sync"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestAgentPromptQueueCommitsOnlyWithAuthority(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	row, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(row, "detail_loaded")
	row["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "prior", "created_at": 1, "streaming": false}}
	raw, _ := json.Marshal(row)
	var fields sessionFields
	if err = json.Unmarshal(raw, &fields); err != nil {
		t.Fatal(err)
	}
	write, err := PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = write.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	const id = "00000000-0000-4000-8000-000000000004"
	const sender = "00000000-0000-4000-8000-000000000005"
	reject := func(context.Context, *sql.Conn) error { return errors.New("owner replaced") }
	if _, err = live.EnqueueAgentPrompt(ctx, liveTestID, id, sender, "message", 3, reject); err == nil {
		t.Fatal("replaced owner queued a prompt")
	}
	if got, err := live.Get(liveTestID); err != nil || strings.Contains(string(got["queued_messages"]), id) {
		t.Fatalf("rejected prompt was published: %s %v", got["queued_messages"], err)
	}
	reloaded, _, err := LoadSessionForUpdate(ctx, conn, fields)
	if err != nil || strings.Contains(string(reloaded["queued_messages"]), id) {
		t.Fatalf("rejected prompt was persisted: %s %v", reloaded["queued_messages"], err)
	}
	calls := 0
	authorize := func(ctx context.Context, transaction *sql.Conn) error {
		calls++
		var exists bool
		return transaction.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?)`, liveTestID).Scan(&exists)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_agent_queue BEFORE UPDATE ON session_details BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = live.EnqueueAgentPrompt(ctx, liveTestID, id, sender, "message", 3, authorize); err == nil {
		t.Fatal("failed queue transaction was accepted")
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_agent_queue`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_transcript_rewrite BEFORE UPDATE ON transcript_heads BEGIN SELECT RAISE(ABORT,'unexpected transcript write'); END`); err != nil {
		t.Fatal(err)
	}
	entries, err := live.EnqueueAgentPrompt(ctx, liveTestID, id, sender, "message", 3, authorize)
	if err != nil || len(entries) != 1 || calls == 0 || !strings.Contains(string(entries[0]), sender) {
		t.Fatalf("queue: %s %v", entries, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_transcript_rewrite`); err != nil {
		t.Fatal(err)
	}
	if _, err = live.EnqueueAgentPrompt(ctx, liveTestID, id, sender, "different", 4, authorize); err == nil {
		t.Fatal("reused queued identity was accepted")
	}
	reloaded, _, err = LoadSessionForUpdate(ctx, conn, fields)
	if err != nil || !strings.Contains(string(reloaded["queued_messages"]), `"agent"`) || !strings.Contains(string(reloaded["queued_messages"]), sender) {
		t.Fatalf("saved queue: %s %v", reloaded["queued_messages"], err)
	}
	if !live.LocalPromptIdle(liveTestID) || !HasLocalPrompt(reloaded, sender, id) || HasLocalPrompt(reloaded, liveTestID, id) || HasLocalPrompt(reloaded, sender, sender) {
		t.Fatal("idle wake lost task, sender or message identity")
	}
	remaining, err := live.CancelAgentQueuedPrompt(ctx, liveTestID, id, 5)
	if err != nil || len(remaining) != 0 {
		t.Fatalf("cancel: %s %v", remaining, err)
	}
	if after, err := live.Get(liveTestID); err != nil || HasLocalPrompt(after, sender, id) {
		t.Fatalf("canceled prompt can still start a provider: %v", err)
	}
	const concurrentID = "00000000-0000-4000-8000-000000000006"
	var wg sync.WaitGroup
	results := make(chan error, 2)
	for range 2 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			_, err := live.EnqueueAgentPrompt(ctx, liveTestID, concurrentID, sender, "concurrent", 6, func(context.Context, *sql.Conn) error { return nil })
			results <- err
		}()
	}
	wg.Wait()
	close(results)
	success := 0
	for err := range results {
		if err == nil {
			success++
		}
	}
	if success != 1 {
		t.Fatalf("concurrent queue writes succeeded %d times", success)
	}
	reloaded, _, err = LoadSessionForUpdate(ctx, conn, fields)
	if err != nil || strings.Count(string(reloaded["queued_messages"]), concurrentID) != 1 {
		t.Fatalf("concurrent queue: %s %v", reloaded["queued_messages"], err)
	}

	const clientID = "00000000-0000-4000-8000-000000000007"
	raw = json.RawMessage(`{"type":"agentPrompt","taskId":"` + liveTestID + `","prompt":"client"}`)
	scoped := runtimeipc.WithIngressAuthority(ctx, runtimeipc.IngressAuthority{})
	if _, err := live.ResolveClientPrompt(scoped, raw, clientID, ""); !errors.Is(err, ErrAgentPromptDenied) {
		t.Fatal("host ingress used the desktop queue")
	}
	prompt, err := live.ResolveClientPrompt(ctx, raw, clientID, "")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = live.EnqueueClientPrompt(ctx, prompt, nil, 7, reject); err == nil {
		t.Fatal("stale desktop authority accepted")
	}
	if _, err = live.EnqueueClientPrompt(ctx, prompt, nil, 7, func(context.Context, *sql.Conn) error { return nil }); err != nil {
		t.Fatal(err)
	}
	reloaded, _, err = LoadSessionForUpdate(ctx, conn, fields)
	if err != nil || !HasLocalPrompt(reloaded, "", clientID) || HasLocalPrompt(reloaded, sender, clientID) || HasLocalPrompt(reloaded, "", concurrentID) {
		t.Fatalf("desktop and agent wakes must not cross: %v", err)
	}
}
