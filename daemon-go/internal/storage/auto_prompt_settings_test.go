package storage

import (
	"encoding/json"
	"math"
	"os"
	"path/filepath"
	"reflect"
	"testing"
)

func TestAutoPromptRulesDefaultAndValidation(t *testing.T) {
	missing, err := DecodeAutoPromptRules(nil)
	if err != nil || !reflect.DeepEqual(missing, DefaultAutoPromptRules()) {
		t.Fatal("missing field did not seed shipped default")
	}
	if len(missing) == 0 || missing[0].Enabled || missing[0].ValidForDispatch() || !missing[0].ValidForDispatchWithoutEnabled() {
		t.Fatal("disabled shipped rule validity is wrong")
	}
	empty, err := DecodeAutoPromptRules(json.RawMessage(`[]`))
	if err != nil || empty == nil || len(empty) != 0 {
		t.Fatal("explicit empty rules were not preserved")
	}
	first := DefaultAutoPromptRules()
	second := DefaultAutoPromptRules()
	first[0].Questions[0].Instructions = "edited"
	*first[0].Threshold = 0.1
	if reflect.DeepEqual(first, second) {
		t.Fatal("default templates share mutable state")
	}
	for _, raw := range []string{`null`, `{}`, `[{"id":"bad","name":"x","prompt":"y","questions":[]}]`, `[{"id":"161bb5c7-f758-410c-9d39-a93483d1ad38","name":"x","prompt":"y","questions":null}]`, `[{"id":"161bb5c7-f758-410c-9d39-a93483d1ad38","name":"x","prompt":"y","questions":[],"enabled":null}]`, `[{"id":"161bb5c7-f758-410c-9d39-a93483d1ad38","name":"x","name":"y","prompt":"z","questions":[]}]`} {
		if _, err = DecodeAutoPromptRules(json.RawMessage(raw)); err == nil {
			t.Fatalf("accepted invalid rules: %s", raw)
		}
	}
	raw := `[{"id":"161BB5C7-F758-410C-9D39-A93483D1AD38","name":"custom","prompt":"p","questions":[{"id":"07cb3e33-a1f5-4c8c-a4d7-a2d3dac7ac6f","instructions":"q","weight":1}],"threshold":0.5,"enabled":true,"unknown":1}]`
	rules, err := DecodeAutoPromptRules(json.RawMessage(raw))
	if err != nil || len(rules) != 1 || !rules[0].ValidForDispatch() || rules[0].ID != "161bb5c7-f758-410c-9d39-a93483d1ad38" {
		t.Fatalf("valid rule: %v", err)
	}
	rules[0].Questions[0].Weight = autoPromptNumber(math.Inf(1))
	if rules[0].ValidForDispatch() {
		t.Fatal("infinite weight was accepted")
	}
}

