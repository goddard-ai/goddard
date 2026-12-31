package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestAcceptedUserSteerCommitsQueueAndTranscriptTogether(t *testing.T) {
	f := newSavedTranscript(t, 1)
	f.turns[0]["status"] = "running"
	delete(f.turns[0], "completed_at")
	f.save(t)
	ctx := t.Context()
	id := "00000000-0000-4000-8000-000000000020"
	queued := json.RawMessage(`{"id":"` + id + `","content":"provider text","display_content":"visible text","atoms":[{"label":"chip","payload":"value"}],"created_at":7}`)
	if pending, err := f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "provider text", queued, false, 9); err != nil || !pending {
		t.Fatalf("queue: %v %v", pending, err)
	}
	if _, err := f.reader.ExecContext(ctx, `CREATE TRIGGER reject_accept BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err := f.writer.RecordAcceptedUserSteer(ctx, transcriptTask, id, "provider text", 10, 10000); err == nil {
		t.Fatal("accepted failed transaction")
	}
	failed, err := f.writer.Get(transcriptTask)
	if err != nil || !strings.Contains(string(failed["queued_messages"]), id) || strings.Contains(string(failed["messages"]), id) {
		t.Fatalf("failed write published: queue=%s messages=%s %v", failed["queued_messages"], failed["messages"], err)
	}
	if _, err = f.reader.ExecContext(ctx, `DROP TRIGGER reject_accept`); err != nil {
		t.Fatal(err)
	}
	if recorded, err := f.writer.RecordAcceptedUserSteer(ctx, transcriptTask, id, "provider text", 10, 10000); err != nil || !recorded {
		t.Fatalf("accept: %v %v", recorded, err)
	}
	if recorded, err := f.writer.RecordAcceptedUserSteer(ctx, transcriptTask, id, "provider text", 11, 11000); err != nil || !recorded {
		t.Fatalf("retry: %v %v", recorded, err)
	}
	restarted := persistedCatalog(t, f.writer.db)
	session, _, err := restarted.BeginSessionUpdate(ctx, transcriptTask)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(session["queued_messages"]), id) || strings.Count(string(session["messages"]), id) != 1 || !strings.Contains(string(session["messages"]), "visible text") || !strings.Contains(string(session["messages"]), `"label":"chip"`) || string(session["last_reply_at"]) != "10" {
		t.Fatalf("queue=%s messages=%s last=%s", session["queued_messages"], session["messages"], session["last_reply_at"])
	}
}

func TestAcceptedUserSteerAfterTurnKeepsQueue(t *testing.T) {
	f := newSavedTranscript(t, 1)
	f.save(t)
	ctx := t.Context()
	id := "00000000-0000-4000-8000-000000000020"
	raw := json.RawMessage(`{"id":"` + id + `","content":"later","created_at":7}`)
	if _, err := f.writer.RecordUserSteerSubmission(ctx, transcriptTask, "later", raw, false, 9); err != nil {
		t.Fatal(err)
	}
	if recorded, err := f.writer.RecordAcceptedUserSteer(ctx, transcriptTask, id, "later", 10, 10000); err != nil || recorded {
		t.Fatalf("late acceptance: %v %v", recorded, err)
	}
	session, err := f.writer.Get(transcriptTask)
	if err != nil || !strings.Contains(string(session["queued_messages"]), id) {
		t.Fatalf("queue lost: %s %v", session["queued_messages"], err)
	}
}

func TestAcceptedUserSteerAdoptsPreviewAndKeepsConflict(t *testing.T) {
	f := newSavedTranscript(t, 1)
	f.turns[0]["status"] = "running"
	delete(f.turns[0], "completed_at")
	id := "00000000-0000-4000-8000-000000000020"
	f.messages = append(f.messages, map[string]any{"id": id, "role": "user", "content": "preview", "created_at": 7, "streaming": false})
	session := f.session(t)
	session["queued_messages"] = json.RawMessage(`[{"id":"` + id + `","content":"provider text","display_content":"visible text","created_at":7}]`)
	session["work_activity"] = json.RawMessage(`{"at":9000,"landed":false,"land_conflict":"pending"}`)
	saveMessageSession(t, f.root, f.writer, session)
	recorded, err := f.writer.RecordAcceptedUserSteer(t.Context(), transcriptTask, id, "provider text", 10, 10000)
	if err != nil || !recorded {
		t.Fatalf("accept: %v %v", recorded, err)
	}
	got, _, err := f.writer.BeginSessionUpdate(t.Context(), transcriptTask)
	if err != nil {
		t.Fatal(err)
	}
	var messages []map[string]any
	if err = json.Unmarshal(got["messages"], &messages); err != nil {
		t.Fatal(err)
	}
	var found map[string]any
	for _, m := range messages {
		if m["id"] == id {
			found = m
			break
		}
	}
	if found == nil || found["content"] != "provider text" || found["display_content"] != "visible text" || found["turn_id"] != f.turns[0]["id"] || strings.Contains(string(got["queued_messages"]), id) || !strings.Contains(string(got["work_activity"]), `"land_conflict":"pending"`) {
		t.Fatalf("message=%v queue=%s activity=%s", found, got["queued_messages"], got["work_activity"])
	}
}

func TestLateUserSteerKeepsOriginalTurn(t *testing.T) {
	const original = "00000000-0000-4000-8000-000000000081"
	const next = "00000000-0000-4000-8000-000000000082"
	const delivery = "00000000-0000-4000-8000-000000000083"
	const native = "00000000-0000-4000-8000-000000000084"
	session := sessionFields{
		"messages":        json.RawMessage(`[]`),
		"turns":           json.RawMessage(`[{"id":"` + original + `","status":"completed"},{"id":"` + next + `","status":"running"}]`),
		"queued_messages": json.RawMessage(`[{"id":"` + delivery + `","content":"steer","display_content":"shown","created_at":7}]`),
	}
	state := StableProjectionState{RuntimeTurnProducts: map[string]string{native: original}, SettledRuntimeTurns: map[string]bool{native: true}}
	event := json.RawMessage(`{"event":{"kind":"userSteerAccepted","deliveryId":"` + delivery + `","turnId":"` + native + `","message":"steer","hidden":false}}`)
	var emitted []StableDriverEvent
	_, candidate, err := projectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{event}, 10, 10000, func() (string, error) { return "", nil }, &state, &emitted, nil)
	if err != nil {
		t.Fatal(err)
	}
	var messages []sessionFields
	if json.Unmarshal(candidate["messages"], &messages) != nil || len(messages) != 1 || jsonString(messages[0]["turn_id"]) != original || jsonString(messages[0]["display_content"]) != "shown" || string(candidate["queued_messages"]) != "[]" || len(emitted) != 1 || emitted[0].Kind != "steerAccepted" {
		t.Fatalf("late acceptance: %s %+v", candidate["messages"], emitted)
	}
}
