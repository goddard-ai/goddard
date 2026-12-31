package storage

import (
	"encoding/json"
	"reflect"
	"testing"
)

func TestStableDevinInputResolutionUsesOriginalSchema(t *testing.T) {
	schema := json.RawMessage(`{"properties":{"flag":{"type":"boolean"},"count":{"type":"integer"},"ratio":{"type":"number"},"bad":{"type":"integer"},"special":{"type":"number"},"text":{"type":"string"}}}`)
	answers := []StableInputAnswer{{"flag", []string{"true"}}, {"count", []string{"42", "ignored"}}, {"ratio", []string{"1.25"}}, {"bad", []string{"1.2"}}, {"special", []string{"-NaN"}}, {"text", []string{"hello"}}, {"omitted", nil}}
	raw, err := StableInputResolution("devin", schema, answers)
	if err != nil {
		t.Fatal(err)
	}
	var got map[string]any
	if err = json.Unmarshal(raw, &got); err != nil {
		t.Fatal(err)
	}
	want := map[string]any{"action": "accept", "content": map[string]any{"flag": true, "count": float64(42), "ratio": 1.25, "bad": "1.2", "special": nil, "text": "hello"}}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("resolution: %s", raw)
	}
	moreSchema := json.RawMessage(`{"properties":{"flag":{"type":"boolean"},"overflow":{"type":"integer"},"invalid":{"type":"number"},"large":{"type":"number"}}}`)
	raw, err = StableInputResolution("devin", moreSchema, []StableInputAnswer{{"flag", []string{"1"}}, {"overflow", []string{"9223372036854775808"}}, {"invalid", []string{"+-inf"}}, {"large", []string{"1e999"}}})
	if err != nil || json.Unmarshal(raw, &got) != nil {
		t.Fatalf("edge resolution: %s %v", raw, err)
	}
	content := got["content"].(map[string]any)
	if content["flag"] != "1" || content["overflow"] != "9223372036854775808" || content["invalid"] != "+-inf" || content["large"] != nil {
		t.Fatalf("edge conversion: %s", raw)
	}
	approval, err := StableApprovalResolution("devin", "reject")
	if err != nil || string(approval) != `{"optionId":"reject"}` {
		t.Fatalf("approval %s %v", approval, err)
	}
	cancel, err := StableCancelInputResolution("devin")
	if err != nil || string(cancel) != `{"action":"cancel"}` {
		t.Fatalf("cancel %s %v", cancel, err)
	}
}

func TestStableResolutionEnvelopeRetainsCommandIdentity(t *testing.T) {
	row := StableLink{SessionID: "00000000-0000-4000-8000-000000000001", Namespace: "n", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", RuntimeInstance: "00000000-0000-4000-8000-000000000003", Generation: 4, Status: "live"}
	window := "00000000-0000-4000-8000-000000000004"
	command := "00000000-0000-4000-8000-000000000005"
	env, err := StableResolveEnvelope(row, 9, window, command, "request-1", json.RawMessage(`{"optionId":"deny"}`))
	if err != nil || env.CommandID != command || env.RetryWindowID != window || env.Epoch != 9 || env.Session == nil || env.Session.Generation != 4 {
		t.Fatalf("envelope %+v %v", env, err)
	}
	var action map[string]any
	if err = json.Unmarshal(env.Action, &action); err != nil {
		t.Fatal(err)
	}
	if action["op"] != "resolveRequest" || action["requestId"] != "request-1" || action["resolution"].(map[string]any)["optionId"] != "deny" {
		t.Fatalf("action %s", env.Action)
	}
	row.Status = "applying"
	if _, err = StableResolveEnvelope(row, 9, window, command, "request-1", json.RawMessage(`{}`)); err == nil {
		t.Fatal("unreconciled attachment built command")
	}
}

func TestStableCodexResolutionsPreserveProviderSchema(t *testing.T) {
	approval, err := StableApprovalResolution("codex", "acceptForSession")
	if err != nil || string(approval) != `{"decision":"acceptForSession"}` {
		t.Fatalf("approval: %s %v", approval, err)
	}
	response, err := StableInputResolution("codex", nil, []StableInputAnswer{{QuestionID: "q", Answers: []string{"a", "b"}}})
	if err != nil || string(response) != `{"answers":{"q":{"answers":["a","b"]}}}` {
		t.Fatalf("input: %s %v", response, err)
	}
}

func TestStableAnswerDisposition(t *testing.T) {
	for _, tc := range []struct {
		raw     string
		valid   bool
		warning error
	}{
		{`{"state":"providerAccepted"}`, true, nil},
		{`{"state":"terminal","outcome":{"kind":"completed"}}`, true, nil},
		{`{"state":"uncertain","stage":"acceptanceUnknown","detail":"no ack"}`, true, ErrAnswerUncertain},
		{`{"state":"rejected","code":"providerRefused","detail":"invalid option"}`, true, ErrAnswerRejected},
		{`{"state":"uncertain","stage":"unknown","detail":"no ack"}`, false, nil},
		{`{"state":"rejected","code":"providerRefused","detail":null}`, false, nil},
		{`{"state":"terminal","outcome":{"kind":"cancelled"}}`, false, nil},
		{`{"state":"providerAccepted","state":"uncertain"}`, false, nil},
		{`{"state":"dispatchAttempted"}`, false, nil},
	} {
		warning, valid := answerDisposition(json.RawMessage(tc.raw))
		if valid != tc.valid || (valid && warning != tc.warning) {
			t.Errorf("%s: warning=%v valid=%t", tc.raw, warning, valid)
		}
	}
}
