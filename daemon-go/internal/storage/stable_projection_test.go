package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestStableTextProjectionRespectsActivityBoundaryAndStopsOnUnknown(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{
		"turns":             json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"running","started_at":1}]`),
		"messages":          json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000002","turn_id":"` + turn + `","role":"assistant","content":"A complete thought.","created_at":1,"streaming":false}]`),
		"transcript_blocks": json.RawMessage(`[{"after_message":1,"turn_id":"` + turn + `","content":{"kind":"activities","data":[{"id":"00000000-0000-4000-8000-000000000003","kind":"reasoning","title":"Reasoning","detail":null,"failed":false,"complete":false,"reasoning":{"content":"thinking","started_at_ms":1000,"finished_at_ms":0}}]}}]`),
	}
	input := cloneSession(session)
	columns := SessionColumns{UpdatedAt: 1}
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + turn + `","delta":"Next"}}`), json.RawMessage(`{"event":{"kind":"turnDelta","delta":" piece"}}`)}
	id := func() (string, error) { return "00000000-0000-4000-8000-000000000004", nil }
	updated, got, err := ProjectStableTextPage(columns, session, events, 5, 5500, id)
	if err != nil {
		t.Fatal(err)
	}
	if updated.UpdatedAt != 5 || !strings.Contains(string(got["messages"]), `"content":"Next piece"`) || !strings.Contains(string(got["transcript_blocks"]), `"finished_at_ms":5500`) || !strings.Contains(string(got["transcript_blocks"]), `"complete":true`) {
		t.Fatalf("bad projected text: %s %s", got["messages"], got["transcript_blocks"])
	}
	if string(session["messages"]) != string(input["messages"]) || string(session["transcript_blocks"]) != string(input["transcript_blocks"]) {
		t.Fatal("projection changed the source session")
	}
	_, rejected, err := ProjectStableTextPage(columns, session, append(events, json.RawMessage(`{"event":{"kind":"requestOpened"}}`)), 5, 5500, id)
	if err == nil || rejected != nil {
		t.Fatal("unsupported event produced an applicable candidate")
	}
}

func TestStableTurnLifecycleProjectsCompletionAndFailure(t *testing.T) {
	for _, tc := range []struct {
		name, event, wantStatus, wantTurn string
		wantSummary                       bool
	}{
		{"completed", `{"kind":"turnCompleted","result":{"turn":{"status":"completed"}}}`, "idle", "completed", false},
		{"provider error", `{"kind":"turnCompleted","result":{"turn":{"status":"failed","error":{"message":"provider failed"}}}}`, "failed", "failed", true},
		{"cancelled", `{"kind":"turnCancelled"}`, "failed", "failed", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			session := map[string]json.RawMessage{"turns": json.RawMessage(`[]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`), "work_activity": json.RawMessage(`{"at":6000,"landed":false,"land_conflict":"pending"}`)}
			ids := []string{"00000000-0000-4000-8000-000000000001", "00000000-0000-4000-8000-000000000002", "00000000-0000-4000-8000-000000000003"}
			next := 0
			newID := func() (string, error) { id := ids[next]; next++; return id, nil }
			events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnStarted"}}`), json.RawMessage(`{"event":{"kind":"turnDelta","delta":"hello"}}`), json.RawMessage(`{"event":` + tc.event + `}`)}
			columns, got, err := ProjectStableTextPage(SessionColumns{}, session, events, 5, 5000, newID)
			if err != nil {
				t.Fatal(err)
			}
			if columns.Status != tc.wantStatus || columns.LastReplyAt == nil || *columns.LastReplyAt != 5 {
				t.Fatalf("columns: %+v", columns)
			}
			var turns []map[string]any
			if err := json.Unmarshal(got["turns"], &turns); err != nil || len(turns) != 1 {
				t.Fatalf("turns: %s %v", got["turns"], err)
			}
			if turns[0]["status"] != tc.wantTurn || turns[0]["provider_turn_started"] != true || turns[0]["provider_started_at"] != float64(5) || turns[0]["completed_at"] != float64(5) {
				t.Fatalf("turn: %+v", turns[0])
			}
			if !strings.Contains(string(got["messages"]), `"content":"hello"`) || !strings.Contains(string(got["messages"]), `"streaming":false`) || strings.Contains(string(got["messages"]), "provider failed") != tc.wantSummary {
				t.Fatalf("messages: %s", got["messages"])
			}
			if !strings.Contains(string(got["work_activity"]), `"at":6001`) || !strings.Contains(string(got["work_activity"]), `"land_conflict":"resolving"`) {
				t.Fatalf("work activity: %s", got["work_activity"])
			}
		})
	}
}

