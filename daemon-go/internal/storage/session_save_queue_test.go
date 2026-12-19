package storage

import (
	"encoding/json"
	"reflect"
	"strings"
	"testing"
)

func TestFullSavePreservesDaemonQueueAndUnwindsDurablePrompt(t *testing.T) {
	old := sessionSaveFields(`{"status":"idle","queued_messages":[{"id":"00000000-0000-4000-8000-000000000001","content":"durable","created_at":3,"durable":true},{"id":"00000000-0000-4000-8000-000000000002","content":"agent","created_at":1,"source":{"agent":{"sentBy":null}}}]}`)
	incoming := sessionSaveFields(`{"status":"working","auto_title":"provisional","auto_title_is_prompt":true,"messages":[{"id":"00000000-0000-4000-8000-000000000001","turn_id":"00000000-0000-4000-8000-000000000010","role":"user","content":"durable","created_at":3,"streaming":false}],"turns":[{"id":"00000000-0000-4000-8000-000000000010","turn_count":1,"status":"running","started_at":3}],"queued_messages":[{"id":"00000000-0000-4000-8000-000000000003","content":"user","created_at":2},{"id":"00000000-0000-4000-8000-000000000004","content":"stale agent","created_at":4,"source":{"agent":{"sentBy":null}}}]}`)
	got, err := preserveDaemonQueueFull(old, incoming)
	if err != nil {
		t.Fatal(err)
	}
	if string(got["status"]) != `"idle"` || string(got["messages"]) != `[]` || string(got["turns"]) != `[]` {
		t.Fatalf("provisional prompt survived: %s %s %s", got["status"], got["messages"], got["turns"])
	}
	if _, ok := got["auto_title"]; ok {
		t.Fatal("provisional title survived")
	}
	var rows []map[string]any
	if err := json.Unmarshal(got["queued_messages"], &rows); err != nil {
		t.Fatal(err)
	}
	ids := []string{}
	for _, row := range rows {
		ids = append(ids, row["id"].(string))
	}
	if !reflect.DeepEqual(ids, []string{"00000000-0000-4000-8000-000000000002", "00000000-0000-4000-8000-000000000003", "00000000-0000-4000-8000-000000000001"}) {
		t.Fatalf("queue: %v", ids)
	}
	if string(incoming["status"]) != `"working"` {
		t.Fatal("input mutated")
	}
	started := cloneSession(incoming)
	started["turns"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000010","turn_count":1,"status":"running","started_at":3,"provider_turn_started":true}]`)
	got, err = preserveDaemonQueueFull(old, started)
	if err != nil {
		t.Fatal(err)
	}
	var turns []any
	if err := json.Unmarshal(got["turns"], &turns); err != nil || len(turns) != 1 {
		t.Fatalf("started turn unwound: %s %v", got["turns"], err)
	}
}

func TestCheckpointMergeUsesFirstMatchingTurn(t *testing.T) {
	stored := `{"turns":[{"id":"00000000-0000-4000-8000-000000000011","turn_count":1,"status":"completed","started_at":1},{"id":"00000000-0000-4000-8000-000000000012","turn_count":1,"status":"completed","started_at":2,"checkpoint":{"turn_count":1,"git_ref":"ref","status":"ready","created_at":3}}]}`
	incoming := sessionSaveFields(`{"turns":[{"id":"00000000-0000-4000-8000-000000000013","turn_count":1,"status":"completed","started_at":4}]}`)
	got, err := preserveTerminalCheckpoints(incoming, stored)
	if err != nil {
		t.Fatal(err)
	}
	var rows []map[string]json.RawMessage
	if err := json.Unmarshal(got["turns"], &rows); err != nil {
		t.Fatal(err)
	}
	if _, ok := rows[0]["checkpoint"]; ok {
		t.Fatal("later duplicate turn supplied a checkpoint")
	}
}

func TestCheckpointMergeRejectsConflictingClientRef(t *testing.T) {
	const stored = `{"turns":[{"id":"00000000-0000-4000-8000-000000000011","turn_count":1,"status":"completed","started_at":1,"checkpoint":{"turn_count":1,"git_ref":"refs/waku/canonical","status":"ready","files":[],"additions":0,"deletions":0,"created_at":1}}]}`
	incoming := sessionSaveFields(strings.Replace(stored, "refs/waku/canonical", "refs/waku/stale-client", 1))
	got, err := preserveTerminalCheckpoints(incoming, stored)
	if err != nil {
		t.Fatal(err)
	}
	var expected, actual []map[string]any
	if err := json.Unmarshal(sessionSaveFields(stored)["turns"], &expected); err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(got["turns"], &actual); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(expected, actual) {
		t.Fatalf("client replaced checkpoint: %s", got["turns"])
	}
}

func TestClientQueueOwnership(t *testing.T) {
	const user = `{"id":"00000000-0000-4000-8000-000000000001","content":"mine","created_at":10}`
	const agent = `{"id":"00000000-0000-4000-8000-000000000002","content":"parked","created_at":20,"source":{"agent":{"sentBy":null}}}`
	const later = `{"id":"00000000-0000-4000-8000-000000000003","content":"queued later","created_at":30}`
	session := func(entries ...string) sessionFields {
		return sessionSaveFields(`{"queued_messages":[` + strings.Join(entries, ",") + `]}`)
	}
	check := func(t *testing.T, got sessionFields, err error, want ...string) {
		t.Helper()
		if err != nil {
			t.Fatal(err)
		}
		expected, err := savedQueue(session(want...))
		if err != nil {
			t.Fatal(err)
		}
		actual, err := savedQueue(got)
		if err != nil || !reflect.DeepEqual(expected, actual) {
			t.Fatalf("queue: %s, want %v, error %v", got["queued_messages"], want, err)
		}
	}
	t.Run("staleAndFresh", func(t *testing.T) {
		// A client cannot bring back a delivered prompt or drop a newly parked one.
		got, err := mergeManagedSessionSave(session(user), session(user, agent))
		check(t, got, err, user)
		got, err = preserveDaemonQueueFull(session(user, agent), session(user))
		check(t, got, err, user, agent)
	})
	t.Run("removalAndSkeleton", func(t *testing.T) {
		got, err := mergeManagedSessionSave(session(user, agent), session(agent))
		check(t, got, err, agent)
		skeleton := session()
		skeleton["detail_loaded"] = json.RawMessage("false")
		got, err = mergeManagedSessionSave(session(agent, later), skeleton)
		check(t, got, err, agent, later)
	})
}
