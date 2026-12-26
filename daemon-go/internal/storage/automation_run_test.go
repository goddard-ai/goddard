package storage

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestScheduledAutomationRecordsOnlyLatestOccurrence(t *testing.T) {
	const id = "20000000-0000-4000-8000-000000000099"
	now := time.Date(2026, 1, 4, 9, 12, 30, 0, time.UTC)
	for _, tc := range []struct {
		name, want string
		grace      *uint32
	}{
		{"within grace", "pending", new(uint32)},
		{"without grace", "skippedMissed", nil},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if tc.grace != nil {
				*tc.grace = 5
			}
			path := filepath.Join(t.TempDir(), "automations.json")
			raw, err := json.Marshal(map[string]any{"automations": []map[string]any{{
				"id": id, "enabled": true, "workspace": "existing", "provider": "codex", "prompt": "Review",
				"sessionId": id, "timezone": "UTC", "createdAt": 1, "updatedAt": 1, "nextRunAt": 1,
				"missedRunGraceMinutes": tc.grace, "schedule": map[string]any{"kind": "cron", "expression": "*/5 * * * *"},
			}}, "runs": []any{}})
			if err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(path, raw, 0600); err != nil {
				t.Fatal(err)
			}
			var writes int
			notify := func(json.RawMessage) { writes++ }
			accepted, err := AcceptExistingAutomationRun(path, id, "run-1", "message-1", "turn-1", now, "scheduled", "", nil, notify)
			wantTime := time.Date(2026, 1, 4, 9, 10, 0, 0, time.UTC).Unix()
			if err != nil || accepted.Status != tc.want || accepted.ScheduledFor != wantTime {
				t.Fatalf("accepted = %+v, %v", accepted, err)
			}
			repeat, err := AcceptExistingAutomationRun(path, id, "run-2", "message-2", "turn-2", now, "scheduled", "", nil, notify)
			if err != nil || repeat.ID != "" || writes != 1 {
				t.Fatalf("repeated occurrence = %+v, writes=%d, %v", repeat, writes, err)
			}
		})
	}
}

func TestAutomationHistoryRetainsScheduledWatermark(t *testing.T) {
	var rows []json.RawMessage
	appendRun := func(run StoredAutomationRun) {
		t.Helper()
		raw, err := json.Marshal(run)
		if err != nil {
			t.Fatal(err)
		}
		rows = append(rows, raw)
	}
	appendRun(StoredAutomationRun{ID: "active", AutomationID: "target", Status: "running"})
	appendRun(StoredAutomationRun{ID: "unrelated", AutomationID: "other", Status: "completed"})
	for range 60 {
		appendRun(StoredAutomationRun{ID: "manual", AutomationID: "target", Trigger: "manual", Status: "completed"})
	}
	appendRun(StoredAutomationRun{ID: "watermark", AutomationID: "target", Trigger: "scheduled", Status: "skippedMissed", ScheduledFor: 123})
	appendRun(StoredAutomationRun{ID: "old", AutomationID: "target", Trigger: "scheduled", Status: "completed", ScheduledFor: 122})
	kept, err := trimAutomationRuns(rows, "target")
	if err != nil {
		t.Fatal(err)
	}
	seen := make(map[string]int)
	for _, raw := range kept {
		var run StoredAutomationRun
		if err := json.Unmarshal(raw, &run); err != nil {
			t.Fatal(err)
		}
		seen[run.ID]++
	}
	if seen["manual"] != 49 || seen["active"] != 1 || seen["unrelated"] != 1 || seen["watermark"] != 1 || seen["old"] != 0 {
		t.Fatalf("unexpected retained runs: %v", seen)
	}
}
