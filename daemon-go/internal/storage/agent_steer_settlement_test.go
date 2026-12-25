package storage

import (
	"encoding/json"
	"testing"
)

func TestAcceptedAgentSteerKeepsOriginalWordsAfterArchive(t *testing.T) {
	const turn = "10000000-0000-4000-8000-000000000001"
	const delivery = "10000000-0000-4000-8000-000000000002"
	const source = "10000000-0000-4000-8000-000000000003"
	archived := uint64(5)
	columns := SessionColumns{ArchivedAt: &archived}
	snapshot := map[string]json.RawMessage{
		"detail_loaded":   json.RawMessage(`true`),
		"turns":           json.RawMessage(`[{"id":"` + turn + `","status":"completed"}]`),
		"messages":        json.RawMessage(`[]`),
		"queued_messages": json.RawMessage(`[]`),
	}
	intent := agentSteerIntent{Source: source, Delivery: delivery, ProductTurn: turn, Input: "provider envelope\n\noriginal words"}
	updated, candidate, err := projectAcceptedAgentSteer(columns, snapshot, intent, "original words", 10)
	if err != nil || updated.ArchivedAt == nil || *updated.ArchivedAt != archived || updated.LastReplyAt == nil || *updated.LastReplyAt != 10 {
		t.Fatalf("accepted steer after archive: %+v %v", updated, err)
	}
	var messages []map[string]json.RawMessage
	if json.Unmarshal(candidate["messages"], &messages) != nil || len(messages) != 1 || jsonString(messages[0]["content"]) != "original words" || jsonString(messages[0]["sent_by_task"]) != source || jsonString(messages[0]["turn_id"]) != turn {
		t.Fatalf("accepted steer projection: %s", candidate["messages"])
	}
	if _, _, err = projectAcceptedAgentSteer(columns, candidate, intent, "original words", 10); err == nil {
		t.Fatal("accepted the same message identity twice")
	}
}
