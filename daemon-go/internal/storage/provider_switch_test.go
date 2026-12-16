package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
)

func TestProviderSwitchCommitsHandoffAtomicallyAndFencesRuntime(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const noticeID = "00000000-0000-4000-8000-000000000011"
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "New task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	title := "A useful title"
	columns.AutoTitle = &title
	row, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(row, "detail_loaded")
	row["auto_title_is_prompt"] = true
	row["provider_cursor"] = map[string]any{"provider": "codex", "threadId": "outgoing"}
	row["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "old", "created_at": 1, "streaming": false}}
	config := map[string]any{"provider": "codex", "options": map[string]any{"mode": "auto"}}
	row["queued_messages"] = []any{
		map[string]any{"id": "00000000-0000-4000-8000-000000000004", "content": "user", "created_at": 2, "configuration": config},
		map[string]any{"id": "00000000-0000-4000-8000-000000000005", "content": "agent", "created_at": 3, "configuration": config, "source": map[string]any{"agent": map[string]any{"sentBy": nil}}},
	}
	raw, _ := json.Marshal(row)
	var fields sessionFields
	_ = json.Unmarshal(raw, &fields)
	create, err := PrepareIndexedNewSessionWrite(columns, fields)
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
	skeleton, _ := ProjectSession(columns)
	raw, _ = json.Marshal(skeleton)
	fields = nil
	_ = json.Unmarshal(raw, &fields)
	live := NewLiveSessions(db)
	if err = live.Put(fields); err != nil {
		t.Fatal(err)
	}
	snapshot, actualColumns, err := live.BeginSessionUpdate(ctx, columns.ID)
	if err != nil {
		t.Fatal(err)
	}
	request := ProviderSwitch{Source: "codex", Messages: 1, Configuration: json.RawMessage(`{"provider":"claude","options":{"mode":"ask","model":"new"}}`), Handoff: "earlier history", NoticeID: noticeID, NoticeText: func(from, to string, restarted bool) string { return from + " to " + to }, Now: 10}
	stale := request
	stale.Messages = 2
	if _, err = PrepareProviderSwitch(snapshot, actualColumns, stale); err == nil {
		t.Fatal("accepted stale boundary")
	}
	stale = request
	stale.HistoryGeneration = 1
	if _, err = PrepareProviderSwitch(snapshot, actualColumns, stale); err == nil {
		t.Fatal("accepted stale history")
	}
	for _, item := range []struct{ field, value string }{{"status", `"working"`}, {"archived_at", `4`}} {
		changed := cloneSession(snapshot)
		changed[item.field] = json.RawMessage(item.value)
		if _, err = PrepareProviderSwitch(changed, actualColumns, request); err == nil {
			t.Fatalf("accepted %s", item.field)
		}
	}
	future := cloneSession(snapshot)
	future["updated_at"] = json.RawMessage(`100`)
	titleSwitch, err := PrepareProviderSwitch(future, actualColumns, request)
	if err != nil || string(titleSwitch.Candidate["updated_at"]) != `10` {
		t.Fatalf("preserving the auto-title must refresh the timestamp: %s %v", titleSwitch.Candidate["updated_at"], err)
	}
	change, err := PrepareProviderSwitch(snapshot, actualColumns, request)
	if err != nil {
		t.Fatal(err)
	}
	link := StableLink{SessionID: columns.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000006", RuntimeInstance: "00000000-0000-4000-8000-000000000007", Generation: 1, Status: "live", UpdatedAt: 1}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	if err = live.CommitProviderSwitch(ctx, change); err == nil {
		t.Fatal("committed with a surviving stable runtime")
	}
	got, _ := live.Get(columns.ID)
	if string(got["provider"]) != `"codex"` {
		t.Fatal("failed switch changed live state")
	}
	if _, err = conn.ExecContext(ctx, `DELETE FROM stable_runtime_links WHERE session_id=?`, columns.ID); err != nil {
		t.Fatal(err)
	}
	orphan := StableSubmission{MessageID: "00000000-0000-4000-8000-000000000012", ProductTurnID: "00000000-0000-4000-8000-000000000013", DeliveryID: "00000000-0000-4000-8000-000000000014", RuntimeTurnID: "00000000-0000-4000-8000-000000000015", PermitCommandID: "00000000-0000-4000-8000-000000000016", SubmitCommandID: "00000000-0000-4000-8000-000000000017"}
	if err = insertStableSubmissionIntent(ctx, conn, link, orphan); err != nil {
		t.Fatal(err)
	}
	if err = live.CommitProviderSwitch(ctx, change); err == nil {
		t.Fatal("committed with an unresolved orphaned delivery")
	}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_submission_intents SET phase='cancelled' WHERE submit_command_id=?`, orphan.SubmitCommandID); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_switch BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = live.CommitProviderSwitch(ctx, change); err == nil || !strings.Contains(err.Error(), "injected") {
		t.Fatalf("expected rollback: %v", err)
	}
	got, _ = live.Get(columns.ID)
	if string(got["provider"]) != `"codex"` {
		t.Fatal("failed transaction published switch")
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_switch`); err != nil {
		t.Fatal(err)
	}
	if err = live.CommitProviderSwitch(ctx, change); err != nil {
		t.Fatal(err)
	}
	stored, err := querySessionColumns(ctx, conn, columns.ID)
	if err != nil || len(stored) != 1 {
		t.Fatalf("reload columns: %v", err)
	}
	skeleton, _ = ProjectSession(stored[0])
	raw, _ = json.Marshal(skeleton)
	fields = nil
	_ = json.Unmarshal(raw, &fields)
	reloaded, _, err := LoadSessionForUpdate(ctx, conn, fields)
	if err != nil {
		t.Fatal(err)
	}
	if string(reloaded["provider"]) != `"claude"` || string(reloaded["title"]) != `"A useful title"` || string(reloaded["pending_provider_context"]) != `"earlier history"` || !strings.Contains(string(reloaded["suspended_provider_sessions"]), "outgoing") || !strings.Contains(string(reloaded["messages"]), noticeID) {
		t.Fatalf("reloaded switch lost state: %+v", reloaded)
	}
	var queue []map[string]json.RawMessage
	if err = json.Unmarshal(reloaded["queued_messages"], &queue); err != nil || len(queue) != 2 || queue[0]["configuration"] != nil || queue[1]["configuration"] == nil {
		t.Fatalf("queue ownership: %s %v", reloaded["queued_messages"], err)
	}
	if err = live.CommitProviderSwitch(ctx, change); err == nil {
		t.Fatal("accepted stale switch a second time")
	}
}