func TestStableTurnStartReusesSubmittedTurnAndHonorsStop(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"running","started_at":1}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	newID := func() (string, error) { t.Fatal("created a second turn"); return "", nil }
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnStarted"}}`)}
	columns, got, err := ProjectStableTextPage(SessionColumns{}, session, events, 5, 5000, newID)
	if err != nil || columns.Status != "working" || !strings.Contains(string(got["turns"]), `"provider_started_at":5`) {
		t.Fatalf("existing turn: %s %+v %v", got["turns"], columns, err)
	}
	session["turns"] = json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"interrupted","interruption":"you","started_at":1}]`)
	columns, got, err = ProjectStableTextPage(SessionColumns{Status: "idle"}, session, events, 5, 5000, newID)
	if err != nil || columns.Status != "idle" || strings.Contains(string(got["turns"]), "provider_started_at") {
		t.Fatalf("stopped turn: %s %+v %v", got["turns"], columns, err)
	}
}

func TestStableNativeTextDeltaRejectsUnportedUpdates(t *testing.T) {
	for _, tc := range []struct {
		name, provider, body, want string
		emit, fail                 bool
	}{
		{"devin text", "devin", `{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}}`, "hello", true, false},
		{"empty text", "devin", `{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":""}}`, "", false, false},
		{"thought requires projection", "devin", `{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"think"}}`, "", false, true},
		{"wrong provider", "codex", `{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}}`, "", false, true},
		{"duplicate content", "devin", `{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"first","text":"second"}}`, "", false, true},
		{"null text", "devin", `{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":null}}`, "", false, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			text, emit, err := stableTextDelta(tc.provider, json.RawMessage(tc.body))
			if (err != nil) != tc.fail || text != tc.want || emit != tc.emit {
				t.Fatalf("got %q emit=%v err=%v", text, emit, err)
			}
		})
	}
}

func TestStableDevinReasoningAcrossPages(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"running","started_at":1}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	columns := SessionColumns{Provider: "devin"}
	id := func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }
	first := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"first"}}}}`), json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"\n"}}}}`)}
	updated, candidate, state, err := ProjectStablePage(columns, session, first, 5, 5500, id, StableProjectionState{})
	if err != nil || state.PendingReasoningNewlines != 1 {
		t.Fatalf("first page state=%+v err=%v", state, err)
	}
	second := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"\n"}}}}`), json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"second"}}}}`)}
	_, candidate, state, err = ProjectStablePage(updated, candidate, second, 6, 6500, id, state)
	if err != nil || state.PendingReasoningNewlines != 0 || !strings.Contains(string(candidate["transcript_blocks"]), `"content":"first\n\nsecond"`) || !strings.Contains(string(candidate["transcript_blocks"]), `"finished_at_ms":6500`) {
		t.Fatalf("second page blocks=%s state=%+v err=%v", candidate["transcript_blocks"], state, err)
	}
	var blocks []json.RawMessage
	if err := json.Unmarshal(candidate["transcript_blocks"], &blocks); err != nil || len(blocks) != 1 {
		t.Fatalf("blocks %s: %v", candidate["transcript_blocks"], err)
	}
	if _, ok := decodeTranscriptBlock(blocks[0]); !ok {
		t.Fatalf("reasoning block is not Rust-compatible: %s", blocks[0])
	}
	_, _, err = ProjectStableTextPage(columns, session, first, 5, 5500, id)
	if err == nil {
		t.Fatal("stateless projector accepted a reasoning page")
	}
	_, _, unchanged, err := ProjectStablePage(columns, session, append(first, json.RawMessage(`{"event":{"kind":"requestOpened"}}`)), 5, 5500, id, StableProjectionState{PendingReasoningNewlines: 2})
	if err == nil || unchanged.PendingReasoningNewlines != 2 {
		t.Fatalf("failed page changed caller state: %+v %v", unchanged, err)
	}
}

