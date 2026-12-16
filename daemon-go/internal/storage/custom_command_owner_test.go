package storage

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
)

func newCommandOwner(t *testing.T) (*PartialSettingsOwner, string) {
	t.Helper()
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	owner, err := OpenPartialSettingsOwner(context.Background(), path, nil, PartialDaemonSettingsCodec{}, &SecretStore{dir: filepath.Join(root, "secrets")}, nil)
	if err != nil {
		t.Fatal(err)
	}
	return owner, path
}
func commandWire(t *testing.T, id string, name *string, script string, author *string) json.RawMessage {
	t.Helper()
	raw, err := json.Marshal(map[string]any{"id": id, "name": name, "script": script, "created_by_task": author})
	if err != nil {
		t.Fatal(err)
	}
	return raw
}
func stringPtr(v string) *string { return &v }

func TestCustomCommandOwnerUpsertRemoveAndRestart(t *testing.T) {
	owner, path := newCommandOwner(t)
	const first = "10000000-0000-4000-8000-000000000001"
	const second = "10000000-0000-4000-8000-000000000002"
	const minted = "10000000-0000-4000-8000-000000000003"
	const agent = "10000000-0000-4000-8000-000000000004"
	human := SettingsActor{}
	var events [][]byte
	notify := func(raw []byte) { events = append(events, raw) }
	commands, err := owner.UpsertCustomCommand(human, commandWire(t, first, stringPtr("shared"), "first", nil), nil, notify)
	if err != nil || len(commands) != 1 {
		t.Fatal("first upsert failed")
	}
	commands, err = owner.UpsertCustomCommand(human, commandWire(t, second, stringPtr("second"), "second", nil), nil, notify)
	if err != nil || len(commands) != 2 {
		t.Fatal("second upsert failed")
	}
	// Rust finds the first entry matching either ID or name, even if a later
	// entry matches the ID; a scoped agent also replaces attribution.
	actor := SettingsActor{TaskID: agent}
	commands, err = owner.UpsertCustomCommand(actor, commandWire(t, second, stringPtr("shared"), "updated", stringPtr(first)), nil, notify)
	if err != nil || len(commands) != 2 || commands[0].Script != "updated" || commands[0].CreatedByTask == nil || *commands[0].CreatedByTask != agent {
		t.Fatal("first matching name or attribution changed")
	}
	commands, err = owner.UpsertCustomCommand(human, commandWire(t, "00000000-0000-0000-0000-000000000000", stringPtr("third"), "third", nil), func() (string, error) { return minted, nil }, notify)
	if err != nil || len(commands) != 3 || commands[2].ID != minted {
		t.Fatal("nil command identity was not minted")
	}
	commands, err = owner.RemoveCustomCommand(human, stringPtr(second), stringPtr(" third "), notify)
	if err != nil || len(commands) != 0 {
		t.Fatal("remove did not apply both selectors to all matches")
	}
	if len(events) != 5 {
		t.Fatal("settings notifications missing")
	}
	for _, event := range events {
		if strings.Contains(string(event), "apiKey") {
			t.Fatal("notification leaked staged credential")
		}
	}
	if _, err = owner.RemoveCustomCommand(human, nil, stringPtr("missing"), notify); err == nil || len(events) != 5 {
		t.Fatal("missing removal published an update")
	}
	reloaded, err := OpenPartialSettingsOwner(context.Background(), path, nil, PartialDaemonSettingsCodec{}, &SecretStore{dir: filepath.Join(filepath.Dir(path), "secrets")}, nil)
	if err != nil {
		t.Fatal(err)
	}
	got, err := reloaded.ListCustomCommands(human)
	if err != nil || len(got) != 0 {
		t.Fatal("removal did not persist")
	}
}

func TestCustomCommandOwnerEnforcesAgentSettingsAndPreservesFailedWrites(t *testing.T) {
	owner, path := newCommandOwner(t)
	ctx := context.Background()
	if err := owner.Replace(ctx, []byte(`{"agent_settings_enabled":false}`), nil); err != nil {
		t.Fatal(err)
	}
	actor := SettingsActor{TaskID: "10000000-0000-4000-8000-000000000004"}
	input := commandWire(t, "10000000-0000-4000-8000-000000000001", nil, "script", nil)
	if _, err := owner.ListCustomCommands(actor); err == nil {
		t.Fatal("disabled agent listed commands")
	}
	if _, err := owner.UpsertCustomCommand(actor, input, nil, nil); err == nil {
		t.Fatal("disabled agent changed commands")
	}
	if _, err := owner.RemoveCustomCommand(actor, nil, nil, nil); err == nil || !strings.Contains(err.Error(), "disabled") {
		t.Fatal("disabled agent bypassed gate")
	}
	if _, err := owner.ListCustomCommands(SettingsActor{TaskID: actor.TaskID, Managed: true}); err == nil || !strings.Contains(err.Error(), "Boss roles") {
		t.Fatal("Boss managed actor bypassed gate")
	}
	if _, err := owner.UpsertCustomCommand(SettingsActor{}, input, nil, nil); err != nil {
		t.Fatal(err)
	}
	before := owner.Get()
	if err := os.Mkdir(filepath.Join(filepath.Dir(path), "settings.json.tmp"), 0700); err != nil {
		t.Fatal(err)
	}
	notified := false
	if _, err := owner.UpsertCustomCommand(SettingsActor{}, commandWire(t, "10000000-0000-4000-8000-000000000002", nil, "other", nil), nil, func([]byte) { notified = true }); err == nil || notified || string(owner.Get()) != string(before) {
		t.Fatal("failed write changed or published settings")
	}
}

func TestCustomCommandOwnerConcurrentMutationsDoNotLoseEntries(t *testing.T) {
	owner, _ := newCommandOwner(t)
	var wg sync.WaitGroup
	errs := make(chan error, 20)
	for i := 1; i <= 20; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			id := fmt.Sprintf("20000000-0000-4000-8000-%012d", i)
			raw, _ := json.Marshal(map[string]any{"id": id, "script": "fixture"})
			_, err := owner.UpsertCustomCommand(SettingsActor{}, raw, nil, nil)
			errs <- err
		}(i)
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
	commands, err := owner.ListCustomCommands(SettingsActor{})
	if err != nil || len(commands) != 20 {
		t.Fatal("concurrent updates lost commands")
	}
}
