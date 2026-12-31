package storage

import (
	"encoding/json"
	"os"
	"os/exec"
	"reflect"
	"strings"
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
	toolOpening := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"tool","class":"tool","subject":{"toolCall":{"title":"Run command"},"options":[{"optionId":"yes","name":"Allow","kind":"allow_once"}]}}}`)
	if event, err := ProjectStableRequest("devin", toolOpening); err != nil || event.Kind != "permission" {
		t.Fatalf("recognized native request: %+v %v", event, err)
	}
	invalidApproval := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"bad","class":"approval","subject":{"toolCall":{}}}}`)
	if event, err := ProjectStableRequest("devin", invalidApproval); err != nil || event.Kind != "permission" {
		t.Fatalf("generic approval fallback: %+v %v", event, err)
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
	if len(questions) != 2 || questions[1].(map[string]any)["id"] != "budget" || questions[0].(map[string]any)["question"] != "Label?" {
		t.Fatalf("input payload: %s", got.Payload)
	}
	options := questions[1].(map[string]any)["options"].([]any)
	if len(options) != 2 || options[0].(map[string]any)["label"] != "1" {
		t.Fatalf("enum options: %s", got.Payload)
	}
	if event, err := ProjectStableRequest("codex", approval); err != nil || event.Kind != "permission" {
		t.Fatalf("generic Codex approval fallback: %+v %v", event, err)
	}
	events, err := ProjectStableRestoredRequests("devin", StablePendingRequests{Restore: []json.RawMessage{approval, input}})
	if err != nil || len(events) != 2 || events[0].Kind != "permission" || events[1].Kind != "userInputRequested" {
		t.Fatalf("restored requests: %+v %v", events, err)
	}
	events, err = ProjectStableRestoredRequests("devin", StablePendingRequests{Restore: []json.RawMessage{approval, json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"tool","class":"tool","subject":{}}}`)}})
	if err != nil || len(events) != 2 || events[0].Kind != "permission" || events[1].Kind != "error" || string(events[1].Payload) != `"provider tool is waiting for the unqualified product bridge"` {
		t.Fatalf("restored unsupported tool: %+v %v", events, err)
	}
	events, err = ProjectStableRestoredRequests("devin", StablePendingRequests{Restore: []json.RawMessage{approval, json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"bad","class":"approval"}}`)}})
	if err == nil || events != nil {
		t.Fatal("partially projected unsupported approvals")
	}
	for _, subject := range []string{`{"toolCall":{}}`, `{"requestedSchema":{"properties":{}}}`} {
		opening := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"tool","class":"tool","subject":` + subject + `}}`)
		if event, err := ProjectStableRequest("devin", opening); err != nil || event.Kind != "error" {
			t.Fatalf("unsupported Devin tool: %+v %v", event, err)
		}
	}
	emptyInput := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"empty","class":"input","subject":{"requestedSchema":{"type":"object","properties":{}}}}}`)
	if event, err := ProjectStableRequest("devin", emptyInput); err != nil || event.Kind != "userInputRequested" || string(event.Payload) != `{"questions":[],"requestId":"empty"}` || len(event.InputSchema) == 0 {
		t.Fatalf("empty Devin input: %+v %v", event, err)
	}
	fallbackQuestions := stableGenericInputQuestions(json.RawMessage(`[{"id":"q","header":"H","question":"Q"},{"id":"invalid"}]`))
	if len(fallbackQuestions) != 0 {
		t.Fatalf("invalid fallback list was partially accepted: %+v", fallbackQuestions)
	}
}

