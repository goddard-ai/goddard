package storage

import (
	"encoding/json"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

func TestStablePageRejectsGapsAndForeignOwners(t *testing.T) {
	row := StableLink{RuntimeInstance: "00000000-0000-4000-8000-000000000001", RuntimeSessionID: "00000000-0000-4000-8000-000000000002", Generation: 1, AppliedSeq: 2}
	valid := `{"runtimeInstance":"00000000-0000-4000-8000-000000000001","sessionId":"00000000-0000-4000-8000-000000000002","generation":1,"sequence":3,"event":{"kind":"sessionLive"}}`
	for _, tc := range []struct {
		name, event string
		floor, high uint64
		ok          bool
	}{
		{"valid", valid, 1, 4, true},
		{"gap", `{"runtimeInstance":"00000000-0000-4000-8000-000000000001","sessionId":"00000000-0000-4000-8000-000000000002","generation":1,"sequence":4,"event":{"kind":"sessionLive"}}`, 1, 4, false},
		{"foreign owner", `{"runtimeInstance":"00000000-0000-4000-8000-000000000009","sessionId":"00000000-0000-4000-8000-000000000002","generation":1,"sequence":3,"event":{"kind":"sessionLive"}}`, 1, 4, false},
		{"duplicate sequence", `{"runtimeInstance":"00000000-0000-4000-8000-000000000001","sessionId":"00000000-0000-4000-8000-000000000002","generation":1,"sequence":4,"sequence":3,"event":{"kind":"sessionLive"}}`, 1, 4, false},
		{"expired cursor", valid, 4, 4, false},
		{"unseen high water", "", 1, 4, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			page := runtimeipc.EventPage{HighWater: tc.high, RetainedFloor: tc.floor}
			if tc.event != "" {
				page.Events = []json.RawMessage{json.RawMessage(tc.event)}
			}
			_, err := validateStablePage(row, page)
			if (err == nil) != tc.ok {
				t.Fatalf("validation error %v, want success %v", err, tc.ok)
			}
		})
	}
}
