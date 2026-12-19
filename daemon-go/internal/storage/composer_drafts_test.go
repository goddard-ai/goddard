package storage

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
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
	if string(drafts["new_sessions"][project]) != `{"text":"new task"}` ||
		string(drafts["deliverables"][deliverable]) != `{"text":"deliverable"}` ||
		drafts["sessions"][deliverable] != nil {
		t.Fatalf("client draft routed to the wrong target: %s", loaded)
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

func TestComposerDraftProjectAttachmentRoundTrip(t *testing.T) {
	root := t.TempDir()
	const snapshot = `{"new_sessions":{"00000000-0000-4000-8000-000000000002":{
		"text":"compare these",
		"attachments":[{"path":"/tmp/reference image.png","mention":"/tmp/reference image.png",
			"name":"reference image.png","is_dir":false,"is_image":true}]
	}}}`
	if err := NewComposerDraftStore(root).Save(json.RawMessage(snapshot), 1); err != nil {
		t.Fatal(err)
	}
	raw, err := NewComposerDraftStore(root).Load()
	if err != nil {
		t.Fatal(err)
	}
	var got, want any
	if err := json.Unmarshal([]byte(snapshot), &want); err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(raw, &got); err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("reloaded project draft %s: %v", raw, err)
	}
}

func TestComposerDraftStaleSnapshotAfterRemoval(t *testing.T) {
	root := t.TempDir()
	store := NewComposerDraftStore(root)
	latest := json.RawMessage(`{"sessions":{"00000000-0000-4000-8000-000000000001":{"text":"latest"}}}`)
	stale := json.RawMessage(`{"sessions":{"00000000-0000-4000-8000-000000000001":{"text":"stale"}}}`)
	if err := store.Save(latest, 2); err != nil {
		t.Fatal(err)
	}
	if err := store.Save(stale, 1); err != nil {
		t.Fatal(err)
	}
	if got, err := store.Load(); err != nil || string(got) != string(latest) {
		t.Fatalf("stale snapshot replaced latest: %s %v", got, err)
	}
	remove := json.RawMessage(`[{"target":{"type":"session","sessionId":"00000000-0000-4000-8000-000000000001"},"draft":{}}]`)
	for range 2 {
		if err := store.Apply(remove); err != nil {
			t.Fatal(err)
		}
	}
	if err := store.Save(latest, 2); err != nil {
		t.Fatal(err)
	}
	if got, err := NewComposerDraftStore(root).Load(); err != nil || string(got) != "{}" {
		t.Fatalf("deleted draft resurfaced: %s %v", got, err)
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

func TestComposerDraftAnnotationSourcesRoundTrip(t *testing.T) {
	// Older drafts omit plan_session and history. Re-saving must preserve
	// that absence as well as the provenance of newer annotations.
	const snapshot = `{"sessions":{"00000000-0000-4000-8000-000000000001":{"annotations":[
		{"id":1,"message_id":"00000000-0000-0000-0000-000000000000","spans":[]},
		{"id":2,"message_id":"00000000-0000-0000-0000-000000000000","spans":[],
		 "file":{"path":"src/main.rs","start":0,"end":4,"start_line":1,"end_line":1}},
		{"id":3,"message_id":"00000000-0000-0000-0000-000000000000","spans":[],
		 "file":{"path":"plans/demo.md","start":10,"end":20,"start_line":2,"end_line":3,
		         "plan_session":"00000000-0000-0000-0000-00000000002a"}},
		{"id":4,"message_id":"00000000-0000-0000-0000-000000000000","spans":[],
		 "history":{"session_id":"00000000-0000-0000-0000-00000000002a","turn":3,"author":"Boss","created_at":1760000000}}
	]}}}`
	root := t.TempDir()
	store := NewComposerDraftStore(root)
	if err := store.Save(json.RawMessage(snapshot), 1); err != nil {
		t.Fatal(err)
	}
	disk, err := os.ReadFile(store.path)
	if err != nil {
		t.Fatal(err)
	}
	loaded, err := NewComposerDraftStore(root).Load()
	if err != nil {
		t.Fatal(err)
	}
	var want any
	if err := json.Unmarshal([]byte(snapshot), &want); err != nil {
		t.Fatal(err)
	}
	for stage, raw := range map[string][]byte{"saved": disk, "reloaded": loaded} {
		var got any
		if err := json.Unmarshal(raw, &got); err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(got, want) {
			t.Errorf("%s annotations changed: %s", stage, raw)
		}
	}
}
