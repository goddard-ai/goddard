package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestUserSteerSubmissionPersistsAndDeduplicates(t *testing.T) {
	f := newSavedTranscript(t, 1)
	f.save(t)
	ctx := t.Context()
	first := "00000000-0000-4000-8000-000000000020"
	second := "00000000-0000-4000-8000-000000000021"
	msg := func(id, content string, at int, durable bool) json.RawMessage {
		raw, _ := json.Marshal(map[string]any{"id": id, "content": content, "created_at": at, "durable": durable})
		return raw
	}
	pending, err := f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "later", msg(first, "later", 8, false), false, 12)
	if err != nil || !pending {
		t.Fatalf("first: %v %v", pending, err)
	}
	pending, err = f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "earlier", msg(second, "earlier", 7, false), false, 13)
	if err != nil || !pending {
		t.Fatalf("second: %v %v", pending, err)
	}
	pending, err = f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "later", msg(first, "later", 8, false), false, 14)
	if err != nil || !pending {
		t.Fatalf("retry: %v %v", pending, err)
	}
	if _, err = f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "different", msg(first, "different", 8, false), false, 14); err == nil {
		t.Fatal("accepted conflicting retry")
	}
	if _, err = f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "missing", msg("00000000-0000-4000-8000-000000000022", "missing", 9, true), false, 14); err == nil {
		t.Fatal("recreated missing durable queue entry")
	}
	if _, err = f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "hidden", json.RawMessage(`{"id":"00000000-0000-4000-8000-000000000023","content":"hidden","created_at":9,"hidden":true}`), false, 14); err == nil {
		t.Fatal("accepted hidden user submission")
	}
	pending, err = f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "question 0", msg(f.ids[0], "question 0", 1, false), false, 14)
	if err != nil || pending {
		t.Fatalf("accepted transcript retry: %v %v", pending, err)
	}
	durableID := "00000000-0000-4000-8000-000000000024"
	if err = f.writer.SetDesktopQueuedPrompt(ctx, transcriptTask, durableID, msg(durableID, "original", 9, false)); err != nil {
		t.Fatal(err)
	}
	pending, err = f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "stale text", msg(durableID, "stale text", 9, true), false, 14)
	if err != nil || !pending {
		t.Fatalf("durable retry: %v %v", pending, err)
	}
	if _, err = f.reader.ExecContext(ctx, `CREATE TRIGGER reject_steer BEFORE UPDATE ON transcript_heads BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	failureID := "00000000-0000-4000-8000-000000000025"
	if _, err = f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "not persisted", msg(failureID, "not persisted", 10, false), false, 15); err == nil {
		t.Fatal("accepted failed steer write")
	}
	if _, err = f.reader.ExecContext(ctx, `DROP TRIGGER reject_steer`); err != nil {
		t.Fatal(err)
	}
	restarted := persistedCatalog(t, f.writer.db)
	snapshot, _, err := restarted.BeginSessionUpdate(ctx, transcriptTask)
	if err != nil {
		t.Fatal(err)
	}
	queue := string(snapshot["queued_messages"])
	if strings.Count(queue, first) != 1 || strings.Index(queue, second) > strings.Index(queue, first) || strings.Contains(queue, failureID) || !strings.Contains(queue, "original") || strings.Contains(queue, "stale text") || string(snapshot["updated_at"]) != "13" {
		t.Fatalf("reloaded queue %s updated %s", queue, snapshot["updated_at"])
	}
}
