package storage

import (
	"encoding/json"
	"testing"
)

func TestStableConfigurationActivationPreservesSelectedSettings(t *testing.T) {
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`), "model": json.RawMessage(`"selected"`), "config_activation": json.RawMessage(`{"generation":2,"revision":5}`)}
	selected := "selected"
	old := `{"generation":2,"revision":5}`
	cols := SessionColumns{Provider: "codex", Model: &selected, UpdatedAt: 1, ConfigActivation: &old}
	events := []json.RawMessage{
		json.RawMessage(`{"generation":1,"event":{"kind":"configActivated","revision":99,"boundary":"immediate","effective":{"provider":"codex","model":"old","options":{"codexThreadId":"old-thread"}}}}`),
		json.RawMessage(`{"generation":3,"event":{"kind":"configActivated","revision":0,"boundary":"nextTurn","effective":{"provider":"codex","model":"effective","effort":"high","options":{"codexThreadId":"thread-1"}}}}`),
	}
	state := StableProjectionState{}
	var emitted []StableDriverEvent
	got, projected, err := projectStablePage(cols, session, events, 9, 9000, func() (string, error) { return "", nil }, &state, &emitted, nil)
	if err != nil {
		t.Fatal(err)
	}
	if got.Model == nil || *got.Model != "selected" || got.UpdatedAt != 9 || got.ConfigActivation == nil || *got.ConfigActivation != `{"generation":3,"revision":0}` || string(projected["model"]) != `"selected"` || state.CodexThread == nil || *state.CodexThread != "thread-1" {
		t.Fatalf("activation: %+v session=%s thread=%v", got, projected["config_activation"], state.CodexThread)
	}
	if len(emitted) != 2 || emitted[1].Kind != "configActivated" || string(emitted[1].Payload) != `{"boundary":"nextTurn","generation":3,"model":"effective","provider":"codex","reasoningEffort":"high","revision":0}` {
		t.Fatalf("events: %+v", emitted)
	}
	thread, err := stableInventoryCodexThread(json.RawMessage(`{"revision":3,"boundary":"immediate","config":{"provider":"codex","options":{"codexThreadId":"survivor"}}}`))
	if err != nil || thread == nil || *thread != "survivor" {
		t.Fatalf("inventory thread: %v %v", thread, err)
	}
	if _, err = stableInventoryCodexThread(json.RawMessage(`{"config":null}`)); err == nil {
		t.Fatal("invalid inventory config accepted")
	}
}