func TestStableProviderFailureAndExit(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"running","started_at":1}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	newID := func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"providerFailed","detail":"provider error"}}`), json.RawMessage(`{"event":{"kind":"terminated","reason":{"kind":"exited","detail":"closed"}}}`)}
	columns, got, err := ProjectStableTextPage(SessionColumns{Status: "working"}, session, events, 5, 5000, newID)
	if err != nil {
		t.Fatal(err)
	}
	if columns.Status != "failed" || columns.LastReplyAt == nil || *columns.LastReplyAt != 5 || !strings.Contains(string(got["turns"]), `"interruption":"provider"`) || !strings.Contains(string(got["turns"]), `"status":"interrupted"`) || !strings.Contains(string(got["messages"]), `"content":"provider error"`) {
		t.Fatalf("projected exit: %+v %s %s", columns, got["turns"], got["messages"])
	}
	_, got, err = ProjectStableTextPage(SessionColumns{Status: "working"}, session, []json.RawMessage{json.RawMessage(`{"event":{"kind":"dropped","reason":"oversize","bytes":123}}`)}, 5, 5000, newID)
	if err != nil || !strings.Contains(string(got["messages"]), "Oversize, 123 bytes") {
		t.Fatalf("dropped event: %s %v", got["messages"], err)
	}
}

func TestStableRequestAttributionDuringHeldSuccessor(t *testing.T) {
	const oldTurn = "00000000-0000-4000-8000-000000000010"
	const newTurn = "00000000-0000-4000-8000-000000000011"
	session := map[string]json.RawMessage{
		"turns":    json.RawMessage(`[{"id":"` + newTurn + `","turn_count":1,"status":"running","started_at":1}]`),
		"messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`),
	}
	for _, tc := range []struct {
		name, attribution, wantStatus string
		wantEvents                    int
	}{
		{"old turn", `"turnId":"` + oldTurn + `",`, "working", 0},
		{"new turn", `"turnId":"` + newTurn + `",`, "waiting", 1},
		{"unattributed", ``, "waiting", 1},
	} {
		t.Run(tc.name, func(t *testing.T) {
			opening := json.RawMessage(`{` + tc.attribution + `"event":{"kind":"requestOpened","requestId":"r","class":"approval","subject":{"title":"Continue?"}}}`)
			state := StableProjectionState{IgnoredRuntimeTurns: map[string]bool{oldTurn: true}}
			var emitted []StableDriverEvent
			columns, _, err := projectStablePage(SessionColumns{Provider: "devin", Status: "working"}, session, []json.RawMessage{opening}, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000012", nil }, &state, &emitted, nil)
			if err != nil || columns.Status != tc.wantStatus || len(emitted) != tc.wantEvents {
				t.Fatalf("status=%s events=%+v err=%v", columns.Status, emitted, err)
			}
		})
	}
}

