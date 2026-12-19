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

func TestStaleSaveCannotUnfreezePlanning(t *testing.T) {
	const frozen = `{"planFile":"plans/auth.md","idea":"Auth","label":{"key":"boss.planning_label"},"finalizedAt":10}`
	existing := sessionSaveFields(`{"updated_at":10,"planning":` + frozen + `}`)
	incoming := sessionSaveFields(`{"updated_at":11,"planning":{"planFile":"plans/auth.md","idea":"Auth","label":{"key":"boss.planning_label"}}}`)
	merged, err := mergeManagedSessionSave(existing, incoming)
	if err != nil || string(merged["planning"]) != frozen {
		t.Fatalf("clearing finalizedAt changed plan: %s %v", merged["planning"], err)
	}
	merged, err = mergeManagedSessionSave(merged, sessionSaveFields(`{"updated_at":12}`))
	if err != nil || string(merged["planning"]) != frozen {
		t.Fatalf("omitting planning changed plan: %s %v", merged["planning"], err)
	}
	row, applied, err := mergeSessionListSave(sessionSaveFields(`{"updated_at":9}`), existing, false)
	if err != nil || !applied || string(row["planning"]) != frozen {
		t.Fatalf("list failed to adopt finalized plan: %s %v", row["planning"], err)
	}
}

func TestSelectedConfigurationUsesMetadataRevision(t *testing.T) {
	const activated = `{"generation":1,"revision":3}`
	existing := sessionSaveFields(`{"updated_at":10,"metadata_revision":3,"model":"gpt-6","reasoning_effort":"low","config_activation":` + activated + `}`)
	stale := sessionSaveFields(`{"updated_at":11,"metadata_revision":2,"model":"gpt-5.5","reasoning_effort":"high","config_activation":{"generation":1,"revision":1}}`)
	check := func(got sessionFields, model string) {
		t.Helper()
		if string(got["model"]) != model || string(got["reasoning_effort"]) != `"low"` || string(got["config_activation"]) != activated {
			t.Fatalf("expected model %s with low effort and unchanged activation, got %s", model, got)
		}
	}
	merged, err := mergeManagedSessionSave(existing, stale)
	if err != nil {
		t.Fatal(err)
	}
	check(merged, `"gpt-6"`)

	delete(stale, "config_activation")
	row, applied, err := mergeSessionListSave(existing, stale, false)
	if err != nil || !applied {
		t.Fatalf("list save applied=%v err=%v", applied, err)
	}
	check(row, `"gpt-6"`)

	newer := cloneSession(merged)
	newer["model"] = json.RawMessage(`"gpt-5.5"`)
	newer["metadata_revision"] = json.RawMessage("4")
	newer["updated_at"] = json.RawMessage("12")
	merged, err = mergeManagedSessionSave(merged, newer)
	if err != nil {
		t.Fatal(err)
	}
	check(merged, `"gpt-5.5"`)
}
