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
			got, err := nextAutomationRun(json.RawMessage(tc.schedule), tc.zone, after)
			if err != nil || got.UTC().Format(time.RFC3339) != tc.next {
				t.Fatalf("next = %v, %v, want %s", got, err, tc.next)
			}
		})
	}
}

func TestNextCustomAutomationRun(t *testing.T) {
	for _, tc := range []struct{ expression, zone, after, next string }{
		{"*/5 * * * *", "UTC", "2024-01-01T00:03:00Z", "2024-01-01T00:05:00Z"},
		{"10,20 0 9 ? Jan Mon-Fri 2026", "UTC", "2026-01-01T09:00:10Z", "2026-01-01T09:00:20Z"},
		{"0 0 9 15 * MON", "UTC", "2024-01-15T09:00:00Z", "2024-04-15T09:00:00Z"},
		{"0 30 1 * * *", "America/New_York", "2024-11-03T05:30:00Z", "2024-11-03T06:30:00Z"},
	} {
		t.Run(tc.expression, func(t *testing.T) {
			raw, err := json.Marshal(map[string]string{"kind": "cron", "expression": tc.expression})
			if err != nil {
				t.Fatal(err)
			}
			after, err := time.Parse(time.RFC3339, tc.after)
			if err != nil {
				t.Fatal(err)
			}
			got, err := nextAutomationRun(raw, tc.zone, after)
			if err != nil || got.UTC().Format(time.RFC3339) != tc.next {
				t.Fatalf("next = %v, %v, want %s", got, err, tc.next)
			}
		})
	}
}