func TestStableGenericApproval(t *testing.T) {
	opening := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"r","class":"approval","subject":{"title":"Continue?","detail":"Details","options":[{"id":"one","label":"First"},{"id":"two","label":7},{"id":3}]}}}`)
	for _, provider := range []string{"codex", "devin"} {
		event, err := ProjectStableRequest(provider, opening)
		if err != nil || event.Kind != "permission" {
			t.Fatalf("%s: %+v %v", provider, event, err)
		}
		var payload map[string]any
		if json.Unmarshal(event.Payload, &payload) != nil {
			t.Fatal("invalid approval payload")
		}
		want := map[string]any{"requestId": "r", "title": "Continue?", "titleI18n": nil, "detail": "Details", "detailI18n": nil, "options": []any{map[string]any{"id": "one", "label": "First", "allow": true}, map[string]any{"id": "two", "label": "", "allow": true}}}
		if !reflect.DeepEqual(payload, want) {
			t.Fatalf("%s: %s", provider, event.Payload)
		}
	}
}

func TestStableCodexRequestProjection(t *testing.T) {
	approval := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"42","class":"approval","subject":{"method":"item/commandExecution/requestApproval","params":{"command":"git status"}}}}`)
	event, err := ProjectStableRequest("codex", approval)
	if err != nil || event.Kind != "permission" {
		t.Fatalf("approval: %+v %v", event, err)
	}
	var got map[string]any
	if err = json.Unmarshal(event.Payload, &got); err != nil {
		t.Fatal(err)
	}
	expected := map[string]any{"requestId": "42", "title": "Command approval", "titleI18n": nil, "detail": "git status", "detailI18n": nil, "options": []any{
		map[string]any{"id": "accept", "label": "Allow once", "labelI18n": map[string]any{"key": "permission.allow_once"}, "allow": true},
		map[string]any{"id": "acceptForSession", "label": "Allow for session", "labelI18n": map[string]any{"key": "permission.allow_for_session"}, "allow": true},
		map[string]any{"id": "decline", "label": "Deny", "labelI18n": map[string]any{"key": "common.deny"}, "allow": false},
	}}
	if !reflect.DeepEqual(got, expected) {
		t.Fatalf("approval payload: %s", event.Payload)
	}
	file := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"file","class":"approval","subject":{"method":"item/fileChange/requestApproval","params":{}}}}`)
	event, err = ProjectStableRequest("codex", file)
	if err != nil {
		t.Fatal(err)
	}
	got = nil
	_ = json.Unmarshal(event.Payload, &got)
	if got["title"] != "File change approval" || got["detail"] != "Apply the proposed file changes" {
		t.Fatalf("file approval: %s", event.Payload)
	}
	input := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"input","class":"input","subject":{"method":"item/tool/requestUserInput","params":{"questions":[{"question":"   "},{"question":" Pick one ","header":" ","options":[{"label":" A ","description":" details "},{"label":" "}]},{"id":"q2","header":"  Heading  ","question":" Next? "}]}}}}`)
	event, err = ProjectStableRequest("codex", input)
	if err != nil || event.Kind != "userInputRequested" {
		t.Fatalf("input: %+v %v", event, err)
	}
	got = nil
	_ = json.Unmarshal(event.Payload, &got)
	expected = map[string]any{"requestId": "input", "questions": []any{
		map[string]any{"id": "question-1", "header": "Question", "question": "Pick one", "options": []any{map[string]any{"label": "A", "description": "details"}}, "multiSelect": false},
		map[string]any{"id": "q2", "header": "  Heading  ", "question": "Next?", "options": []any{}, "multiSelect": false},
	}}
	if !reflect.DeepEqual(got, expected) {
		t.Fatalf("input payload: %s", event.Payload)
	}
	unknown := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"r","class":"tool","subject":{"method":"item/tool/call","params":{}}}}`)
	if event, err = ProjectStableRequest("codex", unknown); err != nil || event.Kind != "error" || string(event.Payload) != `"provider tool is waiting for the unqualified product bridge"` {
		t.Fatalf("unsupported tool request: %+v %v", event, err)
	}
}

func TestStableDevinQuestionOrderMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	const subject = `{"requestedSchema":{"properties":{"zone":{"title":"Choose","enum":["west","",1.00,true,null]},"amount":{"description":"Quantity?"},"category":{"type":"string"}}}}`
	cmd := exec.Command(binary, "devin", "input")
	cmd.Stdin = strings.NewReader(subject)
	output, err := cmd.Output()
	if err != nil {
		t.Fatal(err)
	}
	var events []struct {
		Kind    string
		Payload map[string]any
	}
	if err = json.Unmarshal(output, &events); err != nil || len(events) != 1 {
		t.Fatalf("Rust request: %s %v", output, err)
	}
	raw := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"input","class":"input","subject":` + subject + `}}`)
	got, err := ProjectStableRequest("devin", raw)
	if err != nil {
		t.Fatal(err)
	}
	var payload map[string]any
	if json.Unmarshal(got.Payload, &payload) != nil || got.Kind != events[0].Kind || !reflect.DeepEqual(payload, events[0].Payload) {
		t.Fatalf("Go %s, Rust %s", got.Payload, output)
	}
}

