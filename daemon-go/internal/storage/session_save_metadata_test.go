package storage

import (
	"encoding/json"
	"testing"
)

func TestReconcileSessionSaveMetadata(t *testing.T) {
	old := sessionSaveFields(`{"id":"a","project_id":"p","title":"daemon","provider":"codex","runtime_mode":"ask","metadata_revision":4,"history_generation":2,"updated_at":20,"dormant_at":25,"workspace":{"kind":"newWorktree"},"workspace_moved_from":"/old","messages":[],"work_activity":{"at":20,"landed":true},"landed_at":3}`)
	incoming := sessionSaveFields(`{"id":"a","project_id":"p","title":"client","provider":"codex","runtime_mode":"auto","metadata_revision":3,"history_generation":2,"updated_at":30,"workspace":{"kind":"worktree","path":"/new","name":"new"},"messages":[],"work_activity":{"at":10,"landed":false},"landed_at":9}`)
	got, applied, err := reconcileSessionSaveMetadata(old, incoming)
	if err != nil || !applied {
		t.Fatalf("stale save: %v %v", applied, err)
	}
	for key, want := range map[string]string{"title": `"daemon"`, "runtime_mode": `"ask"`, "metadata_revision": `4`, "updated_at": `20`, "workspace": `{"kind":"worktree","path":"/new","name":"new"}`, "workspace_moved_from": `"/old"`, "work_activity": `{"at":20,"landed":true}`, "landed_at": `3`} {
		if string(got[key]) != want {
			t.Errorf("%s = %s, want %s", key, got[key], want)
		}
	}
	if string(incoming["title"]) != `"client"` {
		t.Fatal("input was mutated")
	}
	switched := cloneSession(incoming)
	switched["provider"] = json.RawMessage(`"claude"`)
	if _, applied, err := reconcileSessionSaveMetadata(old, switched); err != nil || applied {
		t.Fatalf("stale provider accepted: %v %v", applied, err)
	}
	oldSwitch := cloneSession(old)
	oldSwitch["messages"] = json.RawMessage(`[{"id":"1","notice":{"type":"providerSwitched","to":"codex"}}]`)
	if _, applied, err := reconcileSessionSaveMetadata(oldSwitch, incoming); err != nil || applied {
		t.Fatalf("stale switch accepted: %v %v", applied, err)
	}
	rewound := cloneSession(incoming)
	rewound["history_generation"] = json.RawMessage(`1`)
	canonical, applied, err := reconcileSessionSaveMetadata(old, rewound)
	if err != nil || !applied || string(canonical["title"]) != `"daemon"` || string(canonical["history_generation"]) != `2` {
		t.Fatalf("history fence: %s %v %v", canonical["title"], applied, err)
	}
	fresh := cloneSession(old)
	fresh["title"] = json.RawMessage(`"new"`)
	fresh["metadata_revision"] = json.RawMessage(`4`)
	bumped, applied, err := reconcileSessionSaveMetadata(old, fresh)
	if err != nil || !applied || string(bumped["metadata_revision"]) != `5` {
		t.Fatalf("revision: %s %v %v", bumped["metadata_revision"], applied, err)
	}
	saturated := cloneSession(old)
	saturated["metadata_revision"] = json.RawMessage(`9223372036854775807`)
	changed := cloneSession(saturated)
	changed["title"] = json.RawMessage(`"changed"`)
	if _, _, err := reconcileSessionSaveMetadata(saturated, changed); err == nil {
		t.Fatal("revision overflow accepted")
	}
}
