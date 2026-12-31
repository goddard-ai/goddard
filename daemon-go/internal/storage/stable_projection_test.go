package storage

import (
	"context"
	"encoding/json"
	"reflect"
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

func TestStableTerminalFencesLaterEventsInSamePage(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	session := map[string]json.RawMessage{
		"turns":    json.RawMessage(`[{"id":"` + old + `","turn_count":1,"status":"running","started_at":1}]`),
		"messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`),
	}
	state := StableProjectionState{SettledRuntimeTurns: make(map[string]bool)}
	// A delta following a terminal event in the same page cannot reopen the turn.
	events := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnCompleted","turnId":"` + old + `","result":{"turn":{"status":"completed"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + old + `","delta":"late"}}`),
	}
	_, got, _, err := ProjectStablePage(SessionColumns{}, session, events, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000003", nil }, state)
	if err == nil || !strings.Contains(err.Error(), "late output") || got != nil {
		t.Fatalf("late output was not retained for reconciliation: %v %v", got, err)
	}
	if len(state.SettledRuntimeTurns) != 0 {
		t.Fatal("failed projection changed caller's turn state")
	}
	gate := stableDispatchGate{active: successor}
	next, err := gate.afterPage(append(events[:1], json.RawMessage(`{"event":{"kind":"turnStarted","turnId":"`+old+`"}}`)))
	if err != nil || next.active != successor {
		t.Fatalf("late start changed dispatch ownership: %+v %v", next, err)
	}
}

func TestStableTurnAssociationRejectsAmbiguousStarts(t *testing.T) {
	const product = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	const other = "10000000-0000-4000-8000-000000000003"
	session := map[string]json.RawMessage{
		"turns":    json.RawMessage(`[{"id":"` + product + `","turn_count":1,"status":"running","started_at":1}]`),
		"messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`),
	}
	state := StableProjectionState{SettledRuntimeTurns: make(map[string]bool), RuntimeTurnProducts: make(map[string]string)}
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnStarted","turnId":"` + runtime + `"}}`), json.RawMessage(`{"event":{"kind":"turnStarted","turnId":"` + other + `"}}`)}
	_, candidate, _, err := ProjectStablePage(SessionColumns{}, session, events, 2, 2000, func() (string, error) { return "10000000-0000-4000-8000-000000000004", nil }, state)
	if err == nil || !strings.Contains(err.Error(), "multiple open runtime turns") || candidate != nil {
		t.Fatalf("ambiguous ownership accepted: %v %v", candidate, err)
	}
	if len(state.RuntimeTurnProducts) != 0 {
		t.Fatal("failed projection changed caller's associations")
	}
}

