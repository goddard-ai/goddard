package storage

import (
	"context"
	"database/sql"
	"path/filepath"
	"testing"
)

func TestAgentChildPersistsWindow(t *testing.T) {
	ctx := t.Context()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	_ = conn.Close()
	live := NewLiveSessions(db)
	project := Project{ID: "00000000-0000-4000-8000-000000000002", Path: t.TempDir(), Name: "Project"}
	window := "1m"
	child := AgentChild{ClientRequest: true, Mode: "autoAcceptEdits", ID: liveTestID, Model: "model", Provider: "claude", Title: "Task", ContextWindow: &window,
		FirstPrompt: SubmittedPrompt{Message: "Prompt", TurnID: "00000000-0000-4000-8000-000000000003", MessageID: "00000000-0000-4000-8000-000000000004"},
		Authorize:   func(context.Context, *sql.Conn, string, string) error { return nil }}
	if err := live.CreateAgentChild(ctx, child, project, true, 1); err != nil {
		t.Fatal(err)
	}
	row, cols, err := live.BeginSessionUpdate(ctx, child.ID)
	if err != nil || jsonString(row["context_window"]) != "1m" {
		t.Fatalf("lost saved child context: %v", err)
	}
	if _, err := stableLaunchPayload(StableAdmissionOptions{Provider: "claude", Mode: child.Mode, CWD: project.Path, Binary: "/tmp/claude", ContextWindow: &window}, row, cols); err != nil {
		t.Fatal(err)
	}
}