func TestAutoPromptRefreshOnlyUntouchedShippedVersions(t *testing.T) {
	original := `[{"id":"161bb5c7-f758-410c-9d39-a93483d1ad38","name":"Sharpen complex answers","prompt":"I need to understand this quickly. Please sharpen your explanation.","questions":[{"id":"07cb3e33-a1f5-4c8c-a4d7-a2d3dac7ac6f","instructions":"Read the user's prompt and the agent's response. Is the response likely to overwhelm the user — longer, denser, or broader than what they asked for and can quickly act on?","weight":1.0},{"id":"68fc32f8-9c2c-416f-a37f-f94cdd135148","instructions":"Could the response's essential answer be delivered in a much shorter reply without losing what the user needs?","weight":0.5}],"threshold":0.65,"enabled":true}]`
	old, err := DecodeAutoPromptRules(json.RawMessage(original))
	if err != nil {
		t.Fatal(err)
	}
	previous := DefaultAutoPromptRules()
	previous[0].Enabled = true
	previous[0].Prompt = "Rewrite your answer only if it is materially too long, dense, or broad for the user's request. If it is already concise and sufficient, do not add or send anything."
	latest := DefaultAutoPromptRules()
	latest[0].Enabled = true
	for _, rules := range [][]AutoPromptRule{old, previous, latest} {
		if !RefreshUntouchedAutoPromptRules(rules) || !reflect.DeepEqual(rules, DefaultAutoPromptRules()) || RefreshUntouchedAutoPromptRules(rules) {
			t.Fatal("shipped version did not refresh idempotently")
		}
	}
	edited := DefaultAutoPromptRules()
	edited[0].Enabled = true
	edited[0].Prompt = "my custom wording"
	duplicate := DefaultAutoPromptRules()[0]
	duplicate.Enabled = true
	edited = append(edited, duplicate)
	before := append([]AutoPromptRule(nil), edited...)
	if RefreshUntouchedAutoPromptRules(edited) || !reflect.DeepEqual(edited, before) {
		t.Fatal("customized first rule or later duplicate was changed")
	}
	thresholdEdited := DefaultAutoPromptRules()[0]
	thresholdEdited.Enabled = true
	thresholdEdited.Threshold = autoPromptNumber(0.9)
	custom := DefaultAutoPromptRules()[0]
	custom.ID = "00000000-0000-0000-0000-000000000001"
	custom.Enabled = true
	rules := []AutoPromptRule{thresholdEdited, custom}
	beforeJSON, err := json.Marshal(rules)
	if err != nil {
		t.Fatal(err)
	}
	if RefreshUntouchedAutoPromptRules(rules) {
		t.Fatal("threshold-edited or custom rule was refreshed")
	}
	afterJSON, err := json.Marshal(rules)
	if err != nil || string(afterJSON) != string(beforeJSON) {
		t.Fatalf("threshold-edited or custom rule changed: %s %v", afterJSON, err)
	}
	if RefreshUntouchedAutoPromptRules([]AutoPromptRule{}) {
		t.Fatal("empty rule list changed")
	}
}

type autoPromptFixtureCodec struct{ objectSettingsCodec }

func (autoPromptFixtureCodec) MigrateOnOpen(raw []byte) ([]byte, bool, error) {
	return RefreshAutoPromptSettingsOnOpen(raw)
}

func TestAutoPromptRefreshOccursOnlyWhenSettingsOpen(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	enabled := DefaultAutoPromptRules()
	enabled[0].Enabled = true
	initial, err := json.Marshal(map[string]any{"auto_prompts": enabled, "future": map[string]any{"keep": true}})
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(path, initial, 0600); err != nil {
		t.Fatal(err)
	}
	store, err := OpenSettingsStore(path, nil, []byte(`{}`), autoPromptFixtureCodec{})
	if err != nil {
		t.Fatal(err)
	}
	var doc map[string]json.RawMessage
	if json.Unmarshal(store.Get(), &doc) != nil {
		t.Fatal("invalid settings")
	}
	rules, err := DecodeAutoPromptRules(doc["auto_prompts"])
	if err != nil || rules[0].Enabled || len(doc["future"]) == 0 {
		t.Fatal("startup migration or unknown field preservation failed")
	}
	// Explicit enabling is an update, not another startup migration.
	if err = store.Replace(initial); err != nil {
		t.Fatal(err)
	}
	if json.Unmarshal(store.Get(), &doc) != nil {
		t.Fatal("invalid updated settings")
	}
	rules, err = DecodeAutoPromptRules(doc["auto_prompts"])
	if err != nil || !rules[0].Enabled {
		t.Fatal("settings update was incorrectly migrated")
	}
	store, err = OpenSettingsStore(path, nil, []byte(`{}`), autoPromptFixtureCodec{})
	if err != nil {
		t.Fatal(err)
	}
	if json.Unmarshal(store.Get(), &doc) != nil {
		t.Fatal("invalid reopened settings")
	}
	rules, err = DecodeAutoPromptRules(doc["auto_prompts"])
	if err != nil || rules[0].Enabled {
		t.Fatal("startup migration was not applied on reopen")
	}
}