func TestCursorQuestionsKeepWireIdentitiesAndMultipleChoice(t *testing.T) {
	opening := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"q","class":"input","subject":{"cursorQuestions":[
		{"prompt":"  Continue?  ","options":[null,{"label":" "}]},
		{"prompt":"Select","id":"pick","allowMultiple":true,"options":[7,{"label":" first "}]},
		{"prompt":"One","id":"single"},
		{"prompt":"None","id":"empty","allowMultiple":true}
	]}}}`)
	projected, err := ProjectStableRequest("cursor", opening)
	if err != nil {
		t.Fatal(err)
	}
	var input struct{ Questions []stableInputQuestion }
	if err := json.Unmarshal(projected.Payload, &input); err != nil {
		t.Fatal(err)
	}
	q := input.Questions
	if len(q) != 4 || q[0].ID != "Continue?" || len(q[0].Options) != 1 || q[0].Options[0].Label != "OK" || !q[1].MultiSelect || len(q[1].Options) != 1 || q[1].Options[0].Label != "first" {
		t.Fatalf("questions: %+v", q)
	}
	raw, err := StableInputResolution("cursor", projected.InputSchema, []StableInputAnswer{
		{QuestionID: "Continue?", Answers: []string{"OK"}},
		{QuestionID: "single", Answers: []string{"one", "two"}},
		{QuestionID: "single", Answers: []string{"ignored"}},
		{QuestionID: "pick", Answers: []string{"first", "second"}},
	})
	if err != nil || string(raw) != `{"answers":{"empty":[],"pick":["first","second"],"single":"one"}}` {
		t.Fatalf("response: %s, %v", raw, err)
	}
}

func TestGrokQuestionsPreserveChoicesAndAnnotateNotes(t *testing.T) {
	opening := json.RawMessage(`{"event":{"kind":"requestOpened","requestId":"q","class":"input","subject":{"grokQuestions":[
		{"question":"Choose","multiSelect":true,"options":[{"label":"A","preview":"not for multi-select","description":"First"}]},
		{"id":"more","question":"Details?"}
	]}}}`)
	projected, err := ProjectStableRequest("grok", opening)
	if err != nil {
		t.Fatal(err)
	}
	var input struct{ Questions []stableInputQuestion }
	if err := json.Unmarshal(projected.Payload, &input); err != nil {
		t.Fatal(err)
	}
	q := input.Questions
	if len(q) != 2 || q[0].ID != "Choose" || !q[0].MultiSelect || q[1].Header != "Question 2" || len(q[0].Options) != 1 || q[0].Options[0].Description == nil || *q[0].Options[0].Description != "First" {
		t.Fatalf("questions: %+v", q)
	}
	raw, err := StableInputResolution("grok", projected.InputSchema, []StableInputAnswer{
		{QuestionID: "Choose", Answers: []string{"A", "one", "two"}},
		{QuestionID: "Details?", Answers: []string{"custom"}},
	})
	if err != nil || string(raw) != `{"annotations":{"Choose":{"notes":"one\ntwo"},"Details?":{"notes":"custom"}},"answers":{"Choose":["A"],"Details?":["Other"]},"outcome":"accepted"}` {
		t.Fatalf("response: %s, %v", raw, err)
	}
}
