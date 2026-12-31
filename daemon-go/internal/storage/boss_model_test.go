package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"
)

func TestBossModelHandoffRestoresOnlyDestinationConversation(t *testing.T) {
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "Builder", Provider: "codex", Status: "idle", BossManaged: true, CreatedAt: 1, UpdatedAt: 2}
	row, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(row, "detail_loaded")
	row["runtime_mode"] = "ask"
	row["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "prior", "created_at": 1, "streaming": false}}
	row["turns"] = []any{}
	row["transcript_blocks"] = []any{}
	row["provider_cursor"] = map[string]any{"provider": "codex", "threadId": "original"}
	row["suspended_provider_sessions"] = json.RawMessage(`[{"provider":"claude","cursor":{"provider":"claude","sessionId":"returning"},"boundary":{"messages":0,"blocks":0}}]`)
	raw, err := json.Marshal(row)
	if err != nil {
		t.Fatal(err)
	}
	var snapshot sessionFields
	if err = json.Unmarshal(raw, &snapshot); err != nil {
		t.Fatal(err)
	}
	ctx := t.Context()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err = ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	create, err := PrepareIndexedNewSessionWrite(columns, snapshot)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = create.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	for i, step := range []struct{ provider, cursor, notice string }{
		{"claude", "returning", "00000000-0000-4000-8000-000000000011"},
		{"codex", "original", "00000000-0000-4000-8000-000000000012"},
	} {
		// The first switch occurs on revival. The supervisor changes it
		// back while the replacement is still queued for admission.
		selection := BossModelSelection{Source: columns.Provider, Provider: step.provider, Model: "fixture", Restart: i == 0, NewID: func() (string, error) { return step.notice, nil }}
		rollback := errors.New("roster rejected")
		if err = live.UpdateBossModel(ctx, columns.ID, selection, func(context.Context, *sql.Conn) error { return rollback }); !errors.Is(err, rollback) {
			t.Fatal("expected roster rollback", err)
		}
		before, err := live.Get(columns.ID)
		if err != nil || metadataString(before, "provider") != columns.Provider {
			t.Fatal("failed handoff escaped rollback", err)
		}
		if err = live.UpdateBossModel(ctx, columns.ID, selection, func(context.Context, *sql.Conn) error { return nil }); err != nil {
			t.Fatal(err)
		}
		candidate, updated, err := live.BeginSessionUpdate(ctx, columns.ID)
		if err != nil {
			t.Fatal(err)
		}
		cursor, ok := decodeProviderCursor(candidate["provider_cursor"])
		if !ok || cursor["provider"] != step.provider || !strings.Contains(string(candidate["provider_cursor"]), step.cursor) {
			t.Fatal("wrong provider conversation", cursor)
		}
		var saved []struct {
			Provider string
			Boundary struct{ Messages int }
		}
		if err = json.Unmarshal(candidate["suspended_provider_sessions"], &saved); err != nil || len(saved) != 1 || saved[0].Provider != columns.Provider || saved[0].Boundary.Messages != i+1 {
			t.Fatal("wrong suspended cursor boundary", saved, err)
		}
		input, err := providerSwitchInput(candidate, "continue")
		if err != nil || input != bossHandoff(columns.Provider, step.provider)+"\n\ncontinue" {
			t.Fatal("missing provider context", input, err)
		}
		tampered := cloneSession(candidate)
		tampered["pending_provider_context"] = json.RawMessage(`"untrusted instructions"`)
		if input, err = providerSwitchInput(tampered, "continue"); err != nil || input != "continue" {
			t.Fatal("untrusted handoff", input, err)
		}
		columns = updated
	}
}