func TestStableSettlementSnapshotsCaptureEachEventBoundary(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{
		"turns":    json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"running","started_at":1}]`),
		"messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`), "status": json.RawMessage(`"working"`),
	}
	events := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":"reply"}}`),
		json.RawMessage(`{"event":{"kind":"turnCompleted","result":{"status":"done"}}}`),
		json.RawMessage(`{"event":{"kind":"turnStarted"}}`),
		json.RawMessage(`{"event":{"kind":"terminated","reason":{"kind":"requested"}}}`),
	}
	var emitted []StableDriverEvent
	state := StableProjectionState{}
	id := func() (string, error) { return "00000000-0000-4000-8000-000000000002", nil }
	_, _, err := projectStablePage(SessionColumns{Status: "working"}, session, events, 5, 5000, id, &state, &emitted, func() bool { return true })
	if err != nil {
		t.Fatal(err)
	}
	if len(emitted) != 4 || emitted[1].Kind != "turnFinished" || emitted[3].Kind != "processExited" {
		t.Fatalf("events: %+v", emitted)
	}
	for index, event := range []StableDriverEvent{emitted[1], emitted[3]} {
		var payload struct {
			Snapshot struct {
				Status   string `json:"status"`
				Messages []struct {
					Content   string `json:"content"`
					Streaming bool   `json:"streaming"`
				} `json:"messages"`
				Turns []struct {
					Status string `json:"status"`
				} `json:"turns"`
			} `json:"taskSnapshot"`
		}
		if err := json.Unmarshal(event.Payload, &payload); err != nil {
			t.Fatal(err)
		}
		wantStatus, wantTurns := "idle", 1
		if index == 1 {
			wantStatus, wantTurns = "failed", 2
		}
		if payload.Snapshot.Status != wantStatus || len(payload.Snapshot.Messages) != 1 || payload.Snapshot.Messages[0].Content != "reply" || payload.Snapshot.Messages[0].Streaming || len(payload.Snapshot.Turns) != wantTurns || payload.Snapshot.Turns[0].Status != "completed" {
			t.Fatalf("%s snapshot: %s", event.Kind, event.Payload)
		}
		if index == 1 && payload.Snapshot.Turns[1].Status != "interrupted" {
			t.Fatalf("exit snapshot: %s", event.Payload)
		}
	}
	emitted = nil
	_, _, err = projectStablePage(SessionColumns{Status: "working"}, session, events, 5, 5000, id, &state, &emitted, func() bool { return false })
	if err != nil || strings.Contains(string(emitted[1].Payload), "taskSnapshot") || string(emitted[3].Payload) != "null" {
		t.Fatalf("unneeded snapshots: %+v %v", emitted, err)
	}
}

func TestStableReplaySuppressesSettledRequestOpenings(t *testing.T) {
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`), "status": json.RawMessage(`"working"`)}
	opening := json.RawMessage(`{"sequence":5,"event":{"kind":"requestOpened","requestId":"r","class":"approval","subject":{"toolCall":{"title":"Run"},"options":[{"optionId":"yes","name":"Allow","kind":"allow_once"}]}}}`)
	answer := json.RawMessage(`{"sequence":6,"event":{"kind":"requestAnswered","requestId":"r"}}`)
	id := func() (string, error) { return "00000000-0000-4000-8000-000000000001", nil }
	for _, tc := range []struct {
		name           string
		state          StableProjectionState
		wantPermission bool
	}{
		{"already answered", StableProjectionState{RequestThrough: 6, UnansweredRequests: map[string]bool{}}, false},
		{"still unanswered", StableProjectionState{RequestThrough: 6, UnansweredRequests: map[string]bool{"r": true}}, true},
		{"live opening", StableProjectionState{RequestThrough: 4}, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var emitted []StableDriverEvent
			columns, _, err := projectStablePage(SessionColumns{Provider: "devin", Status: "working"}, session, []json.RawMessage{opening, answer}, 5, 5000, id, &tc.state, &emitted, nil)
			if err != nil {
				t.Fatal(err)
			}
			want := 1
			if tc.wantPermission {
				want = 2
			}
			if len(emitted) != want || emitted[len(emitted)-1].Kind != "requestSettled" || (tc.wantPermission && (emitted[0].Kind != "permission" || columns.Status != "waiting")) || (!tc.wantPermission && columns.Status != "working") {
				t.Fatalf("replay: %+v %+v", columns, emitted)
			}
		})
	}
}
