package storage

import (
	"encoding/json"
	"testing"
)

func TestSessionSaveCursorPrecedence(t *testing.T) {
	runtime := "00000000-0000-4000-8000-000000000001"
	old := sessionSaveFields(`{"status":"working","updated_at":10,"runtime_event_cursor":{"runtime_id":"00000000-0000-4000-8000-000000000001","epoch":"00000000-0000-4000-8000-000000000002","sequence":8}}`)
	incoming := sessionSaveFields(`{"status":"idle","updated_at":20,"runtime_event_cursor":{"runtime_id":"00000000-0000-4000-8000-000000000001","epoch":"00000000-0000-4000-8000-000000000002","sequence":7}}`)
	stale, err := sessionSavePrecedes(old, incoming, &runtime)
	if err != nil || !stale {
		t.Fatalf("older sequence accepted: %v %v", stale, err)
	}
	incoming["runtime_event_cursor"] = json.RawMessage(`{"runtime_id":"00000000-0000-4000-8000-000000000001","epoch":"00000000-0000-4000-8000-000000000002","sequence":9}`)
	incoming["updated_at"] = json.RawMessage(`1`)
	stale, err = sessionSavePrecedes(old, incoming, &runtime)
	if err != nil || stale {
		t.Fatalf("newer sequence rejected: %v %v", stale, err)
	}
	delete(incoming, "runtime_event_cursor")
	stale, err = sessionSavePrecedes(old, incoming, nil)
	if err != nil || !stale {
		t.Fatalf("busy cursor lost: %v %v", stale, err)
	}
}

func TestSessionSaveHonorsPrunedArchive(t *testing.T) {
	old := sessionSaveFields(`{"details_pruned":true}`)
	incoming := sessionSaveFields(`{"archived_at":1,"transcript_blocks":[{"after_message":0,"turn_id":null,"content":{"kind":"activities","data":[{"id":"00000000-0000-4000-8000-000000000001","kind":"tool","title":"work","detail":"secret","arguments":"args","output":"output","output_truncated":true,"image_urls":["image"],"failed":false,"complete":true,"file_changes":[{"path":"a","diff":"patch"}]}]}}]}`)
	result, err := honorSavedPruning(old, incoming)
	if err != nil {
		t.Fatal(err)
	}
	var blocks []struct {
		Content struct {
			Data []map[string]any `json:"data"`
		} `json:"content"`
	}
	if err := json.Unmarshal(result["transcript_blocks"], &blocks); err != nil {
		t.Fatal(err)
	}
	activity := blocks[0].Content.Data[0]
	if activity["detail"] != nil || activity["arguments"] != nil || activity["output"] != nil || activity["image_urls"] != nil || activity["output_truncated"] != nil || activity["file_changes"].([]any)[0].(map[string]any)["diff"] != nil || !metadataBool(result, "details_pruned") {
		t.Fatalf("payload retained: %+v", activity)
	}
	live := cloneSession(incoming)
	delete(live, "archived_at")
	live["details_pruned"] = json.RawMessage(`true`)
	result, err = honorSavedPruning(old, live)
	if err != nil || metadataBool(result, "details_pruned") {
		t.Fatalf("unarchive: %s %v", result["details_pruned"], err)
	}
}