func TestLateTextPreservesTurnOrderAndActivityAnchors(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	const runtimeOld = "10000000-0000-4000-8000-000000000003"
	session := map[string]json.RawMessage{
		"turns":             json.RawMessage(`[{"id":"` + old + `","turn_count":1,"status":"completed","started_at":1},{"id":"` + successor + `","turn_count":2,"status":"running","started_at":2}]`),
		"messages":          json.RawMessage(`[{"id":"10000000-0000-4000-8000-000000000004","turn_id":"` + old + `","role":"assistant","content":"Done.","created_at":1,"streaming":false},{"id":"10000000-0000-4000-8000-000000000005","turn_id":"` + successor + `","role":"user","content":"Next","created_at":2,"streaming":false}]`),
		"transcript_blocks": json.RawMessage(`[{"after_message":1,"turn_id":"` + old + `","content":{"kind":"activities","data":[]}},{"after_message":1,"turn_id":"` + successor + `","content":{"kind":"activities","data":[]}}]`),
	}
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtimeOld: true}, RuntimeTurnProducts: map[string]string{runtimeOld: old}}
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtimeOld + `","delta":"More"}}`), json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtimeOld + `","delta":" text"}}`), json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"10000000-0000-4000-8000-000000000006","delta":"Reply"}}`)}
	ids := []string{"10000000-0000-4000-8000-000000000007", "10000000-0000-4000-8000-000000000008"}
	next := 0
	newID := func() (string, error) { id := ids[next]; next++; return id, nil }
	var emitted []StableDriverEvent
	columns, got, err := projectStablePage(SessionColumns{Status: "working"}, session, events, 3, 3000, newID, &state, &emitted, nil)
	if err != nil {
		t.Fatal(err)
	}
	var messages []map[string]json.RawMessage
	var blocks []map[string]json.RawMessage
	if json.Unmarshal(got["messages"], &messages) != nil || json.Unmarshal(got["transcript_blocks"], &blocks) != nil || len(messages) != 4 || len(blocks) != 2 {
		t.Fatalf("invalid projected transcript: %s %s", got["messages"], got["transcript_blocks"])
	}
	if jsonString(messages[1]["turn_id"]) != old || jsonString(messages[1]["content"]) != "More text" || jsonString(messages[2]["turn_id"]) != successor || jsonString(messages[3]["content"]) != "Reply" || string(blocks[0]["after_message"]) != "1" || string(blocks[1]["after_message"]) != "2" || columns.Status != "working" {
		t.Fatalf("historical insertion changed order or active turn: %s %s %+v", got["messages"], got["transcript_blocks"], columns)
	}
	if len(emitted) != 2 || emitted[0].Kind != "historicalTranscriptSnapshot" || strings.Contains(string(emitted[0].Payload), "Reply") || emitted[1].Kind != "textDelta" {
		t.Fatalf("historical refresh did not precede successor output: %+v", emitted)
	}
	var refresh struct {
		Updates []stableHistoricalTextChange `json:"historicalUpdates"`
	}
	if json.Unmarshal(emitted[0].Payload, &refresh) != nil || len(refresh.Updates) != 1 || refresh.Updates[0].MessageID != ids[0] || refresh.Updates[0].TurnID != old || !refresh.Updates[0].Inserted {
		t.Fatalf("coalesced historical update: %s", emitted[0].Payload)
	}
}

func TestLateTextRejectsAmbiguousHistory(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const next = "10000000-0000-4000-8000-000000000002"
	for _, tc := range []struct {
		name, turns, messages, blocks string
	}{
		{"active product", `[{"id":"` + old + `","status":"running"}]`, `[]`, `[]`},
		{"out of order", `[{"id":"` + old + `","status":"completed"},{"id":"` + next + `","status":"running"}]`, `[{"id":"10000000-0000-4000-8000-000000000003","turn_id":"` + next + `"},{"id":"10000000-0000-4000-8000-000000000004","turn_id":"` + old + `"}]`, `[]`},
		{"unowned activity", `[{"id":"` + old + `","status":"completed"},{"id":"` + next + `","status":"running"}]`, `[{"id":"10000000-0000-4000-8000-000000000003","turn_id":"` + next + `"}]`, `[{"after_message":0,"turn_id":null}]`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var turns, messages, blocks []map[string]json.RawMessage
			if json.Unmarshal([]byte(tc.turns), &turns) != nil || json.Unmarshal([]byte(tc.messages), &messages) != nil || json.Unmarshal([]byte(tc.blocks), &blocks) != nil {
				t.Fatal("invalid test input")
			}
			if _, _, err := insertStableHistoricalText(turns, messages, blocks, old, "late", 1, func() (string, error) { return "10000000-0000-4000-8000-000000000005", nil }, nil); err == nil {
				t.Fatal("ambiguous historical ownership was accepted")
			}
		})
	}
}

func TestLateTextPreservesUnsortedActivityAnchors(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const next = "10000000-0000-4000-8000-000000000002"
	for _, tc := range []struct{ name, blocks, want string }{
		{"reversed positions", `[{"after_message":1,"turn_id":"` + old + `"},{"after_message":0,"turn_id":"` + old + `"}]`, `[{"after_message":1,"turn_id":"` + old + `"},{"after_message":0,"turn_id":"` + old + `"}]`},
		{"shared boundary", `[{"after_message":1,"turn_id":"` + next + `"},{"after_message":1,"turn_id":"` + old + `"}]`, `[{"after_message":2,"turn_id":"` + next + `"},{"after_message":1,"turn_id":"` + old + `"}]`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var turns, messages, blocks []map[string]json.RawMessage
			_ = json.Unmarshal([]byte(`[{"id":"`+old+`","status":"completed"},{"id":"`+next+`","status":"running"}]`), &turns)
			_ = json.Unmarshal([]byte(`[{"id":"10000000-0000-4000-8000-000000000003","turn_id":"`+old+`","role":"assistant","content":"Done."},{"id":"10000000-0000-4000-8000-000000000004","turn_id":"`+next+`","role":"user","content":"Next"}]`), &messages)
			_ = json.Unmarshal([]byte(tc.blocks), &blocks)
			messages, blocks, err := insertStableHistoricalText(turns, messages, blocks, old, "More", 1, func() (string, error) { return "10000000-0000-4000-8000-000000000005", nil }, nil)
			if err != nil {
				t.Fatal(err)
			}
			if len(messages) != 3 || jsonString(messages[1]["content"]) != "More" {
				t.Fatalf("late text changed the wrong turn: %v", messages)
			}
			actual, _ := json.Marshal(blocks)
			var got, want any
			_ = json.Unmarshal(actual, &got)
			_ = json.Unmarshal([]byte(tc.want), &want)
			if !reflect.DeepEqual(got, want) {
				t.Fatalf("activity anchors: got %s, want %s", actual, tc.want)
			}
		})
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

func TestUnsettledAnswerFenceUsesLaterCommittedEvidence(t *testing.T) {
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	columns := SessionColumns{Provider: "devin", Status: "working"}
	id := func() (string, error) { return "00000000-0000-4000-8000-000000000009", nil }
	state := StableProjectionState{UnsettledAnswers: map[string]uint64{"r": 5}}
	older := json.RawMessage(`{"sequence":4,"event":{"kind":"requestAnswered","requestId":"r"}}`)
	_, _, got, err := ProjectStablePage(columns, session, []json.RawMessage{older}, 5, 5000, id, state)
	if err != nil || got.UnsettledAnswers["r"] != 5 {
		t.Fatalf("old event cleared fence: %+v %v", got, err)
	}
	later := json.RawMessage(`{"sequence":6,"event":{"kind":"requestAnswered","requestId":"r"}}`)
	_, _, failed, err := ProjectStablePage(columns, session, []json.RawMessage{later, json.RawMessage(`{"event":{"kind":"requestOpened"}}`)}, 5, 5000, id, state)
	if err == nil || failed.UnsettledAnswers["r"] != 5 || state.UnsettledAnswers["r"] != 5 {
		t.Fatalf("failed projection cleared fence: %+v %v", failed, err)
	}
	_, _, got, err = ProjectStablePage(columns, session, []json.RawMessage{later}, 5, 5000, id, state)
	if err != nil || len(got.UnsettledAnswers) != 0 || state.UnsettledAnswers["r"] != 5 {
		t.Fatalf("committed answer did not clear fence: %+v %v", got, err)
	}
	reopened := json.RawMessage(`{"sequence":7,"event":{"kind":"requestOpened","requestId":"r","class":"approval","subject":{"title":"New request"}}}`)
	_, _, got, err = ProjectStablePage(columns, session, []json.RawMessage{reopened}, 5, 5000, id, state)
	if err != nil || len(got.UnsettledAnswers) != 0 {
		t.Fatalf("new request did not replace old fence: %+v %v", got, err)
	}
}

func TestConsumedBetweenInventoryAndLookupFencesRecoveryUntilAnswer(t *testing.T) {
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Generation: 1, AppliedSeq: 5}
	pending, err := ReconcileStablePendingRequests(context.Background(), pendingFixture{}, 7, row, 5, nil, []string{"r"})
	if err != nil {
		t.Fatal(err)
	}
	manager := &StableRuntimeManager{attachments: make(map[string]*ManagedStableAttachment)}
	owner := &ManagedStableAttachment{taskID: row.SessionID, manager: manager, attachment: &StableAttachment{}}
	manager.attachments[row.SessionID] = owner
	owner.attachment.state.noteUnsettledAnswers(pending)
	if owner.RecoveryControlsReady() {
		t.Fatal("recovery opened before the consumed answer was projected")
	}
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	answer := json.RawMessage(`{"sequence":6,"event":{"kind":"requestAnswered","requestId":"r"}}`)
	_, _, state, err := ProjectStablePage(SessionColumns{Provider: "devin", Status: "working"}, session, []json.RawMessage{answer}, 5, 5000, func() (string, error) { return "00000000-0000-4000-8000-000000000009", nil }, owner.attachment.state)
	if err != nil {
		t.Fatal(err)
	}
	owner.attachment.state = state
	if !owner.RecoveryControlsReady() {
		t.Fatal("recovery remained fenced after the answer was projected")
	}
}

func TestLateReasoningPreservesSuccessorAndInvalidatesWholeTranscript(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	const runtimeOld = "10000000-0000-4000-8000-000000000003"
	session := map[string]json.RawMessage{
		"turns":             json.RawMessage(`[{"id":"` + old + `","status":"completed"},{"id":"` + successor + `","status":"running"}]`),
		"messages":          json.RawMessage(`[{"id":"10000000-0000-4000-8000-000000000004","turn_id":"` + old + `","role":"assistant","content":"Done.","created_at":1,"streaming":false},{"id":"10000000-0000-4000-8000-000000000005","turn_id":"` + successor + `","role":"user","content":"Next","created_at":2,"streaming":false}]`),
		"transcript_blocks": json.RawMessage(`[{"after_message":1,"turn_id":"` + old + `","content":{"kind":"activities","data":[{"id":"10000000-0000-4000-8000-000000000006","kind":"reasoning","complete":true,"reasoning":{"content":"Earlier","started_at_ms":1000,"finished_at_ms":2000}}]}},{"after_message":1,"turn_id":"` + successor + `","content":{"kind":"activities","data":[]}}]`),
	}
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtimeOld: true}, RuntimeTurnProducts: map[string]string{runtimeOld: old}, PendingReasoningNewlines: 2}
	events := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtimeOld + `","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":" later"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtimeOld + `","delta":"More"}}`),
	}
	var emitted []StableDriverEvent
	_, got, err := projectStablePage(SessionColumns{Provider: "devin", Status: "working"}, session, events, 3, 3000, func() (string, error) { return "10000000-0000-4000-8000-000000000007", nil }, &state, &emitted, nil)
	if err != nil {
		t.Fatal(err)
	}
	var blocks []map[string]json.RawMessage
	if err := json.Unmarshal(got["transcript_blocks"], &blocks); err != nil || len(blocks) != 2 {
		t.Fatalf("blocks: %s %v", got["transcript_blocks"], err)
	}
	activities, err := stableBlockActivities(blocks[0])
	if err != nil || len(activities) != 1 || !strings.Contains(string(activities[0]["reasoning"]), `"content":"Earlier later"`) || string(activities[0]["complete"]) != "true" {
		t.Fatalf("reasoning: %s %v", blocks[0]["content"], err)
	}
	if jsonString(blocks[1]["turn_id"]) != successor || string(blocks[1]["after_message"]) != "2" || state.PendingReasoningNewlines != 2 {
		t.Fatalf("successor state changed: %s %+v", got["transcript_blocks"], state)
	}
	if len(emitted) != 1 || emitted[0].Kind != "historicalTranscriptSnapshot" {
		t.Fatalf("events: %+v", emitted)
	}
	var payload struct {
		Updates []stableHistoricalTextChange `json:"historicalUpdates"`
	}
	if json.Unmarshal(emitted[0].Payload, &payload) != nil || payload.Updates != nil {
		t.Fatalf("reasoning requires whole transcript invalidation: %s", emitted[0].Payload)
	}
	if strings.Contains(string(session["transcript_blocks"]), "Earlier later") {
		t.Fatal("projection mutated source")
	}
	newline := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtimeOld + `","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"\n"}}}}`)}
	_, afterNewline, pending, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, newline, 3, 3000, func() (string, error) { return "", nil }, state)
	if err != nil || pending.ReasoningPending[runtimeOld] != 1 || pending.ReasoningPendingChanges[runtimeOld] != 1 || !strings.Contains(string(afterNewline["transcript_blocks"]), `"content":"Earlier"`) {
		t.Fatalf("newline boundary was not retained without changing transcript: %+v %v", pending, err)
	}
	text := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtimeOld + `","delta":"ordinary text"}}`)}
	_, textSession, afterTextBoundary, err := ProjectStablePage(SessionColumns{Provider: "devin"}, afterNewline, text, 3, 3000, func() (string, error) { return "10000000-0000-4000-8000-000000000008", nil }, pending)
	if err != nil || afterTextBoundary.ReasoningPending[runtimeOld] != 0 || !strings.Contains(string(textSession["messages"]), "ordinary text") || pending.ReasoningPending[runtimeOld] != 1 {
		t.Fatalf("ordinary text did not clear only its projected boundary: %+v %v", afterTextBoundary, err)
	}
	combined := append(newline, json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"`+runtimeOld+`","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"more"}}}}`))
	_, afterText, pending, err := ProjectStablePage(SessionColumns{Provider: "devin"}, afterNewline, combined, 4, 4000, func() (string, error) { return "", nil }, pending)
	if err != nil || pending.ReasoningPending[runtimeOld] != 0 || pending.ReasoningPendingChanges[runtimeOld] != 0 || !strings.Contains(string(afterText["transcript_blocks"]), `Earlier\n\nmore`) {
		t.Fatalf("newline boundary did not precede reasoning: %s %+v %v", afterText["transcript_blocks"], pending, err)
	}
}

