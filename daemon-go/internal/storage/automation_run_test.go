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
