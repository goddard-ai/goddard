package storage

import (
	"encoding/json"
	"os"
	"reflect"
	"testing"
)

func TestDevinNotificationsMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	deltas := []string{
		`{"sessionUpdate":"plan","entries":[]}`,
		`{"sessionUpdate":"current_mode_update","currentModeId":"ask"}`,
		`{"sessionUpdate":"config_option_update","configOptions":[]}`,
		`{"sessionUpdate":"usage_update","used":12,"size":100}`,
		`{"sessionUpdate":"usage_update","used":13,"size":100}`,
		`{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"fix","description":"Repair"}]}`,
		`{"sessionUpdate":"session_info_update","title":"Untitled"}`,
		`{"sessionUpdate":"session_info_update","title":"Feature"}`,
		`{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"prompt"}}`,
	}
	rust := rustNativeEvents(t, binary, deltas, "devin")
	got := goNativeEvents(t, "devin", deltas)
	if len(rust) != len(got) {
		t.Fatalf("Go %+v Rust %+v", got, rust)
	}
	for i := range rust {
		if got[i].Kind != rust[i].Kind {
			t.Fatalf("event %d Go %s Rust %s", i, got[i].Kind, rust[i].Kind)
		}
		checkNativePayload(t, got[i].Payload, rust[i].Payload)
	}
}

func TestDevinNotificationsPersistAndUpsert(t *testing.T) {
	session := sessionSaveFields(`{"turns":[{"id":"00000000-0000-4000-8000-000000000001","status":"running"}],"messages":[],"transcript_blocks":[],"context_usage":{"tokens":4,"window":90}}`)
	deltas := []string{
		`{"sessionUpdate":"plan","entries":[]}`,
		`{"sessionUpdate":"plan","entries":[]}`,
		`{"sessionUpdate":"usage_update","used":12}`,
		`{"sessionUpdate":"usage_update","size":100}`,
		`{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"fix","description":"Repair"}]}`,
		`{"sessionUpdate":"available_commands_update","availableCommands":[]}`,
	}
	var events []json.RawMessage
	for _, delta := range deltas {
		events = append(events, json.RawMessage(`{"event":{"kind":"turnDelta","delta":`+delta+`}}`))
	}
	n := 0
	ids := []string{"00000000-0000-4000-8000-000000000002", "00000000-0000-4000-8000-000000000003"}
	_, candidate, _, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, events, 5, 5000, func() (string, error) { id := ids[n]; n++; return id, nil }, StableProjectionState{})
	if err != nil {
		t.Fatal(err)
	}
	var usage map[string]uint64
	if err := json.Unmarshal(candidate["context_usage"], &usage); err != nil || usage["tokens"] != 12 || usage["window"] != 100 {
		t.Fatalf("usage %s: %v", candidate["context_usage"], err)
	}
	var commands []map[string]string
	if err := json.Unmarshal(candidate["available_commands"], &commands); err != nil || len(commands) != 1 || commands[0]["name"] != "fix" {
		t.Fatalf("commands %s: %v", candidate["available_commands"], err)
	}
	var blocks []map[string]json.RawMessage
	if err := json.Unmarshal(candidate["transcript_blocks"], &blocks); err != nil || len(blocks) != 1 {
		t.Fatalf("blocks %s: %v", candidate["transcript_blocks"], err)
	}
	activities, err := stableBlockActivities(blocks[0])
	if err != nil || len(activities) != 1 || jsonString(activities[0]["source_id"]) != "acp-plan" {
		t.Fatalf("activities %+v: %v", activities, err)
	}
}

func TestDevinModeAndConfigurationUpdatesDoNotConfirmConfiguration(t *testing.T) {
	session := sessionSaveFields(`{"turns":[{"id":"00000000-0000-4000-8000-000000000001","status":"running"}],"messages":[],"transcript_blocks":[],"config_activation":{"generation":2,"revision":4}}`)
	for _, delta := range []string{
		`{"sessionUpdate":"current_mode_update","currentModeId":"ask"}`,
		`{"sessionUpdate":"config_option_update","configOptions":[]}`,
	} {
		event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":` + delta + `}}`)
		_, candidate, _, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, []json.RawMessage{event}, 5, 5000, func() (string, error) { t.Fatal("unexpected identity allocation"); return "", nil }, StableProjectionState{})
		if err != nil || string(candidate["config_activation"]) != string(session["config_activation"]) {
			t.Fatalf("configuration update changed authority: %s %v", candidate["config_activation"], err)
		}
	}
	for _, delta := range []string{
		`{"sessionUpdate":"current_mode_update","currentModeId":null}`,
		`{"sessionUpdate":"config_option_update","configOptions":{}}`,
	} {
		event := json.RawMessage(`{"event":{"kind":"turnDelta","delta":` + delta + `}}`)
		_, candidate, _, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, []json.RawMessage{event}, 5, 5000, func() (string, error) { return "", nil }, StableProjectionState{})
		if err == nil || candidate != nil {
			t.Fatalf("malformed notification accepted: %s", delta)
		}
	}
}

func TestLateDevinSessionMetadataPreservesSuccessor(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	const runtimeOld = "10000000-0000-4000-8000-000000000003"
	session := sessionSaveFields(`{"turns":[{"id":"` + old + `","status":"completed"},{"id":"` + successor + `","status":"running"}],"messages":[{"id":"10000000-0000-4000-8000-000000000004","turn_id":"` + successor + `","role":"user","content":"next","created_at":2,"streaming":false}],"transcript_blocks":[],"context_usage":{"tokens":4,"window":90}}`)
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtimeOld: true}, PendingReasoningNewlines: 2}
	var events []json.RawMessage
	for _, delta := range []string{
		`{"sessionUpdate":"usage_update","used":12,"size":100}`,
		`{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"fix","description":"Repair"}]}`,
		`{"sessionUpdate":"session_info_update","title":"Feature"}`,
		`{"sessionUpdate":"current_mode_update","currentModeId":"ask"}`,
		`{"sessionUpdate":"config_option_update","configOptions":[]}`,
	} {
		events = append(events, json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"`+runtimeOld+`","delta":`+delta+`}}`))
	}
	var emitted []StableDriverEvent
	columns, candidate, err := projectStablePage(SessionColumns{Provider: "devin", Status: "working", Title: "New task"}, session, events, 5, 5000, func() (string, error) { t.Fatal("unexpected transcript change"); return "", nil }, &state, &emitted, nil)
	if err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{"turns", "messages", "transcript_blocks"} {
		var before, after any
		if json.Unmarshal(session[key], &before) != nil || json.Unmarshal(candidate[key], &after) != nil || !reflect.DeepEqual(before, after) {
			t.Fatalf("successor %s changed: %s", key, candidate[key])
		}
	}
	if state.PendingReasoningNewlines != 2 || state.HistoricalChanged {
		t.Fatalf("successor state changed: %+v", state)
	}
	if string(candidate["context_usage"]) != `{"tokens":12,"window":100}` || columns.AutoTitle == nil || *columns.AutoTitle != "Feature" || len(emitted) != 3 || emitted[0].Kind != "usageUpdated" || emitted[1].Kind != "availableCommands" || emitted[2].Kind != "autoTitleUpdated" {
		t.Fatalf("metadata lost: %+v %+v %+v", columns, candidate, emitted)
	}
	if string(candidate["available_commands"]) != `[{"description":"Repair","name":"fix"}]` {
		t.Fatalf("commands: %s", candidate["available_commands"])
	}
}
