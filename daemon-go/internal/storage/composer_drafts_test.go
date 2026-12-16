package storage

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sync"
	"testing"
)

func TestComposerDraftsPreserveConcurrentTargetsAndSnapshotGeneration(t *testing.T) {
	root := t.TempDir()
	store := NewComposerDraftStore(root)
	const session = "00000000-0000-4000-8000-000000000001"
	const project = "00000000-0000-4000-8000-000000000002"
	const deliverable = "00000000-0000-4000-8000-000000000003"
	snapshot := json.RawMessage(`{"sessions":{"` + session + `":{"text":"hello","attachments":[{"path":"/tmp/a","mention":"a","name":"a","is_dir":false,"is_image":true,"blob_reference":"waku-blob:abc"}],"annotations":[{"id":1,"message_id":"` + session + `","spans":[{"row":"message-1","index":0,"start":0,"end":2,"text":"hi","block_break":false}],"comment":"note"}]}}}`)
	if err := store.Save(snapshot, 10); err != nil {
		t.Fatal(err)
	}
	if err := store.Save(json.RawMessage(`{}`), 9); err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	errs := make(chan error, 2)
	for _, item := range []struct{ kind, field, id, text string }{{"newSession", "projectId", project, "new task"}, {"deliverable", "deliverableId", deliverable, "deliverable"}} {
		wg.Add(1)
		go func(item struct{ kind, field, id, text string }) {
			defer wg.Done()
			errs <- store.Apply(json.RawMessage(fmt.Sprintf(`[{"target":{"type":%q,%q:%q},"draft":{"text":%q}}]`, item.kind, item.field, item.id, item.text)))
		}(item)
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
	if err := store.Save(json.RawMessage(`{}`), 10); err != nil {
		t.Fatal(err)
	}
	loaded, err := store.Load()
	if err != nil {
		t.Fatal(err)
	}
	var drafts map[string]map[string]json.RawMessage
	if err = json.Unmarshal(loaded, &drafts); err != nil {
		t.Fatal(err)
	}
	if len(drafts["sessions"]) != 1 || len(drafts["new_sessions"]) != 1 || len(drafts["deliverables"]) != 1 {
		t.Fatalf("drafts lost after concurrent changes: %s", loaded)
	}
	var draft map[string]json.RawMessage
	if json.Unmarshal(drafts["sessions"][session], &draft) != nil || string(draft["text"]) != `"hello"` || len(draft["attachments"]) == 0 || len(draft["annotations"]) == 0 {
		t.Fatalf("rich draft lost: %s", loaded)
	}
	if err = store.Apply(json.RawMessage(`[{"target":{"type":"session","sessionId":"` + session + `"},"draft":{}}]`)); err != nil {
		t.Fatal(err)
	}
	loaded, err = NewComposerDraftStore(root).Load()
	if err != nil {
		t.Fatal(err)
	}
	drafts = nil
	if err = json.Unmarshal(loaded, &drafts); err != nil {
		t.Fatal(err)
	}
	if _, ok := drafts["sessions"]; ok {
		t.Fatalf("empty draft persisted: %s", loaded)
	}
	if _, err = os.Stat(filepath.Join(root, "composer-drafts.json")); err != nil {
		t.Fatal(err)
	}
}

func TestComposerDraftsRejectInvalidWithoutOverwriting(t *testing.T) {
	store := NewComposerDraftStore(t.TempDir())
	valid := json.RawMessage(`{"sessions":{"00000000-0000-4000-8000-000000000001":{"text":"keep"}}}`)
	if err := store.Save(valid, 1); err != nil {
		t.Fatal(err)
	}
	for _, raw := range []string{`{"sessions":null}`, `{"sessions":{"bad":{"text":"x"}}}`, `{"sessions":{"00000000-0000-4000-8000-000000000001":{"text":null}}}`, `{"sessions":{"00000000-0000-4000-8000-000000000001":{"attachments":[{"path":"x"}]}}}`} {
		if err := store.Save(json.RawMessage(raw), 2); err == nil {
			t.Fatalf("accepted %s", raw)
		}
	}
	loaded, err := store.Load()
	if err != nil || string(loaded) != string(valid) {
		t.Fatalf("invalid save changed data: %s %v", loaded, err)
	}
}

func TestComposerDraftUUIDKeysUseLastEquivalentEntry(t *testing.T) {
	store := NewComposerDraftStore(t.TempDir())
	raw := json.RawMessage(`{"sessions":{"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa":{"text":"first"},"AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA":{"text":"second"}}}`)
	if err := store.Save(raw, 1); err != nil {
		t.Fatal(err)
	}
	got, err := store.Load()
	if err != nil || string(got) != `{"sessions":{"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa":{"text":"second"}}}` {
		t.Fatalf("equivalent UUID keys: %s %v", got, err)
	}
}
