package storage

import (
	"context"
	"encoding/json"
	"errors"
	"testing"
)

func TestCompactTaskViewAvoidsHydration(t *testing.T) {
	const id = "00000000-0000-4000-8000-000000000001"
	live := NewLiveSessions(nil)
	session := map[string]json.RawMessage{
		"id": json.RawMessage(`"` + id + `"`), "status": json.RawMessage(`"working"`), "detail_loaded": json.RawMessage(`false`),
		"messages": json.RawMessage(`[{"content":"not sent"}]`), "turns": json.RawMessage(`[{"id":"first"},{"id":"last"}]`),
		"queued_messages": json.RawMessage(`[{"id":"queued"}]`), "runtime_event_cursor": json.RawMessage(`{"sequence":3}`),
	}
	if err := live.Put(session); err != nil {
		t.Fatal(err)
	}
	reads := 0
	live.read = func(context.Context, sessionFields) (sessionFields, error) {
		reads++
		return nil, errors.New("unexpected hydration")
	}
	manager := NewStableRuntimeManager(live, nil)
	owner := &ManagedStableAttachment{manager: manager, taskID: id}
	manager.attachments[id] = owner
	snapshot, settle, err := owner.TaskViewSnapshot(context.Background(), true, true)
	if err != nil || settle || reads != 0 {
		t.Fatalf("compact view: settle=%v reads=%d err=%v", settle, reads, err)
	}
	if string(snapshot["messages"]) != `[]` || string(snapshot["turns"]) != `[{"id":"last"}]` || string(snapshot["queued_messages"]) != `[{"id":"queued"}]` || snapshot["runtime_event_cursor"] != nil {
		t.Fatalf("compact snapshot: %+v", snapshot)
	}
	if _, _, err = owner.TaskViewSnapshot(context.Background(), true, false); err == nil || reads != 1 {
		t.Fatalf("full view did not hydrate: reads=%d err=%v", reads, err)
	}
}
