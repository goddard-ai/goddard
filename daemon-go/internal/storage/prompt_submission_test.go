package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
)

func TestPromptSubmissionCommitsQueueAndTranscriptTogether(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const promptID = "00000000-0000-4000-8000-000000000004"
	const turnID = "00000000-0000-4000-8000-000000000005"
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "New task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	row, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(row, "detail_loaded")
	row["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "old", "created_at": 1, "streaming": false}}
	row["queued_messages"] = []any{map[string]any{"id": promptID, "content": "Next task", "durable": true, "created_at": 2}}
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
	p := SubmittedPrompt{Message: "Next task", TurnID: turnID, MessageID: promptID, Presentation: &PromptPresentation{FromDurableQueue: true}}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_prompt BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = live.RecordPromptSubmitted(ctx, columns.ID, p, 5, 5000); err == nil || !strings.Contains(err.Error(), "injected") {
		t.Fatalf("expected injected write failure, got %v", err)
	}
	got, _ := live.Get(columns.ID)
	if !strings.Contains(string(got["queued_messages"]), promptID) || strings.Contains(string(got["messages"]), "Next task") {
		t.Fatalf("failed write published: %s %s", got["queued_messages"], got["messages"])
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_prompt`); err != nil {
		t.Fatal(err)
	}
	if err = live.RecordPromptSubmitted(ctx, columns.ID, p, 5, 5000); err != nil {
		t.Fatal(err)
	}
	var content string
	if err = conn.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=? AND id=?`, columns.ID, promptID).Scan(&content); err != nil || content != "Next task" {
		t.Fatalf("persisted prompt %q: %v", content, err)
	}
	got, _ = live.Get(columns.ID)
	if strings.Contains(string(got["queued_messages"]), promptID) || !strings.Contains(string(got["turns"]), turnID) {
		t.Fatalf("queue/turn: %s %s", got["queued_messages"], got["turns"])
	}
	if err = live.RecordPromptSubmitted(ctx, columns.ID, p, 6, 6000); err == nil {
		t.Fatal("consumed durable prompt accepted twice")
	}
	storedColumns, err := querySessionColumns(ctx, conn, columns.ID)
	if err != nil || len(storedColumns) != 1 {
		t.Fatalf("reload columns: %v", err)
	}
	storedSkeleton, err := ProjectSession(storedColumns[0])
	if err != nil {
		t.Fatal(err)
	}
	raw, _ = json.Marshal(storedSkeleton)
	fields = nil
	_ = json.Unmarshal(raw, &fields)
	reloaded, _, err := LoadSessionForUpdate(ctx, conn, fields)
	if err != nil {
		t.Fatal(err)
	}
	if string(reloaded["auto_title"]) != `"Next task"` || string(reloaded["auto_title_is_prompt"]) != "true" {
		t.Fatalf("reload lost prompt title: %s %s", reloaded["auto_title"], reloaded["auto_title_is_prompt"])
	}
	if strings.Contains(string(reloaded["queued_messages"]), promptID) || !strings.Contains(string(reloaded["messages"]), "Next task") {
		t.Fatalf("reload lost submission: %s %s", reloaded["queued_messages"], reloaded["messages"])
	}
}

func TestPromptSubmissionAdoptsTurnAndSuppressesEcho(t *testing.T) {
	const active = "00000000-0000-4000-8000-000000000005"
	const msg = "00000000-0000-4000-8000-000000000004"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + active + `","turn_count":1,"status":"running","started_at":1}]`), "messages": json.RawMessage(`[]`)}
	p := SubmittedPrompt{Message: "hello", TurnID: "00000000-0000-4000-8000-000000000006", MessageID: msg}
	columns, candidate, err := projectPromptSubmission(SessionColumns{}, session, p, 5, 5000)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(candidate["messages"]), `"turn_id":"`+active+`"`) {
		t.Fatalf("did not adopt active turn: %s", candidate["messages"])
	}
	_, echoed, err := projectPromptSubmission(columns, candidate, p, 6, 6000)
	if err != nil {
		t.Fatal(err)
	}
	var messages []json.RawMessage
	if json.Unmarshal(echoed["messages"], &messages) != nil || len(messages) != 1 {
		t.Fatalf("duplicate echo: %s", echoed["messages"])
	}
}

