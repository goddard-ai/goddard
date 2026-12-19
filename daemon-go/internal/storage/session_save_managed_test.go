package storage

import (
	"encoding/json"
	"reflect"
	"testing"
)

func TestManagedSessionSavePreservesDaemonQueueAndDetails(t *testing.T) {
	old := sessionSaveFields(`{"title":"old","provider":"codex","runtime_mode":"ask","model":"kept","metadata_revision":4,"updated_at":10,"boss_managed":true,"archived_at":2,"workspace":{"kind":"local"},"planning":{"planFile":"plans/a.md","idea":"original","label":{"key":"plan"},"finalizedAt":8},"messages":[{"content":"daemon transcript"}],"queued_messages":[{"id":"00000000-0000-4000-8000-000000000001","content":"remove","created_at":1},{"id":"00000000-0000-4000-8000-000000000002","content":"agent","source":{"agent":{"sentBy":null}},"created_at":2},{"id":"00000000-0000-4000-8000-000000000003","content":"durable","durable":true,"created_at":3}]}`)
	incoming := sessionSaveFields(`{"title":"new","provider":"codex","runtime_mode":"auto","model":"stale","metadata_revision":3,"updated_at":11,"workspace":{"kind":"local"},"planning":{"planFile":"other","idea":"changed","label":{"key":"other"},"finalizedAt":9},"messages":[],"queued_messages":[{"id":"00000000-0000-4000-8000-000000000004","content":"user new","created_at":4},{"id":"00000000-0000-4000-8000-000000000005","content":"stale agent","source":{"agent":{"sentBy":null}},"created_at":5},{"id":"00000000-0000-4000-8000-000000000006","content":"stale durable","durable":true,"created_at":6}]}`)
	got, err := mergeManagedSessionSave(old, incoming)
	if err != nil {
		t.Fatal(err)
	}
	for key, want := range map[string]string{"title": `"new"`, "model": `"kept"`, "runtime_mode": `"ask"`, "metadata_revision": `4`, "boss_managed": `true`, "archived_at": `2`, "messages": `[{"content":"daemon transcript"}]`} {
		if string(got[key]) != want {
			t.Errorf("%s = %s, want %s", key, got[key], want)
		}
	}
	var queue []map[string]any
	if err := json.Unmarshal(got["queued_messages"], &queue); err != nil {
		t.Fatal(err)
	}
	var ids []string
	for _, item := range queue {
		ids = append(ids, item["id"].(string))
	}
	wantIDs := []string{"00000000-0000-4000-8000-000000000002", "00000000-0000-4000-8000-000000000003", "00000000-0000-4000-8000-000000000004"}
	if !reflect.DeepEqual(ids, wantIDs) {
		t.Fatalf("queue: %v", ids)
	}
	plan := decodePlanning(string(got["planning"]))
	if plan == nil || plan.Idea != "original" || plan.FinalizedAt == nil || *plan.FinalizedAt != 9 {
		t.Fatalf("planning: %+v", plan)
	}
	skeleton := cloneSession(incoming)
	skeleton["detail_loaded"] = json.RawMessage(`false`)
	delete(skeleton, "queued_messages")
	got, err = mergeManagedSessionSave(old, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(got["queued_messages"], &queue); err != nil || len(queue) != 3 {
		t.Fatalf("skeleton lost queue: %s %v", got["queued_messages"], err)
	}
	if string(old["messages"]) != `[{"content":"daemon transcript"}]` {
		t.Fatal("resident data mutated")
	}
}

func TestManagedSaveConsumesWorkspaceMoveNotice(t *testing.T) {
	existing := sessionSaveFields(`{"metadata_revision":1,"updated_at":10,"workspace":{"kind":"worktree","path":"/worktree","name":"worktree"},"workspace_moved_from":"/fixture","messages":[{"content":"original"}]}`)
	consumed := cloneSession(existing)
	delete(consumed, "workspace_moved_from")
	got, err := mergeManagedSessionSave(existing, consumed)
	if err != nil {
		t.Fatal(err)
	}
	if saveNonNull(got["workspace_moved_from"]) || string(got["workspace"]) != string(existing["workspace"]) || string(got["messages"]) != string(existing["messages"]) {
		t.Fatalf("move notice not consumed cleanly: %s", got)
	}
}