func TestLateReasoningRejectsAmbiguousActivity(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}}
	turns := json.RawMessage(`[{"id":"` + old + `","status":"completed"}]`)
	block := `{"after_message":0,"turn_id":"` + old + `","content":{"kind":"activities","data":[{"kind":"reasoning","complete":true,"reasoning":{"content":"earlier"}}]}}`
	for _, tc := range []struct{ name, blocks string }{
		{"duplicate position", `[` + block + `,` + block + `]`},
		{"unfinished", `[{"after_message":0,"turn_id":"` + old + `","content":{"kind":"activities","data":[{"kind":"reasoning","complete":false,"reasoning":{"content":"earlier"}}]}}]`},
		{"unowned boundary", `[` + block + `,{"after_message":0,"content":{"kind":"activities","data":[]}}]`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			session := map[string]json.RawMessage{"turns": turns, "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(tc.blocks)}
			events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"later"}}}}`)}
			_, got, _, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, events, 3, 3000, func() (string, error) { return "", nil }, state)
			if err == nil || got != nil {
				t.Fatal("ambiguous historical reasoning was acknowledged")
			}
		})
	}
}

func TestLateReasoningCreatesActivityBeforeSuccessor(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	const runtime = "10000000-0000-4000-8000-000000000003"
	const newActivity = "10000000-0000-4000-8000-000000000004"
	const existingActivity = "10000000-0000-4000-8000-000000000005"
	const message = "10000000-0000-4000-8000-000000000006"
	successorBlock := `{"after_message":1,"turn_id":"` + successor + `","content":{"kind":"activities","data":[{"id":"` + existingActivity + `","kind":"tool","title":"Tool","complete":true,"failed":false}]}}`
	oldBlock := `{"after_message":1,"turn_id":"` + old + `","content":{"kind":"activities","data":[{"id":"10000000-0000-4000-8000-000000000007","kind":"tool","title":"Earlier","complete":true,"failed":false}]}}`
	badSession := map[string]json.RawMessage{
		"turns":             json.RawMessage(`[{"id":"` + old + `","status":"completed"},{"id":"` + successor + `","status":"running"}]`),
		"messages":          json.RawMessage(`[{"id":"` + message + `","turn_id":"` + old + `","role":"user","content":"hello","created_at":1,"streaming":false}]`),
		"transcript_blocks": json.RawMessage(`[` + successorBlock + `,` + oldBlock + `]`),
	}
	badState := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}}
	badEvent := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Late thought"}}}}`)}
	if _, rejected, _, err := ProjectStablePage(SessionColumns{Provider: "devin"}, badSession, badEvent, 3, 3000, func() (string, error) { return newActivity, nil }, badState); err == nil || rejected != nil {
		t.Fatal("reversed shared boundary was accepted")
	}
	for _, tc := range []struct {
		name, blocks string
		wantBlocks   int
	}{
		{"new block", `[` + successorBlock + `]`, 2},
		{"append after tool", `[` + oldBlock + `,` + successorBlock + `]`, 2},
	} {
		t.Run(tc.name, func(t *testing.T) {
			session := map[string]json.RawMessage{
				"turns":             json.RawMessage(`[{"id":"` + old + `","status":"completed"},{"id":"` + successor + `","status":"running"}]`),
				"messages":          json.RawMessage(`[{"id":"` + message + `","turn_id":"` + old + `","role":"user","content":"hello","created_at":1,"streaming":false}]`),
				"transcript_blocks": json.RawMessage(tc.blocks),
			}
			state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}}
			events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Late thought"}}}}`)}
			_, got, _, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, events, 3, 3000, func() (string, error) { return newActivity, nil }, state)
			if err != nil {
				t.Fatal(err)
			}
			var blocks []map[string]json.RawMessage
			if json.Unmarshal(got["transcript_blocks"], &blocks) != nil || len(blocks) != tc.wantBlocks || jsonString(blocks[0]["turn_id"]) != old || jsonString(blocks[1]["turn_id"]) != successor {
				t.Fatalf("historical block order: %s", got["transcript_blocks"])
			}
			activities, err := stableBlockActivities(blocks[0])
			if err != nil || len(activities) == 0 || jsonString(activities[len(activities)-1]["id"]) != newActivity || string(activities[len(activities)-1]["complete"]) != "true" {
				t.Fatalf("historical activity: %s %v", blocks[0]["content"], err)
			}
			entries, err := FlattenTranscript(got)
			if err != nil {
				t.Fatal(err)
			}
			positions := map[string]int{}
			for i, entry := range entries {
				positions[entry.ID] = i
			}
			newPosition, foundNew := positions[newActivity]
			successorPosition, foundSuccessor := positions[existingActivity]
			if !foundNew || !foundSuccessor || newPosition >= successorPosition {
				t.Fatalf("historical activity follows successor in index: %+v", positions)
			}
			for _, duplicate := range []string{existingActivity, message} {
				if _, rejected, _, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, events, 3, 3000, func() (string, error) { return duplicate, nil }, state); err == nil || rejected != nil {
					t.Fatal("colliding historical activity identity was accepted")
				}
			}
			if string(session["transcript_blocks"]) != tc.blocks {
				t.Fatal("projection changed source blocks")
			}
		})
	}
}

