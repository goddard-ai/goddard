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
	old := sessionSaveFields(`{"archived_at":1,"details_pruned":true}`)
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
	live["transcript_blocks"] = json.RawMessage(`[{"after_message":1,"turn_id":null,"content":{"kind":"activities","data":[{"id":"00000000-0000-4000-8000-000000000001","kind":"tool","title":"Ran tests","output":"fresh","failed":false,"complete":true}]}}]`)
	result, err = honorSavedPruning(old, live)
	if err != nil || metadataBool(result, "details_pruned") {
		t.Fatalf("unarchive: %s %v", result["details_pruned"], err)
	}
	blocks = nil
	if err := json.Unmarshal(result["transcript_blocks"], &blocks); err != nil || len(blocks) != 1 || len(blocks[0].Content.Data) != 1 || blocks[0].Content.Data[0]["output"] != "fresh" {
		t.Fatalf("lost fresh output: %s %v", result["transcript_blocks"], err)
	}
}

func TestStaleRuntimeSaveRetainsTranscript(t *testing.T) {
	runtime := "00000000-0000-4000-8000-000000000001"
	existing := sessionSaveFields(`{"title":"original","updated_at":10,"status":"working","runtime_event_cursor":{"runtime_id":"00000000-0000-4000-8000-000000000001","epoch":"00000000-0000-4000-8000-000000000002","sequence":10},"messages":[{"role":"assistant","content":"complete so far"}]}`)
	stale := cloneSession(existing)
	stale["messages"] = json.RawMessage(`[]`)
	stale["title"] = json.RawMessage(`"Renamed elsewhere"`)
	stale["runtime_event_cursor"] = json.RawMessage(`{"runtime_id":"00000000-0000-4000-8000-000000000001","epoch":"00000000-0000-4000-8000-000000000002","sequence":7}`)
	if precedes, err := sessionSavePrecedes(existing, stale, &runtime); err != nil || !precedes {
		t.Fatalf("stale cursor: %v %v", precedes, err)
	}
	got, err := mergeManagedSessionSave(existing, stale)
	if err != nil {
		t.Fatal(err)
	}
	if metadataString(got, "title") != "Renamed elsewhere" || string(got["messages"]) != string(existing["messages"]) || string(got["runtime_event_cursor"]) != string(existing["runtime_event_cursor"]) {
		t.Fatalf("merged stale projection: %s", got)
	}
}

func TestManagedArchiveIsSticky(t *testing.T) {
	archived := sessionSaveFields(`{"boss_managed":true,"archived_at":1000,"updated_at":1000}`)
	active := sessionSaveFields(`{"boss_managed":true,"updated_at":2000}`)
	got, err := mergeManagedSessionSave(archived, active)
	if err != nil || string(got["archived_at"]) != "1000" || string(got["updated_at"]) != "2000" {
		t.Fatalf("archive lost: %s %v", got, err)
	}
	fresh := sessionSaveFields(`{"boss_managed":true,"archived_at":3000,"updated_at":2001}`)
	got, err = mergeManagedSessionSave(active, fresh)
	if err != nil || string(got["archived_at"]) != "3000" {
		t.Fatalf("fresh archive ignored: %s %v", got, err)
	}
}
