package storage

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"reflect"
	"strings"
	"testing"
)

type rustSessionResult struct {
	Adopted      bool
	Session      sessionFields
	NativeID     *string
	DisplayTitle string
	AgentOwned   []bool
}

func rustSessionModel(t *testing.T, binary string, fields sessionFields, actions map[string]any) rustSessionResult {
	t.Helper()
	input := map[string]any{"fields": fields}
	for name, value := range actions {
		input[name] = value
	}
	data, err := json.Marshal(input)
	if err != nil {
		t.Fatal(err)
	}
	cmd := exec.CommandContext(t.Context(), binary)
	cmd.Stdin = bytes.NewReader(data)
	output, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("Rust session model: %v %s", err, output)
	}
	var result rustSessionResult
	if err := json.Unmarshal(output, &result); err != nil {
		t.Fatal(err)
	}
	return result
}

func compareSessionFields(t *testing.T, got, want sessionFields, keys ...string) {
	t.Helper()
	for _, key := range keys {
		var a, b any
		if got[key] != nil {
			if err := json.Unmarshal(got[key], &a); err != nil {
				t.Fatal(err)
			}
		}
		if want[key] != nil {
			if err := json.Unmarshal(want[key], &b); err != nil {
				t.Fatal(err)
			}
		}
		if (got[key] == nil) != (want[key] == nil) || !reflect.DeepEqual(a, b) {
			t.Errorf("%s Go %s Rust %s", key, got[key], want[key])
		}
	}
}

func TestSessionModelMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_SESSION_MODEL_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_SESSION_MODEL_ORACLE to the Rust session model oracle")
	}
	// Decode the same legacy input independently, then check that Rust accepts the Go rewrite.
	roundTrip := func(t *testing.T, fields sessionFields, keys ...string) (sessionFields, rustSessionResult) {
		t.Helper()
		rust := rustSessionModel(t, binary, fields, nil)
		input := cloneSession(rust.Session)
		for key, value := range fields {
			input[key] = value
		}
		data, err := json.Marshal(input)
		if err != nil {
			t.Fatal(err)
		}
		got, err := decodeDetailFields(data)
		if err != nil {
			t.Fatal(err)
		}
		compareSessionFields(t, got, rust.Session, keys...)
		replay := rustSessionModel(t, binary, got, nil)
		compareSessionFields(t, replay.Session, rust.Session, keys...)
		return got, replay
	}
	for _, tc := range []struct{ provider, id, extra string }{
		{"devin", "ses_dev", ""},
		{"droid", "ses_dro", ""},
		{"openCode", "ses_abc", `,"directory":"/work/waku"`},
		{"openCode2", "ses_beta", `,"directory":"/work/waku"`},
		{"openCode", "ses_v1", ""},
		{"claude", "session-1", `,"resumeAt":"message-9"`},
		{"cursor", "", `,"forkContext":"[]"`},
	} {
		t.Run(tc.provider+"/"+tc.id, func(t *testing.T) {
			fields := sessionSaveFields(`{"provider":"` + tc.provider + `","provider_cursor":{"provider":"` + tc.provider + `","sessionId":"` + tc.id + `"` + tc.extra + `}}`)
			got, rust := roundTrip(t, fields, "provider", "provider_cursor")
			cursor, ok := decodeProviderCursor(got["provider_cursor"])
			if !ok || cursor["sessionId"] != tc.id || cursor["provider"] != jsonString(got["provider"]) {
				t.Fatalf("cursor: %+v", cursor)
			}
			if tc.id != "" && (rust.NativeID == nil || *rust.NativeID != tc.id) {
				t.Fatal("lost native session identity")
			}
			if tc.id == "ses_v1" {
				if _, exists := cursor["directory"]; exists {
					t.Fatal("legacy directory must remain absent")
				}
			}
		})
	}
	const first = "00000000-0000-4000-8000-000000000001"
	const second = "00000000-0000-4000-8000-000000000002"
	const turn = "00000000-0000-4000-8000-000000000003"
	t.Run("queue", func(t *testing.T) {
		fields := sessionSaveFields(`{"queued_messages":[
 {"id":"` + first + `","content":"first follow-up","created_at":1,"configuration":{"provider":"codex","options":{"mode":"fullAccess","model":"selected-model","reasoningEffort":"high","serviceTier":"fast","contextWindow":"long"}}},
 {"id":"` + second + `","content":"second follow-up","created_at":2}]}`)
		got, _ := roundTrip(t, fields, "queued_messages")
		queue, err := savedQueue(got)
		if err != nil || len(queue) != 2 || queue[0].id != first || queue[1].id != second {
			t.Fatalf("queue identities: %v", err)
		}
		legacy, rust := roundTrip(t, sessionFields{}, "queued_messages")
		if queue, err := savedQueue(legacy); err != nil || len(queue) != 0 || len(rust.AgentOwned) != 0 {
			t.Fatal("legacy queue was not empty")
		}
	})
	t.Run("ownership", func(t *testing.T) {
		fields := sessionSaveFields(`{"queued_messages":[
 {"id":"` + first + `","content":"follow-up","created_at":1},
 {"id":"` + second + `","content":"from an agent","created_at":2,"source":{"agent":{"sentBy":"` + turn + `"}}}]}`)
		got, rust := roundTrip(t, fields, "queued_messages")
		queue, err := savedQueue(got)
		if err != nil || len(queue) != 2 || queue[0].owned || !queue[1].owned || !reflect.DeepEqual(rust.AgentOwned, []bool{false, true}) {
			t.Fatalf("queue ownership: %v", err)
		}
	})
	t.Run("adopt", func(t *testing.T) {
		fields := liveFixture("New task", true)
		fields["queued_messages"] = json.RawMessage(`[
 {"id":"` + first + `","content":"parked prompt","created_at":1,"source":{"agent":{"sentBy":null}}},
 {"id":"` + second + `","content":"user draft","created_at":2}]`)
		rust := rustSessionModel(t, binary, fields, map[string]any{"submission": map[string]string{"message": "parked prompt", "turn_id": turn, "message_id": first}})
		prompt := SubmittedPrompt{Message: "parked prompt", MessageID: first, TurnID: turn}
		_, got, err := projectPromptSubmission(taskColumns(liveTestID), fields, prompt, 5, 5000)
		if err != nil {
			t.Fatal(err)
		}
		if !rust.Adopted {
			t.Fatal("Rust rejected the queued submission")
		}
		compareSessionFields(t, got, rust.Session, "queued_messages")
		queue, err := savedQueue(got)
		if err != nil || len(queue) != 1 || queue[0].owned || queue[0].id != second {
			t.Fatal("draft did not survive")
		}
		for _, session := range []sessionFields{got, rust.Session} {
			var messages []sessionFields
			if err := json.Unmarshal(session["messages"], &messages); err != nil || len(messages) != 1 || jsonString(messages[0]["id"]) != first || jsonString(messages[0]["content"]) != prompt.Message {
				t.Fatalf("submitted messages: %s", session["messages"])
			}
		}
	})
	for _, tc := range []struct{ name, provider, prompt string }{
		{"short title", "codex", "build a really polished local agent interface for rust"},
		{"unicode", "claude", strings.Repeat("界", 70)},
		{"injected", "kimi", "<project-map>\nA structural map.\n</project-map>\n\n<project-memory>\nDistilled notes.\n</project-memory>\n\n<goddard-agent>\nA CLI contract.\n</goddard-agent>\n\nstrip the blocks from session titles"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			fields := liveFixture("New task", true)
			fields["provider"], _ = json.Marshal(tc.provider)
			columns := taskColumns(liveTestID)
			columns.Provider = tc.provider
			rust := rustSessionModel(t, binary, fields, map[string]any{"prompt": tc.prompt})
			cols, got, err := projectPromptSubmission(columns, fields, SubmittedPrompt{Message: tc.prompt, TurnID: turn, MessageID: first}, 5, 5000)
			if err != nil {
				t.Fatal(err)
			}
			compareSessionFields(t, got, rust.Session, "title", "auto_title", "auto_title_is_prompt")
			if cols.Title != "New task" || cols.AutoTitle == nil || *cols.AutoTitle != rust.DisplayTitle {
				t.Fatal("title columns differ")
			}
		})
	}
}

func TestLegacyReasoningMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_SESSION_MODEL_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_SESSION_MODEL_ORACLE to the Rust session model oracle")
	}
	fields := sessionSaveFields(`{"transcript_blocks":[{"after_message":2,"turn_id":null,"content":{"kind":"reasoning","data":{"content":"Checking the source","started_at_ms":1000,"finished_at_ms":2500}}}]}`)
	rust := rustSessionModel(t, binary, fields, nil)
	got, err := normalizeTranscriptBlocks(fields)
	if err != nil {
		t.Fatal(err)
	}
	replay := rustSessionModel(t, binary, got, nil)
	compareSessionFields(t, got, replay.Session, "transcript_blocks")
	// Each legacy decoder assigns its own UUID. Compare everything else.
	normalized := func(session sessionFields) any {
		var blocks []map[string]any
		if err := json.Unmarshal(session["transcript_blocks"], &blocks); err != nil {
			t.Fatal(err)
		}
		if len(blocks) != 1 {
			t.Fatal("expected a single block")
		}
		content := blocks[0]["content"].(map[string]any)
		data := content["data"].([]any)
		if content["kind"] != "activities" || len(data) != 1 {
			t.Fatal("expected one activity")
		}
		item := data[0].(map[string]any)
		if item["kind"] != "reasoning" || item["complete"] != true || item["id"] == nil {
			t.Fatal("missing complete reasoning activity")
		}
		delete(item, "id")
		return blocks
	}
	if !reflect.DeepEqual(normalized(got), normalized(rust.Session)) {
		t.Fatalf("Go %s Rust %s", got["transcript_blocks"], rust.Session["transcript_blocks"])
	}
}

func TestProviderTitleEventsMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_SESSION_MODEL_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_SESSION_MODEL_ORACLE to the Rust session model oracle")
	}
	const placeholder = "investigate the broken provider event"
	const generated = "Fix provider title events"
	const later = "Proceed With Current Task"
	for _, tc := range []struct {
		name, title, auto string
		updates           []any
		want              string
	}{
		{"default", "New task", "", []any{nil, "   ", generated, later, nil}, generated},
		{"placeholder", "New task", placeholder, []any{generated, later}, generated},
		{"identical", "New task", placeholder, []any{nil, "   ", placeholder, later, nil}, placeholder},
		{"explicit", "My title", placeholder, []any{later, nil}, "My title"},
		{"injected", "New task", "", []any{"<project-memory>\nThis project has persistent me", "Strip <project-memory> blocks from titles"}, "Strip <project-memory> blocks from titles"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			cols := taskColumns(liveTestID)
			cols.Title = tc.title
			fields := liveFixture(tc.title, true)
			if tc.auto != "" {
				cols.AutoTitle = &tc.auto
				fields["auto_title"], _ = json.Marshal(tc.auto)
				fields["auto_title_is_prompt"] = json.RawMessage("true")
			}
			thread := "thread"
			state := StableProjectionState{CodexThread: &thread}
			for i, update := range tc.updates {
				rust := rustSessionModel(t, binary, fields, map[string]any{"provider_titles": []any{update}})
				encoded, err := json.Marshal(update)
				if err != nil {
					t.Fatal(err)
				}
				event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"thread/name/updated","params":{"threadId":"thread","threadName":` + string(encoded) + `}}}}`)
				now := uint64(10 + i)
				var emitted []StableDriverEvent
				cols, fields, err = projectStablePage(cols, fields, []json.RawMessage{event}, now, now*1000, func() (string, error) { return "", nil }, &state, &emitted, nil)
				if err != nil {
					t.Fatal(err)
				}
				compareSessionFields(t, fields, rust.Session, "title", "auto_title", "auto_title_is_prompt")
				// Rust's daemon stamps every event even when the model setter ignores it.
				if cols.UpdatedAt != now || jsonString(fields["title"]) != cols.Title || !reflect.DeepEqual(cols.AutoTitle, optionalTitleForTest(t, fields["auto_title"])) {
					t.Fatalf("inconsistent columns after update %d", i)
				}
				restored := rustSessionModel(t, binary, fields, nil)
				if restored.DisplayTitle != rust.DisplayTitle || (i == len(tc.updates)-1 && restored.DisplayTitle != tc.want) {
					t.Fatalf("update %d Go reload %q Rust %q", i, restored.DisplayTitle, rust.DisplayTitle)
				}
				fields = restored.Session
			}
		})
	}
}

func optionalTitleForTest(t *testing.T, raw json.RawMessage) *string {
	t.Helper()
	if len(raw) == 0 {
		return nil
	}
	var title *string
	if err := json.Unmarshal(raw, &title); err != nil {
		t.Fatal(err)
	}
	return title
}

func TestPromptAdoptionMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_SESSION_MODEL_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_SESSION_MODEL_ORACLE to the Rust session model oracle")
	}
	const active = "00000000-0000-4000-8000-000000000010"
	const turn = "00000000-0000-4000-8000-000000000011"
	const message = "00000000-0000-4000-8000-000000000012"
	const next = "00000000-0000-4000-8000-000000000013"
	const employee = "00000000-0000-4000-8000-000000000014"
	const event = "00000000-0000-4000-8000-000000000015"
	const retry = "00000000-0000-4000-8000-000000000016"
	report := func(content, id, eventID, kind string) SubmittedPrompt {
		sender := employee
		trigger := json.RawMessage(`{"eventId":"` + eventID + `","employee":"` + employee + `","employeeName":"Dorothea","jobTitle":"Deliverable annotations","kind":"` + kind + `","boundary":"opening"}`)
		return SubmittedPrompt{Message: content, MessageID: id, TurnID: turn, Hidden: true, SentByTask: &sender, ReportTrigger: trigger}
	}
	// The two implementations assign their own creation times. Keep identities,
	// report metadata, message order and turn membership in the comparison.
	project := func(t *testing.T, fields sessionFields, p SubmittedPrompt, adopted bool) sessionFields {
		t.Helper()
		rust := rustSessionModel(t, binary, fields, map[string]any{"submission": map[string]any{
			"message": p.Message, "turn_id": p.TurnID, "message_id": p.MessageID, "hidden": p.Hidden, "sent_by_task": p.SentByTask, "report_trigger": p.ReportTrigger,
		}})
		if rust.Adopted != adopted {
			t.Fatalf("Rust adopted %v, want %v", rust.Adopted, adopted)
		}
		cols := taskColumns(liveTestID)
		cols.Status = jsonString(fields["status"])
		cols.Provider = jsonString(fields["provider"])
		cols.AutoTitle = optionalTitleForTest(t, fields["auto_title"])
		updated, got, err := projectPromptSubmission(cols, fields, p, 9, 9000)
		if err != nil {
			t.Fatal(err)
		}
		if updated.Status != jsonString(rust.Session["status"]) {
			t.Fatalf("status %s Rust %s", updated.Status, rust.Session["status"])
		}
		for key, clock := range map[string]string{"messages": "created_at", "turns": "started_at"} {
			read := func(row sessionFields) []map[string]any {
				var items []map[string]any
				if err := json.Unmarshal(row[key], &items); err != nil {
					t.Fatal(err)
				}
				for _, item := range items {
					delete(item, clock)
				}
				return items
			}
			if !reflect.DeepEqual(read(got), read(rust.Session)) {
				t.Fatalf("%s Go %s Rust %s", key, got[key], rust.Session[key])
			}
		}
		return got
	}
	empty := func() sessionFields {
		fields := liveFixture("New task", true)
		fields["status"] = json.RawMessage(`"idle"`)
		return fields
	}
	completed := func() sessionFields {
		fields := empty()
		fields["turns"] = json.RawMessage(`[{"id":"` + active + `","turn_count":1,"status":"completed","started_at":1,"provider_turn_started":false,"completed_at":2,"checkpoint":null}]`)
		fields["messages"] = json.RawMessage(`[{"id":"` + next + `","turn_id":"` + active + `","role":"user","content":"first","created_at":1,"streaming":false},{"id":"` + retry + `","turn_id":"` + active + `","role":"assistant","content":"done","created_at":2,"streaming":false}]`)
		return fields
	}
	t.Run("echo", func(t *testing.T) {
		p := SubmittedPrompt{Message: "first", TurnID: turn, MessageID: message}
		first := project(t, empty(), p, true)
		got := project(t, first, p, false)
		compareSessionFields(t, got, first, "messages", "turns", "status")
	})
	t.Run("follower", func(t *testing.T) {
		project(t, completed(), SubmittedPrompt{Message: "second", TurnID: turn, MessageID: message}, true)
	})
	t.Run("provider turn", func(t *testing.T) {
		fields := empty()
		fields["provider"] = json.RawMessage(`"claude"`)
		fields["status"] = json.RawMessage(`"working"`)
		fields["last_reply_at"] = json.RawMessage("1")
		fields["turns"] = json.RawMessage(`[{"id":"` + active + `","turn_count":1,"status":"running","started_at":1,"provider_turn_started":true,"provider_started_at":2,"completed_at":null,"checkpoint":null}]`)
		got := project(t, fields, SubmittedPrompt{Message: "continue", TurnID: turn, MessageID: message}, true)
		if string(got["last_reply_at"]) != "9" {
			t.Fatal("last reply was not advanced")
		}
	})
	t.Run("opening report", func(t *testing.T) {
		project(t, completed(), report("report", message, event, "finished"), true)
	})
	t.Run("steer and retries", func(t *testing.T) {
		first := report("report one", message, message, "finished")
		first.TurnID = active
		fields := project(t, empty(), first, true)
		fields = project(t, fields, report("report two", next, event, "blocker"), true)
		byEvent := report("report two", retry, event, "blocker")
		byEvent.TurnID = "00000000-0000-4000-8000-000000000017"
		repeated := project(t, fields, byEvent, false)
		byMessage := report("report two", next, retry, "blocker")
		byMessage.TurnID = "00000000-0000-4000-8000-000000000018"
		repeated = project(t, repeated, byMessage, false)
		compareSessionFields(t, repeated, fields, "turns", "messages")
	})
}