func TestStableClaudeCheckpointBelongsToActiveTurn(t *testing.T) {
	const turn = "40000000-0000-4000-8000-000000000001"
	const native = "40000000-0000-4000-8000-000000000002"
	const checkpoint = "40000000-0000-4000-8000-000000000003"
	session := map[string]json.RawMessage{
		"turns":           json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"running","started_at":1}]`),
		"messages":        json.RawMessage(`[]`),
		"provider_cursor": json.RawMessage(`{"provider":"claude","sessionId":"` + native + `"}`),
	}
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + turn + `","delta":{"sessionUpdate":"session_info_update","_meta":{"claudeSessionId":"` + native + `","claudeResumeAt":"` + checkpoint + `"}}}}`)}
	for _, active := range []bool{false, true} {
		state := StableProjectionState{RuntimeTurnProducts: map[string]string{}}
		if active {
			state.RuntimeTurnProducts[turn] = turn
		}
		_, got, err := projectStablePage(SessionColumns{Provider: "claude"}, session, events, 5, 5000, func() (string, error) { return "", nil }, &state, nil, nil)
		if err != nil {
			t.Fatal(err)
		}
		if strings.Contains(string(got["provider_cursor"]), checkpoint) != active || strings.Contains(string(got["turns"]), checkpoint) != active {
			t.Fatalf("checkpoint mismatch for active=%t: %s %s", active, got["provider_cursor"], got["turns"])
		}
	}
}
