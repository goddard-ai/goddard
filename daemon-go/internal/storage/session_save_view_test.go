package storage

import (
	"encoding/json"
	"testing"
)

func TestTaskViewSavePreservesProviderStateAndMergesPresentation(t *testing.T) {
	old := sessionSaveFields(`{"provider":"codex","workspace":{"kind":"worktree","path":"/repo","name":"repo"},"status":"working","updated_at":15,"last_reply_at":12,"runtime_event_cursor":{"runtime_id":"00000000-0000-4000-8000-000000000001","epoch":"00000000-0000-4000-8000-000000000002","sequence":9},"messages":[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"prompt","created_at":1,"streaming":false},{"id":"00000000-0000-4000-8000-000000000004","role":"assistant","content":"daemon answer","created_at":2,"streaming":false},{"id":"00000000-0000-4000-8000-000000000005","role":"system","content":"landing","created_at":3,"streaming":false}],"turns":[{"id":"00000000-0000-4000-8000-000000000010","turn_count":1,"status":"running","started_at":1}],"transcript_blocks":[],"thread_goal":{"objective":"daemon","status":"active"}}`)
	incoming := sessionSaveFields(`{"provider":"codex","workspace":{"kind":"newWorktree"},"status":"failed","updated_at":14,"messages":[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"prompt","display_content":"shown","created_at":1,"streaming":false},{"id":"00000000-0000-4000-8000-000000000005","role":"system","content":"landed","notice":{"type":"landed","base":"dev","ahead":1},"created_at":3,"streaming":false},{"id":"00000000-0000-4000-8000-000000000006","role":"system","content":"error","turn_id":"00000000-0000-4000-8000-000000000010","notice":{"type":"status","kind":"failed"},"created_at":4,"streaming":false}],"turns":[{"id":"00000000-0000-4000-8000-000000000010","turn_count":1,"status":"failed","started_at":1,"completed_at":4}],"transcript_blocks":[]}`)
	result, err := preserveTaskViewSave(old, incoming)
	if err != nil {
		t.Fatal(err)
	}
	if string(result["workspace"]) != string(old["workspace"]) || string(result["runtime_event_cursor"]) != string(old["runtime_event_cursor"]) || string(result["updated_at"]) != `15` || string(result["status"]) != `"failed"` {
		t.Fatalf("owner fields: %+v", result)
	}
	var messages []map[string]any
	if err := json.Unmarshal(result["messages"], &messages); err != nil {
		t.Fatal(err)
	}
	if len(messages) != 4 || messages[0]["display_content"] != "shown" || messages[1]["content"] != "daemon answer" || messages[2]["content"] != "landed" || messages[3]["content"] != "error" {
		t.Fatalf("messages: %+v", messages)
	}
	var turns []map[string]any
	if err := json.Unmarshal(result["turns"], &turns); err != nil || len(turns) != 1 || turns[0]["status"] != "failed" {
		t.Fatalf("turns: %+v %v", turns, err)
	}
	if string(result["thread_goal"]) != string(old["thread_goal"]) {
		t.Fatal("daemon goal was not retained")
	}
	if string(old["messages"]) == string(result["messages"]) {
		t.Fatal("expected detached presentation changes")
	}
}

func TestTaskViewSaveRejectsDurableQueueAsNewTurn(t *testing.T) {
	old := sessionSaveFields(`{"provider":"codex","status":"idle","updated_at":1,"messages":[],"turns":[],"transcript_blocks":[],"queued_messages":[{"id":"00000000-0000-4000-8000-000000000001","content":"queued","created_at":1,"durable":true}]}`)
	incoming := sessionSaveFields(`{"provider":"codex","status":"working","updated_at":2,"messages":[{"id":"00000000-0000-4000-8000-000000000001","role":"user","content":"queued","turn_id":"00000000-0000-4000-8000-000000000002","created_at":1,"streaming":false}],"turns":[{"id":"00000000-0000-4000-8000-000000000002","turn_count":1,"status":"running","started_at":1}],"transcript_blocks":[]}`)
	result, err := preserveTaskViewSave(old, incoming)
	if err != nil {
		t.Fatal(err)
	}
	if string(result["messages"]) != `[]` || string(result["turns"]) != `[]` || string(result["status"]) != `"idle"` {
		t.Fatalf("queued prompt accepted: %s %s %s", result["messages"], result["turns"], result["status"])
	}
}
