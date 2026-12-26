package storage

import (
	"encoding/json"
	"testing"
	"time"
)

func TestNextPresetAutomationRun(t *testing.T) {
	for _, tc := range []struct{ label, schedule, zone, after, next string }{
		{"strictly after", `{"kind":"hourly","minute":15}`, "UTC", "2024-01-01T06:15:00Z", "2024-01-01T07:15:00Z"},
		{"weekday skips weekend", `{"kind":"weekdays","hour":8,"minute":30}`, "UTC", "2024-01-05T09:00:00Z", "2024-01-08T08:30:00Z"},
		{"weekly Sunday", `{"kind":"weekly","dayOfWeek":0,"hour":9,"minute":0}`, "UTC", "2024-01-01T00:00:00Z", "2024-01-07T09:00:00Z"},
		{"spring gap", `{"kind":"daily","hour":2,"minute":30}`, "America/New_York", "2024-03-10T05:00:00Z", "2024-03-11T06:30:00Z"},
		{"repeated hour", `{"kind":"daily","hour":1,"minute":30}`, "America/New_York", "2024-11-03T05:30:00Z", "2024-11-03T06:30:00Z"},
	} {
		t.Run(tc.label, func(t *testing.T) {
			after, err := time.Parse(time.RFC3339, tc.after)
			if err != nil {
				t.Fatal(err)
			}
			got, err := nextPresetAutomationRun(json.RawMessage(tc.schedule), tc.zone, after)
			if err != nil || got.UTC().Format(time.RFC3339) != tc.next {
				t.Fatalf("next = %v, %v, want %s", got, err, tc.next)
			}
		})
	}
}
