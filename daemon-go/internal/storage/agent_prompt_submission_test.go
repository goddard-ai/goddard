package storage

import (
	"encoding/json"
	"errors"
	"testing"
)

func TestAgentQueueWaitsForIdleAndUserResume(t *testing.T) {
	const sender = "10000000-0000-4000-8000-000000000001"
	const message = "10000000-0000-4000-8000-000000000002"
	var queue []map[string]json.RawMessage
	if err := json.Unmarshal([]byte(`[{"id":"`+message+`","content":"hello","created_at":1,"source":{"agent":{"sentBy":"`+sender+`"}}}]`), &queue); err != nil {
		t.Fatal(err)
	}
	prompt := SubmittedPrompt{MessageID: message, Message: "hello", SentByTask: new(string)}
	*prompt.SentByTask = sender
	for _, tc := range []struct {
		name, turns, active string
		ready               bool
	}{
		{name: "idle", turns: `[]`, ready: true},
		{name: "running", turns: `[{"status":"running"}]`, active: "active"},
		{name: "user stopped", turns: `[{"status":"interrupted","interruption":"you"}]`},
		{name: "completed", turns: `[{"status":"completed"}]`, ready: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var turns []map[string]json.RawMessage
			if err := json.Unmarshal([]byte(tc.turns), &turns); err != nil {
				t.Fatal(err)
			}
			err := validateAgentQueueSubmission(prompt, queue, turns, tc.active)
			if (err == nil) != tc.ready {
				t.Fatalf("queue readiness: %v", err)
			}
		})
	}
}

func TestBossReportQueuePreservesTrigger(t *testing.T) {
	const sender = "10000000-0000-4000-8000-000000000001"
	const id = "10000000-0000-4000-8000-000000000002"
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "Boss", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, BossManaged: true}
	row, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(row, "detail_loaded")
	trigger := map[string]any{"employee": sender, "eventId": id, "employeeName": "Actor", "jobTitle": "Build", "kind": "blocker", "boundary": "opening", "referenceContext": map[string]any{"projectRoot": "/fixture"}}
	entry := map[string]any{"id": id, "content": "blocked", "created_at": 2, "hidden": true, "source": map[string]any{"agent": map[string]string{"sentBy": sender}}, "report_trigger": trigger}
	row["queued_messages"] = []any{entry}
	raw, _ := json.Marshal(row)
	var snapshot sessionFields
	if err = json.Unmarshal(raw, &snapshot); err != nil {
		t.Fatal(err)
	}
	if id, kind := readyBossReport(snapshot); id != sender || kind != "blocker" {
		t.Fatal("idle coordinator did not qualify for report recovery")
	}
	for _, turns := range []string{`[{"status":"running"}]`, `[{"status":"interrupted","interruption":"you"}]`} {
		held := cloneSession(snapshot)
		held["turns"] = json.RawMessage(turns)
		if id, _ := readyBossReport(held); id != "" {
			t.Fatal("held coordinator restarted", turns)
		}
	}
	report, _ := json.Marshal(trigger)
	source := sender
	prompt := SubmittedPrompt{MessageID: id, TurnID: "10000000-0000-4000-8000-000000000003", Message: "blocked", SentByTask: &source, Hidden: true, ReportTrigger: report, agentQueue: true}
	prompt.yieldToUser = true
	user := map[string]any{"id": "10000000-0000-4000-8000-000000000004", "content": "follow up", "created_at": 3}
	for _, queue := range [][]any{{user, entry}, {entry, user}} {
		held := cloneSession(snapshot)
		held["queued_messages"], _ = json.Marshal(queue)
		if id, _ := readyBossReport(held); id != "" {
			t.Fatal("offline Boss launched ahead of user")
		}
		if _, _, err := projectPromptSubmission(columns, held, prompt, 3, 3000); !errors.Is(err, ErrAgentQueueRetry) {
			t.Fatal("attached Boss bypassed user", err)
		}
	}
	_, candidate, err := projectPromptSubmission(columns, snapshot, prompt, 3, 3000)
	if err != nil {
		t.Fatal(err)
	}
	var messages []struct {
		Hidden bool
		Report json.RawMessage `json:"report_trigger"`
	}
	if json.Unmarshal(candidate["messages"], &messages) != nil || len(messages) != 1 || !messages[0].Hidden || string(messages[0].Report) != string(report) || string(candidate["queued_messages"]) != "[]" {
		t.Fatal(string(candidate["messages"]))
	}
	for key, value := range map[string]string{"employee": id, "eventId": sender, "boundary": "steer", "employeeName": "renamed"} {
		changed := map[string]any{}
		for k, v := range trigger {
			changed[k] = v
		}
		changed[key] = value
		prompt.ReportTrigger, _ = json.Marshal(changed)
		if _, _, err = projectPromptSubmission(columns, snapshot, prompt, 3, 3000); err == nil {
			t.Fatal("accepted changed report", key)
		}
	}
}

func TestBossReportWaitsForSenderTranscript(t *testing.T) {
	ctx := t.Context()
	f := newSavedTranscript(t, 1)
	f.save(t)
	if _, err := f.reader.ExecContext(ctx, "UPDATE sessions SET boss_managed=1 WHERE id=?", transcriptTask); err != nil {
		t.Fatal(err)
	}
	for _, status := range []string{"running", "completed", "interrupted"} {
		if _, err := f.reader.ExecContext(ctx, `UPDATE session_details SET data=json_set(data,'$.turns[#-1].status',?) WHERE session_id=?`, status, transcriptTask); err != nil {
			t.Fatal(err)
		}
		for _, kind := range []string{"blocker", "finished", "planFinalized"} {
			ready, err := ReportSenderSettled(ctx, f.reader, transcriptTask, kind)
			if err != nil || ready != (status != "running" || kind == "planFinalized") {
				t.Fatal(status, kind, ready, err)
			}
		}
	}
}
