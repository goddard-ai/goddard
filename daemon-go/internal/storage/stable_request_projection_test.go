package storage

import (
	"encoding/json"
	"reflect"
	"testing"
)

func TestStableDevinRequestProjection(t *testing.T) {
	approval := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"acp-original","class":"approval","subject":{"toolCall":{"toolCallId":"tool","title":"Run command"},"options":[{"optionId":"yes","name":"Allow once","kind":"allow_once"},{"optionId":"no","name":"Deny","kind":"reject_once"}]}}}`)
	got, err := ProjectStableRequest("devin", approval)
	if err != nil || got.Kind != "permission" {
		t.Fatalf("approval: %+v %v", got, err)
	}
	var value map[string]any
	if err = json.Unmarshal(got.Payload, &value); err != nil {
		t.Fatal(err)
	}
	want := map[string]any{"requestId": "acp-original", "title": "Run command", "titleI18n": nil, "detail": "", "detailI18n": nil, "options": []any{map[string]any{"id": "yes", "label": "Allow once", "allow": true}, map[string]any{"id": "no", "label": "Deny", "allow": false}}}
	if !reflect.DeepEqual(value, want) {
		t.Fatalf("approval payload: %s", got.Payload)
	}
	input := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"input-1","class":"input","subject":{"requestedSchema":{"properties":{"label":{"type":"string","description":"Label?"},"budget":{"type":"integer","title":"Budget","enum":[1,2]}}}}}}`)
	got, err = ProjectStableRequest("devin", input)
	if err != nil || got.Kind != "userInputRequested" || len(got.InputSchema) == 0 {
		t.Fatalf("input: %+v %v", got, err)
	}
	if err = json.Unmarshal(got.Payload, &value); err != nil {
		t.Fatal(err)
	}
	questions := value["questions"].([]any)
	if len(questions) != 2 || questions[0].(map[string]any)["id"] != "budget" || questions[1].(map[string]any)["question"] != "Label?" {
		t.Fatalf("input payload: %s", got.Payload)
	}
	options := questions[0].(map[string]any)["options"].([]any)
	if len(options) != 2 || options[0].(map[string]any)["label"] != "1" {
		t.Fatalf("enum options: %s", got.Payload)
	}
	if _, err = ProjectStableRequest("codex", approval); err == nil {
		t.Fatal("unported Codex request accepted")
	}
	events, err := ProjectStableRestoredRequests("devin", StablePendingRequests{Restore: []json.RawMessage{approval, input}})
	if err != nil || len(events) != 2 || events[0].Kind != "permission" || events[1].Kind != "userInputRequested" {
		t.Fatalf("restored requests: %+v %v", events, err)
	}
	events, err = ProjectStableRestoredRequests("devin", StablePendingRequests{Restore: []json.RawMessage{approval, json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"bad","class":"tool","subject":{}}}`)}})
	if err == nil || events != nil {
		t.Fatal("partially projected unsupported requests")
	}
}