func TestPromptSubmissionKeepsReportAndPresentationOnActiveTurn(t *testing.T) {
	const active = "00000000-0000-4000-8000-000000000005"
	const msg = "00000000-0000-4000-8000-000000000004"
	session := map[string]json.RawMessage{
		"turns":    json.RawMessage(`[{"id":"` + active + `","turn_count":1,"status":"running","started_at":1}]`),
		"messages": json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","turn_id":"` + active + `","role":"user","content":"first","created_at":1,"streaming":false}]`),
	}
	report := json.RawMessage(`{"eventId":"00000000-0000-4000-8000-000000000007","employee":"00000000-0000-4000-8000-000000000008","employeeName":"M","jobTitle":"Researcher","kind":"finished","boundary":"opening"}`)
	visible := "visible"
	p := SubmittedPrompt{Message: "report @file", TurnID: "00000000-0000-4000-8000-000000000006", MessageID: msg, ReportTrigger: report, Attachments: []json.RawMessage{json.RawMessage(`{"path":"/file","mention":"file","name":"file","is_dir":false,"is_image":false}`)}, Presentation: &PromptPresentation{DisplayContent: &visible, Atoms: []json.RawMessage{json.RawMessage(`{"label":"chip","payload":"value"}`)}}}
	columns, candidate, err := projectPromptSubmission(SessionColumns{}, session, p, 5, 5000)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(candidate["messages"]), `"boundary":"steer"`) || !strings.Contains(string(candidate["messages"]), `"display_content":"visible"`) || !strings.Contains(string(candidate["messages"]), `"attachments"`) {
		t.Fatalf("missing prompt metadata: %s", candidate["messages"])
	}
	_, echoed, err := projectPromptSubmission(columns, candidate, p, 6, 6000)
	if err != nil {
		t.Fatal(err)
	}
	var messages []json.RawMessage
	if json.Unmarshal(echoed["messages"], &messages) != nil || len(messages) != 2 {
		t.Fatalf("report duplicated: %s", echoed["messages"])
	}
}

func TestPromptTitleStripsInjectedContext(t *testing.T) {
	got := promptTitle("<project-map>context</project-map>  one two three four five six seven eight")
	if got != "one two three four five six seven" {
		t.Fatalf("title %q", got)
	}
	got = promptTitle("<project-map>truncated")
	if got != "" {
		t.Fatalf("truncated context became title: %q", got)
	}
}

func TestPlanningSeedMatchesOnlyAdoptedFirstPrompt(t *testing.T) {
	marker := "{}"
	sender := "00000000-0000-4000-8000-000000000001"
	seed := SubmittedPrompt{Message: "design", TurnID: "00000000-0000-4000-8000-000000000002", MessageID: "00000000-0000-4000-8000-000000000003", SentByTask: &sender}
	cols, row, err := AdoptPlanningSeed(SessionColumns{BossManaged: true, Planning: &marker, Status: "idle"}, sessionFields{"turns": json.RawMessage("[]"), "messages": json.RawMessage("[]")}, seed, 42)
	if err != nil || !matchesPlanningSeed(cols, row, seed) {
		t.Fatal("lost adopted prompt", err)
	}
	changed := seed
	changed.SentByTask = nil
	if matchesPlanningSeed(cols, row, changed) {
		t.Fatal("changed sender")
	}
	changed = seed
	changed.Message = "other"
	if matchesPlanningSeed(cols, row, changed) {
		t.Fatal("changed request")
	}
	row["turns"] = json.RawMessage(strings.Replace(string(row["turns"]), `"provider_turn_started":false`, `"provider_turn_started":true`, 1))
	if matchesPlanningSeed(cols, row, seed) {
		t.Fatal("accepted already started turn")
	}
}
